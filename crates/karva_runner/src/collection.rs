use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::thread;

use anyhow::{Context as _, Result};
use camino::{Utf8Path, Utf8PathBuf};
use crossbeam_channel::unbounded;
use globset::{GlobBuilder, GlobSet};
use ignore::types::Types;
use ignore::{WalkBuilder, WalkState};
use karva_collector::{
    CollectedModule, CollectedPackage, CollectionSettings, ModuleType, collect_file_for_scheduling,
};
use karva_project::path::{TestPath, TestPathFunction, absolute};

/// Discovers test modules concurrently in the controller process.
///
/// Workers receive already-selected test paths, so repeating this directory
/// walk inside each worker would multiply collection cost.
pub struct ParallelCollector<'a> {
    /// Project root used to resolve collected module names.
    cwd: &'a Utf8Path,

    /// Syntax and discovery rules shared with single-file collection.
    settings: CollectionSettings<'a>,

    /// Optional directory-only filter, compiled once for all roots.
    python_files: Option<GlobSet>,

    /// Exact paths to prune before reading modules or descending into directories.
    ignored_paths: HashSet<PathBuf>,

    /// Keep discovery within the requested execution parallelism.
    num_workers: usize,
}

enum CollectionMessage {
    Module(CollectedModule),
    Error(anyhow::Error),
}

impl<'a> ParallelCollector<'a> {
    /// Creates a controller-side collector rooted at `cwd`.
    pub fn new(cwd: &'a Utf8Path, settings: CollectionSettings<'a>, num_workers: usize) -> Self {
        Self {
            cwd,
            settings,
            num_workers,
            python_files: None,
            ignored_paths: HashSet::new(),
        }
    }

    pub(super) fn with_ignored_paths(mut self, paths: &[String]) -> Self {
        self.ignored_paths = paths
            .iter()
            .map(|path| absolute(path, self.cwd).into_std_path_buf())
            .collect();
        self
    }

    /// Match relative patterns against trailing path components at any depth.
    pub(super) fn with_python_files(mut self, patterns: Option<&[String]>) -> Result<Self> {
        if let Some(patterns) = patterns {
            let mut builder = GlobSet::builder();
            for pattern in patterns {
                builder.add(
                    GlobBuilder::new(&format!("**/{pattern}"))
                        // Pytest matches path patterns against the whole path, including separators.
                        .literal_separator(!pattern.contains('/'))
                        .build()
                        .with_context(|| format!("invalid python-files pattern `{pattern}`"))?,
                );
            }
            self.python_files = Some(builder.build()?);
        }
        Ok(self)
    }

    /// Walks a directory concurrently while serializing package mutation on a receiver thread.
    fn collect_directory(&self, path: &Utf8PathBuf) -> Result<CollectedPackage> {
        let (tx, rx) = unbounded::<CollectionMessage>();

        let cloned_path = path.clone();

        // Spawn receiver thread to collect results
        let receiver_handle = thread::spawn(move || {
            let mut package = CollectedPackage::new(cloned_path);
            let mut first_error = None;

            for message in rx {
                match message {
                    CollectionMessage::Module(collected_module) => {
                        match collected_module.module_type() {
                            ModuleType::Test => {
                                package.add_module(collected_module);
                            }
                            ModuleType::Configuration => {
                                package.add_configuration_module(collected_module);
                            }
                        }
                    }
                    CollectionMessage::Error(error) => {
                        if first_error.is_none() {
                            first_error = Some(error);
                        }
                    }
                }
            }

            if let Some(error) = first_error {
                Err(error)
            } else {
                Ok(package)
            }
        });

        let walker = self.create_parallel_walker(path)?;

        walker.run(|| {
            let tx = tx.clone();

            Box::new(move |entry| {
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(error) => {
                        if let Err(err) = tx.send(CollectionMessage::Error(
                            anyhow::Error::new(error).context("failed to walk test directory"),
                        )) {
                            tracing::warn!("failed to send walk error from worker thread: {err}");
                        }
                        return WalkState::Quit;
                    }
                };

                // Explicit roots take precedence over pytest's directory-walk exclusions.
                if entry.depth() > 0 && self.ignored_paths.contains(entry.path()) {
                    return WalkState::Skip;
                }

                if !entry.file_type().is_some_and(|ft| ft.is_file()) {
                    return WalkState::Continue;
                }

                let Ok(file_path) = Utf8PathBuf::from_path_buf(entry.into_path()) else {
                    return WalkState::Continue;
                };

                if let Some(patterns) = &self.python_files
                    && matches!(ModuleType::from(&file_path), ModuleType::Test)
                    && !patterns.is_match(&file_path)
                {
                    return WalkState::Continue;
                }

                match collect_file_for_scheduling(&file_path, self.cwd, &self.settings, &[]) {
                    Ok(Some(module)) => {
                        if let Err(err) = tx.send(CollectionMessage::Module(module)) {
                            tracing::warn!(
                                "failed to send collected module from worker thread: {err}"
                            );
                            return WalkState::Quit;
                        }
                    }
                    Ok(None) => {}
                    Err(error) => {
                        if let Err(err) = tx.send(CollectionMessage::Error(error.into())) {
                            tracing::warn!(
                                "failed to send collection error from worker thread: {err}"
                            );
                            return WalkState::Quit;
                        }
                    }
                }

                WalkState::Continue
            })
        });

        // Drop the original sender to close the channel
        drop(tx);

        let package = receiver_handle
            .join()
            .map_err(|_| anyhow::anyhow!("Test collection thread panicked"))??;

        Ok(package)
    }

    /// Collects explicit files, functions, and directories into one package tree.
    ///
    /// Parse each selected file at its first selector. Whole-file selections
    /// still need explicit selectors for functions without a test prefix.
    pub fn collect_all(&self, test_paths: Vec<TestPath>) -> Result<CollectedPackage> {
        let mut session_package = CollectedPackage::new(self.cwd.to_path_buf());
        let mut selections = HashMap::<_, HashMap<String, Option<Vec<usize>>>>::new();
        for path in &test_paths {
            if let TestPath::Function(function) = path {
                let cases = selections
                    .entry(function.path.clone())
                    .or_default()
                    .entry(function.function_name.clone())
                    .or_insert_with(|| Some(Vec::new()));
                if let Some(index) = function.parametrize_index {
                    if let Some(indices) = cases {
                        indices.push(index);
                    }
                } else {
                    *cases = None;
                }
            }
        }

        for path in test_paths {
            match path {
                TestPath::Directory(dir_path) => {
                    let package = self.collect_directory(&dir_path)?;
                    session_package.add_package(package);
                }
                TestPath::Function(TestPathFunction {
                    path: file_path, ..
                }) => {
                    let Some(selectors) = selections.remove(&file_path) else {
                        continue;
                    };
                    let names = selectors.keys().cloned().collect::<Vec<_>>();
                    if let Some(mut module) =
                        collect_file_for_scheduling(&file_path, self.cwd, &self.settings, &names)?
                    {
                        module.select_cases(&selectors);
                        session_package.add_module(module);
                    }
                }
                TestPath::File(file_path) => {
                    if let Some(module) =
                        collect_file_for_scheduling(&file_path, self.cwd, &self.settings, &[])?
                    {
                        session_package.add_module(module);
                    }
                }
            }
        }

        session_package.shrink();

        Ok(session_package)
    }

    fn walker_threads(&self, available: usize) -> usize {
        // Zero asks ignore to pick its own thread count.
        self.num_workers.min(available).max(1)
    }

    /// Creates a configured parallel directory walker for Python file discovery.
    fn create_parallel_walker(&self, path: &Utf8PathBuf) -> Result<ignore::WalkParallel> {
        let num_threads = karva_static::max_parallelism()
            .context("Failed to determine collection worker count")?
            .get();

        Ok(WalkBuilder::new(path)
            .threads(self.walker_threads(num_threads))
            .standard_filters(true)
            .require_git(false)
            .git_global(false)
            .parents(true)
            .follow_links(true)
            .git_ignore(self.settings.respect_ignore_files)
            .types(python_file_types()?)
            .build_parallel())
    }
}

fn python_file_types() -> Result<Types> {
    let mut types = ignore::types::TypesBuilder::new();
    types
        .add("python", "*.py")
        .context("failed to register Python file pattern")?;
    types.select("python");
    types
        .build()
        .context("failed to build Python file type matcher")
}

#[cfg(test)]
mod tests {
    use indoc::indoc;

    use super::*;

    use ruff_python_ast::PythonVersion;

    fn temp_path(dir: &tempfile::TempDir) -> &Utf8Path {
        Utf8Path::from_path(dir.path()).expect("temp path should be UTF-8")
    }

    fn collection_settings() -> CollectionSettings<'static> {
        CollectionSettings {
            python_version: PythonVersion::PY312,
            python_classes: None,
            test_function_prefix: "test_",
            respect_ignore_files: true,
            collect_fixtures: false,
            collect_imported_tests: false,
            collect_doctests: false,
        }
    }

    #[rstest::rstest]
    #[case(1, 8, 1)]
    #[case(2, 8, 2)]
    #[case(8, 2, 2)]
    #[case(0, 8, 1)]
    fn discovery_respects_worker_and_host_limits(
        #[case] requested: usize,
        #[case] available: usize,
        #[case] expected: usize,
    ) {
        let collector =
            ParallelCollector::new(Utf8Path::new("."), collection_settings(), requested);
        assert_eq!(collector.walker_threads(available), expected);
    }

    #[test]
    fn scheduling_collection_discards_module_context() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let root = temp_path(&temp_dir);
        let test_path = root.join("test_sample.py");
        std::fs::write(
            &test_path,
            indoc! {r#"
                """Example.

                >>> 1 + 1
                2
                """
                value = 1
                def test_sample(): assert value == 1
            "#},
        )
        .expect("write test file");
        let mut settings = collection_settings();
        settings.collect_doctests = true;

        let module = collect_file_for_scheduling(&test_path, root, &settings, &[])
            .expect("collect file")
            .expect("module should collect");

        assert_eq!(module.test_function_defs[0].name.as_str(), "test_sample");
        assert_eq!(module.doctests[0].name, "doctest:@module");
        assert_eq!(module.source_text, "");
        assert!(module.module_body.is_empty());
    }

    #[test]
    fn selectors_for_one_file_are_collected_in_a_single_pass() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let root = temp_path(&temp_dir);
        let test_path = root.join("test_sample.py");
        std::fs::write(
            &test_path,
            "def test_a(): pass\ndef test_b(): pass\ndef test_c(): pass\n",
        )
        .expect("write test file");
        let select = |name: &str| {
            TestPath::Function(TestPathFunction {
                path: test_path.clone(),
                function_name: name.to_string(),
                parametrize_index: None,
            })
        };

        let package = ParallelCollector::new(root, collection_settings(), 1)
            .collect_all(vec![
                select("test_c"),
                select("test_missing"),
                select("test_a"),
                select("test_c"),
            ])
            .expect("collect selectors");

        // One pass yields source order; a pass per selector would yield selector order.
        let names = package.modules[&test_path]
            .test_function_defs
            .iter()
            .map(|function| function.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(names, ["test_a", "test_c"]);
    }

    #[cfg(unix)]
    #[test]
    fn collect_directory_reports_walker_errors() {
        use std::os::unix::fs::symlink;

        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let root = temp_path(&temp_dir);
        let test_path = root.join("test_sample.py");
        std::fs::write(&test_path, "def test_sample(): pass\n").expect("write test file");
        symlink(root, root.join("loop")).expect("create symlink loop");

        let collector = ParallelCollector::new(root, collection_settings(), 1);

        let error = collector
            .collect_directory(&root.to_path_buf())
            .expect_err("walker loop should fail collection");

        let error = error.to_string();
        assert!(
            error.contains("failed to walk test directory"),
            "unexpected error: {error}"
        );
    }
}
