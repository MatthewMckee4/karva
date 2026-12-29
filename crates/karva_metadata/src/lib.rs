//! Loading and resolution of Karva project metadata and runtime settings.

use camino::{Utf8Path, Utf8PathBuf};
use fs_err as fs;
use ruff_python_ast::PythonVersion;
use std::collections::BTreeMap;
use std::io;
use thiserror::Error;

mod environment;
pub mod filter;
mod max_fail;
mod options;
mod pyproject;
mod pytest;
mod settings;

pub use environment::{EnvironmentVariable, EnvironmentVariableName};
pub use max_fail::MaxFail;
pub use options::{
    Config, CovReport, CoverageOptions, IncompatibleVersionError, JunitOptions, MutationOptions,
    Options, OutputFormat, OverrideJunitOptions, OverrideOptions, ProjectOptionsOverrides,
    SrcOptions, TerminalOptions, TestOptions, UnknownProfile,
};
pub use pyproject::PyProjectError;
pub use settings::{
    CovFailUnder, CoverageExcludePattern, CoveragePrecision, CoverageSettings, FailSlowSecs,
    FlakyResult, JunitFlakyFailStatus, JunitSettings, NoTestsMode, OverrideSettings,
    ProjectSettings, RunIgnoredMode, RunTimeoutSecs, SlowTimeoutSecs, TerminationGracePeriodSecs,
    TestTimeoutSecs,
};

use crate::options::KarvaTomlError;
use crate::pyproject::PyProject;

/// Filesystem operations needed while discovering project metadata.
///
/// Language-server callers can provide an in-memory implementation so project
/// discovery does not need to touch the host filesystem.
pub trait ProjectFileSystem {
    /// Returns metadata for `path`, following symlinks like native metadata.
    fn path_metadata(&self, path: &Utf8Path) -> io::Result<ProjectFileMetadata>;

    /// Reads UTF-8 text from `path`.
    fn read_to_string(&self, path: &Utf8Path) -> io::Result<String>;

    /// Returns whether `path` exists without hiding inspection failures.
    fn path_exists(&self, path: &Utf8Path) -> io::Result<bool> {
        match self.path_metadata(path) {
            Ok(_) => Ok(true),
            Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(source) => Err(source),
        }
    }
}

/// Metadata needed by project discovery for one filesystem path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProjectFileMetadata {
    is_file: bool,
    is_dir: bool,
}

impl ProjectFileMetadata {
    /// Creates metadata for a filesystem path.
    pub const fn new(is_file: bool, is_dir: bool) -> Self {
        Self { is_file, is_dir }
    }

    /// Returns whether path is a regular file.
    pub const fn is_file(self) -> bool {
        self.is_file
    }

    /// Returns whether path is a directory.
    pub const fn is_dir(self) -> bool {
        self.is_dir
    }
}

/// Native filesystem used by [`ProjectMetadata::discover`].
#[derive(Debug, Default, Clone, Copy)]
pub struct OsProjectFileSystem;

impl ProjectFileSystem for OsProjectFileSystem {
    fn path_metadata(&self, path: &Utf8Path) -> io::Result<ProjectFileMetadata> {
        fs::metadata(path)
            .map(|metadata| ProjectFileMetadata::new(metadata.is_file(), metadata.is_dir()))
    }

    fn read_to_string(&self, path: &Utf8Path) -> io::Result<String> {
        fs::read_to_string(path)
    }
}

/// File-level configuration paired with the resolved per-profile [`Options`].
///
/// `config` always reflects the file as parsed. `options` is empty until
/// [`ProjectMetadata::apply_overrides`] selects a profile and combines CLI
/// overrides on top of it.
#[derive(Default, Debug, Clone)]
pub struct ProjectMetadata {
    /// Directory against which relative project paths resolve.
    root: Utf8PathBuf,

    /// Target Python grammar version used during syntax collection.
    python_version: PythonVersion,

    /// Parsed file-level configuration before profile selection.
    config: Config,

    /// Some (even if empty) when pytest settings imply directory discovery.
    pytest_discovery_exclusions: Option<Vec<String>>,

    /// Project-wide registered custom tags retained after profile resolution.
    tags: BTreeMap<String, String>,

    /// Effective options after profile and CLI precedence is applied.
    pub options: Options,
}

impl ProjectMetadata {
    /// Creates a project with the given root and an empty configuration.
    pub fn new(root: Utf8PathBuf, python_version: PythonVersion) -> Self {
        Self {
            root,
            python_version,
            config: Config::default(),
            pytest_discovery_exclusions: None,
            tags: BTreeMap::new(),
            options: Options::default(),
        }
    }

    /// Loads an explicit Karva configuration file without project discovery.
    pub fn from_config_file(
        path: &Utf8Path,
        cwd: &Utf8Path,
        python_version: PythonVersion,
    ) -> Result<Self, ProjectMetadataError> {
        tracing::debug!("Using overridden configuration file at '{path}'");

        let config = Config::from_karva_configuration_file(path).map_err(|error| {
            ProjectMetadataError::InvalidKarvaToml {
                source: Box::new(error),
                path: path.to_path_buf(),
            }
        })?;

        check_required_version(&config, path)?;

        Ok(Self {
            root: cwd.to_path_buf(),
            python_version,
            config,
            pytest_discovery_exclusions: None,
            tags: BTreeMap::new(),
            options: Options::default(),
        })
    }

    /// Loads a project from a `pyproject.toml` file.
    fn from_pyproject(
        pyproject: PyProject,
        root: Utf8PathBuf,
        python_version: PythonVersion,
    ) -> Self {
        Self {
            pytest_discovery_exclusions: pyproject.pytest_discovery_exclusions(),
            ..Self::from_config(pyproject.into_karva_config(), root, python_version)
        }
    }

    /// Loads a project from a parsed [`Config`].
    fn from_config(config: Config, root: Utf8PathBuf, python_version: PythonVersion) -> Self {
        Self {
            root,
            python_version,
            config,
            pytest_discovery_exclusions: None,
            tags: BTreeMap::new(),
            options: Options::default(),
        }
    }

    /// Discovers the closest project at `path` and returns its metadata.
    ///
    /// The algorithm traverses upwards in the `path`'s ancestor chain and uses the following precedence
    /// the resolve the project's root.
    ///
    /// 1. The closest `pyproject.toml` with a `tool.karva` section or `karva.toml`.
    /// 1. The closest `pyproject.toml`.
    /// 1. Fallback to use `path` as the root and use the default settings.
    ///
    /// The upward walk stops at the first directory that contains a `.git` entry.
    /// This prevents karva from escaping the current repository and accidentally
    /// picking up a parent project's configuration (e.g., in monorepos or when
    /// a project is cloned inside another repo's working tree).
    pub fn discover(
        path: &Utf8Path,
        python_version: PythonVersion,
    ) -> Result<Self, ProjectMetadataError> {
        Self::discover_with(path, python_version, &OsProjectFileSystem)
    }

    /// Discovers the closest project at `path` using `file_system`.
    pub fn discover_with(
        path: &Utf8Path,
        python_version: PythonVersion,
        file_system: &(impl ProjectFileSystem + ?Sized),
    ) -> Result<Self, ProjectMetadataError> {
        tracing::debug!("Searching for a project in '{path}'");

        if !file_system
            .path_metadata(path)
            .is_ok_and(ProjectFileMetadata::is_dir)
        {
            return Err(ProjectMetadataError::NotADirectory(path.to_path_buf()));
        }

        let mut closest_project: Option<Self> = None;

        for project_root in path.ancestors() {
            let pyproject = try_load_pyproject(project_root, file_system)?;

            if let Some(mut config) = try_load_karva_toml(project_root, file_system)? {
                if has_karva_section(pyproject.as_ref()) {
                    let pyproject_path = project_root.join("pyproject.toml");
                    let karva_toml_path = project_root.join("karva.toml");
                    tracing::warn!(
                        "Ignoring the `tool.karva` section in `{pyproject_path}` because `{karva_toml_path}` takes precedence."
                    );
                }

                if let Some(pyproject) = &pyproject {
                    pyproject.apply_coverage_exclusions(&mut config);
                    pyproject.apply_pytest_settings(&mut config);
                }

                check_required_version(&config, &project_root.join("karva.toml"))?;

                tracing::debug!("Found project at '{}'", project_root);
                return Ok(Self::from_config(
                    config,
                    project_root.to_path_buf(),
                    python_version,
                ));
            }

            if let Some(pyproject) = pyproject {
                let has_karva = pyproject.karva().is_some();
                if let Some(config) = pyproject.karva() {
                    check_required_version(config, &project_root.join("pyproject.toml"))?;
                }
                let metadata =
                    Self::from_pyproject(pyproject, project_root.to_path_buf(), python_version);

                if has_karva {
                    tracing::debug!("Found project at '{}'", project_root);
                    return Ok(metadata);
                }

                if closest_project.is_none() {
                    closest_project = Some(metadata);
                }
            }

            // Stop walking up at a `.git` boundary to avoid escaping the current
            // repository and picking up a parent project's configuration.
            let git_path = project_root.join(".git");
            if file_system.path_exists(&git_path).unwrap_or(false) {
                tracing::debug!(
                    "Stopping project discovery at git boundary '{}'",
                    project_root
                );
                break;
            }
        }

        if let Some(closest_project) = closest_project {
            tracing::debug!(
                "Project without `tool.karva` section: '{}'",
                closest_project.root()
            );
            Ok(closest_project)
        } else {
            tracing::debug!(
                "The ancestor directories contain no `pyproject.toml`. Falling back to a virtual project."
            );
            Ok(Self::new(path.to_path_buf(), python_version))
        }
    }

    /// Literal paths skipped during directory discovery, relative to the project root.
    pub fn pytest_ignored_paths(&self) -> &[String] {
        self.pytest_discovery_exclusions
            .as_deref()
            .unwrap_or_default()
    }

    pub fn python_version(&self) -> PythonVersion {
        self.python_version
    }

    pub fn root(&self) -> &Utf8PathBuf {
        &self.root
    }

    /// Returns project-wide custom tag names and their documentation.
    pub fn tags(&self) -> &BTreeMap<String, String> {
        &self.tags
    }

    /// Resolve the requested profile from the parsed [`Config`] and combine
    /// CLI overrides on top, populating `self.options`.
    pub fn apply_overrides(
        &mut self,
        overrides: &ProjectOptionsOverrides,
    ) -> Result<(), UnknownProfile> {
        let config = std::mem::take(&mut self.config);
        self.tags = config.tags.clone();
        self.options = overrides.apply_to(config)?;
        if self.pytest_discovery_exclusions.is_some() {
            let test = self.options.test.get_or_insert_default();
            if *test.pytest_discovery.get_or_insert(true) {
                test.collect_imported_tests.get_or_insert(true);
            } else {
                self.pytest_discovery_exclusions = None;
            }
        }
        Ok(())
    }
}

/// Checks for a `karva.toml` in `dir` and parses it if present.
fn try_load_karva_toml(
    dir: &Utf8Path,
    file_system: &(impl ProjectFileSystem + ?Sized),
) -> Result<Option<Config>, ProjectMetadataError> {
    let path = dir.join("karva.toml");

    let content = match file_system.read_to_string(&path) {
        Ok(content) => content,
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(ProjectMetadataError::InvalidKarvaToml {
                source: Box::new(KarvaTomlError::FileReadError {
                    source,
                    path: path.clone(),
                }),
                path,
            });
        }
    };

    let config = Config::from_toml_str(&content).map_err(|error| {
        ProjectMetadataError::InvalidKarvaToml {
            source: Box::new(error),
            path,
        }
    })?;

    Ok(Some(config))
}

/// Checks for a `pyproject.toml` in `dir` and parses it if present.
fn try_load_pyproject(
    dir: &Utf8Path,
    file_system: &(impl ProjectFileSystem + ?Sized),
) -> Result<Option<PyProject>, ProjectMetadataError> {
    let path = dir.join("pyproject.toml");

    let content = match file_system.read_to_string(&path) {
        Ok(content) => content,
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(ProjectMetadataError::InvalidPyProject {
                path: path.clone(),
                source: Box::new(PyProjectError::FileReadError { source, path }),
            });
        }
    };

    let pyproject = PyProject::from_toml_str(&content).map_err(|error| {
        ProjectMetadataError::InvalidPyProject {
            path,
            source: Box::new(error),
        }
    })?;

    Ok(Some(pyproject))
}

#[cfg(test)]
mod tests {
    use camino::Utf8Path;
    use rstest::rstest;
    use std::collections::BTreeSet;
    use std::io::ErrorKind;

    use super::*;

    #[derive(Default)]
    struct InMemoryFileSystem {
        files: BTreeMap<Utf8PathBuf, String>,
        directories: BTreeSet<Utf8PathBuf>,
        metadata_errors: BTreeMap<Utf8PathBuf, ErrorKind>,
    }

    impl InMemoryFileSystem {
        fn directory(&mut self, path: &Utf8Path) {
            self.directories.insert(path.to_path_buf());
        }

        fn file(&mut self, path: &Utf8Path, content: &str) {
            self.files.insert(path.to_path_buf(), content.to_string());
        }
    }

    impl ProjectFileSystem for InMemoryFileSystem {
        fn path_metadata(&self, path: &Utf8Path) -> io::Result<ProjectFileMetadata> {
            if let Some(kind) = self.metadata_errors.get(path) {
                return Err(io::Error::from(*kind));
            }
            if self.directories.contains(path) {
                return Ok(ProjectFileMetadata::new(false, true));
            }
            if self.files.contains_key(path) {
                return Ok(ProjectFileMetadata::new(true, false));
            }
            Err(io::Error::new(ErrorKind::NotFound, path.to_string()))
        }

        fn read_to_string(&self, path: &Utf8Path) -> io::Result<String> {
            self.files
                .get(path)
                .cloned()
                .ok_or_else(|| io::Error::new(ErrorKind::NotFound, path.to_string()))
        }
    }

    fn temp_path(dir: &tempfile::TempDir) -> &Utf8Path {
        Utf8Path::from_path(dir.path()).expect("temp path should be UTF-8")
    }

    #[test]
    fn karva_toml_read_errors_are_reported() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let root = temp_path(&temp_dir);
        std::fs::create_dir(root.join("karva.toml")).expect("create directory config path");

        let err = try_load_karva_toml(root, &OsProjectFileSystem)
            .expect_err("directory config path should fail");

        assert!(matches!(
            err,
            ProjectMetadataError::InvalidKarvaToml { ref source, .. }
                if matches!(source.as_ref(), KarvaTomlError::FileReadError { .. })
        ));
    }

    #[test]
    fn pyproject_read_errors_are_reported() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let root = temp_path(&temp_dir);
        std::fs::create_dir(root.join("pyproject.toml")).expect("create directory config path");

        let err = try_load_pyproject(root, &OsProjectFileSystem)
            .expect_err("directory config path should fail");

        assert!(matches!(
            err,
            ProjectMetadataError::InvalidPyProject { ref source, .. }
                if matches!(source.as_ref(), PyProjectError::FileReadError { .. })
        ));
    }

    #[test]
    fn discovery_uses_in_memory_configuration_and_git_boundary() {
        let root = Utf8Path::new("/workspace");
        let nested = root.join("packages/app");
        let mut file_system = InMemoryFileSystem::default();
        file_system.directory(root);
        file_system.directory(&nested);
        file_system.directory(&root.join(".git"));
        file_system.file(&root.join("karva.toml"), "");

        let metadata =
            ProjectMetadata::discover_with(&nested, PythonVersion::default(), &file_system)
                .expect("in-memory project should be discovered");

        assert_eq!(metadata.root(), root);
    }

    #[rstest]
    #[case("[tool.pytest]\ntestpaths = ['tests']", None, None, Some(vec!["test_*.py", "*_test.py"]))]
    #[case("[tool.pytest.ini_options]\ntestpaths = 'testing'", None, None, Some(vec!["test_*.py", "*_test.py"]))]
    #[case("[tool.pytest]\ntestpaths = []", None, None, None)]
    #[case(
        "[tool.pytest.ini_options]\nfilterwarnings = ['error']",
        None,
        None,
        None
    )]
    #[case("[tool.pytest]\ntestpaths = ['tests']\n[tool.karva]", None, None, None)]
    #[case("[tool.pytest]\ntestpaths = ['tests']", Some(""), None, None)]
    #[case("[tool.pytest]\ntestpaths = ['tests']", None, Some(false), None)]
    #[case("[tool.pytest]\ntestpaths = ['tests']\npython_files = ['spec*.py']", None, None, Some(vec!["spec*.py"]))]
    #[case("[tool.pytest]\ntestpaths = ['tests']\npython_files = []", None, Some(false), Some(vec![]))]
    #[case("[tool.pytest]\ntestpaths = ['tests', 'checks.py']", None, None, None)]
    #[case(
        "[tool.pytest.ini_options]\ntestpaths = 'checks.py tests'",
        None,
        None,
        None
    )]
    fn pytest_filename_defaults(
        #[case] pyproject: &str,
        #[case] karva: Option<&str>,
        #[case] pytest_discovery: Option<bool>,
        #[case] expected: Option<Vec<&str>>,
    ) {
        assert_eq!(
            discovery_settings(pyproject, karva, pytest_discovery).python_files,
            expected.map(|patterns| patterns.into_iter().map(str::to_owned).collect())
        );
    }

    #[rstest]
    #[case("[tool.pytest]\naddopts = ['-p', 'helpers.first', '-phelpers.second']", None, vec!["helpers.first", "helpers.second"])]
    #[case("[tool.pytest.ini_options]\naddopts = '-k \"a -p ignored.plugin\" -p helpers.plugin'", None, vec!["helpers.plugin"])]
    #[case("[tool.pytest]\naddopts = ['-p', 'pytester', '-p', 'disabled.plugin', '-pno:disabled.plugin', '--', '-p', 'ignored.plugin']", None, vec![])]
    #[case("[tool.pytest]\naddopts = ['-p', 'ignored.plugin']", Some("[profile.default.test]\nfixture-providers = []"), vec![])]
    fn pytest_addopts_fixture_providers(
        #[case] pyproject: &str,
        #[case] karva: Option<&str>,
        #[case] expected: Vec<&str>,
    ) {
        assert_eq!(
            discovery_settings(pyproject, karva, None).fixture_providers,
            expected
        );
    }

    #[test]
    fn pytest_addopts_combines_providers_and_discovery() {
        let root = Utf8Path::new("/workspace");
        let mut fs = InMemoryFileSystem::default();
        fs.directory(root);
        fs.file(
            &root.join("pyproject.toml"),
            r#"[tool.pytest.ini_options]
addopts = '-p helpers.plugin --ignore "generated tests"'
"#,
        );
        let mut metadata = ProjectMetadata::discover_with(root, PythonVersion::default(), &fs)
            .expect("valid project");
        metadata
            .apply_overrides(&ProjectOptionsOverrides::new(None, Options::default()))
            .expect("default profile");
        assert_eq!(metadata.pytest_ignored_paths(), ["generated tests"]);
        assert_eq!(
            metadata.options.to_settings().test.fixture_providers,
            ["helpers.plugin"]
        );
    }

    fn discovery_settings(
        pyproject: &str,
        karva: Option<&str>,
        pytest_discovery: Option<bool>,
    ) -> crate::settings::TestSettings {
        let root = Utf8Path::new("/workspace");
        let mut fs = InMemoryFileSystem::default();
        fs.directory(root);
        fs.file(&root.join("pyproject.toml"), pyproject);
        if let Some(karva) = karva {
            fs.file(&root.join("karva.toml"), karva);
        }
        let mut metadata = ProjectMetadata::discover_with(root, PythonVersion::default(), &fs)
            .expect("valid project");
        let options = Options {
            test: Some(TestOptions {
                pytest_discovery,
                ..TestOptions::default()
            }),
            ..Options::default()
        };
        metadata
            .apply_overrides(&ProjectOptionsOverrides::new(None, options))
            .expect("default profile");
        metadata.options.to_settings().test
    }

    #[rstest]
    #[case("[tool.pytest]\ntestpaths = ['tests']", None, None, true)]
    #[case(
        "[tool.pytest.ini_options]\ntestpaths = 'tests'",
        None,
        Some(false),
        false
    )]
    #[case(
        "[tool.pytest]\ntestpaths = ['tests']\ncollect_imported_tests = false",
        None,
        None,
        false
    )]
    #[case(
        "[tool.pytest.ini_options]\ntestpaths = 'tests'\ncollect_imported_tests = false",
        None,
        None,
        false
    )]
    #[case(
        "[tool.pytest]\ncollect_imported_tests = true",
        None,
        Some(false),
        true
    )]
    #[case(
        "[tool.pytest]\ncollect_imported_tests = true",
        Some("[profile.default.test]\ncollect-imported-tests = false"),
        None,
        false
    )]
    #[case(
        "[tool.pytest]\ntestpaths = ['tests']\n[tool.karva]",
        None,
        None,
        false
    )]
    #[case("[tool.pytest]\ntestpaths = ['tests']", Some(""), None, false)]
    #[case(
        "[tool.pytest]\nminversion = '9.0'\naddopts = ['--ignore=docs_src']",
        None,
        None,
        true
    )]
    #[case(
        "[tool.pytest]\naddopts = ['--ignore=docs_src']",
        None,
        Some(false),
        false
    )]
    #[case(
        "[tool.pytest]\naddopts = ['--ignore=docs_src']",
        Some(""),
        None,
        false
    )]
    #[case(
        "[tool.pytest]\naddopts = ['--ignore=docs_src']\ncollect_imported_tests = false",
        None,
        None,
        false
    )]
    #[case(
        "[tool.pytest]\naddopts = ['--ignore-glob=docs*', '--ignore=', '--ignore', '-q', '--', '--ignore=x']",
        None,
        None,
        false
    )]
    #[case(
        "[tool.pytest]\naddopts = ['--ignore=x']\ntestpaths = ['checks.py']",
        None,
        None,
        false
    )]
    #[case("[project]\ndependencies = ['pytest']", None, Some(true), false)]
    fn pytest_imported_test_defaults(
        #[case] pyproject: &str,
        #[case] karva: Option<&str>,
        #[case] pytest_discovery: Option<bool>,
        #[case] expected: bool,
    ) {
        assert_eq!(
            discovery_settings(pyproject, karva, pytest_discovery).collect_imported_tests,
            expected
        );
    }

    #[test]
    fn discovery_rejects_missing_in_memory_directory() {
        let path = Utf8Path::new("/missing");
        let error = ProjectMetadata::discover_with(
            path,
            PythonVersion::default(),
            &InMemoryFileSystem::default(),
        )
        .expect_err("missing path should not be a project");

        assert!(
            matches!(error, ProjectMetadataError::NotADirectory(path) if path == Utf8Path::new("/missing"))
        );
    }

    #[test]
    fn git_marker_probe_errors_preserve_default_project_discovery() {
        let root = Utf8Path::new("/workspace");
        let mut file_system = InMemoryFileSystem::default();
        file_system.directory(root);
        file_system
            .metadata_errors
            .insert(root.join(".git"), ErrorKind::PermissionDenied);
        let metadata = ProjectMetadata::discover_with(root, PythonVersion::default(), &file_system)
            .expect("a failed marker probe must not fail discovery");
        assert_eq!(metadata.root(), root);
    }
}

/// Returns `true` if the pyproject contains a `[tool.karva]` section.
fn has_karva_section(pyproject: Option<&PyProject>) -> bool {
    pyproject.is_some_and(|project| project.karva().is_some())
}

fn check_required_version(config: &Config, path: &Utf8Path) -> Result<(), ProjectMetadataError> {
    config
        .check_required_version(karva_version::version())
        .map_err(|source| ProjectMetadataError::IncompatibleVersion {
            path: path.to_path_buf(),
            source,
        })
}

#[derive(Debug, Error)]
/// Failure while discovering or loading project configuration.
pub enum ProjectMetadataError {
    /// Discovery started from a path that is not a directory.
    #[error("project path '{0}' is not a directory")]
    NotADirectory(Utf8PathBuf),

    /// A discovered `pyproject.toml` could not be loaded.
    #[error("{path} is not a valid `pyproject.toml`")]
    InvalidPyProject {
        /// Parsing or filesystem failure.
        source: Box<PyProjectError>,

        /// Configuration path that failed.
        path: Utf8PathBuf,
    },

    /// An explicit or discovered `karva.toml` could not be loaded.
    #[error("{path} is not a valid `karva.toml`")]
    InvalidKarvaToml {
        /// Parsing, validation, or filesystem failure.
        source: Box<KarvaTomlError>,

        /// Configuration path that failed.
        path: Utf8PathBuf,
    },

    /// Running Karva version violates configured `required-version`.
    #[error("configuration at {path} is incompatible with this Karva version")]
    IncompatibleVersion {
        /// Configuration path declaring requirement.
        path: Utf8PathBuf,

        /// Version mismatch or internal version parse error.
        #[source]
        source: IncompatibleVersionError,
    },
}
