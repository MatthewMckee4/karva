//! Imports supported pytest project settings as fallbacks for Karva configuration.

use std::borrow::Cow;
use std::path::Path;

use ruff_python_stdlib::identifiers::is_identifier;
use serde::{Deserialize, Serialize};

use crate::options::{Config, DEFAULT_PROFILE, TestOptions};

#[derive(Deserialize, Serialize, Debug, Default, Clone, PartialEq, Eq)]
/// Supported subset of `[tool.pytest]`; unrelated pytest options are ignored.
pub struct PytestOptions {
    /// Filename patterns from native pytest TOML configuration.
    python_files: Option<PytestList>,

    /// Prefixes and globs for test class names.
    python_classes: Option<PytestList>,

    /// Command-line arguments supplied by the project.
    addopts: Option<PytestList>,

    /// An explicit collection scope signals that pytest controls discovery.
    testpaths: Option<PytestList>,

    /// Explicit imported-test policy in native pytest TOML.
    collect_imported_tests: Option<bool>,

    /// Legacy pytest options stored in `pyproject.toml`.
    ini_options: Option<PytestIniOptions>,
}

#[derive(Deserialize, Serialize, Debug, Default, Clone, PartialEq, Eq)]
/// Supported settings from `[tool.pytest.ini_options]`.
struct PytestIniOptions {
    /// Shell-style filename patterns for directory collection.
    python_files: Option<PytestList>,

    /// Prefixes and globs for test class names.
    python_classes: Option<PytestList>,

    /// Command-line arguments supplied by the project.
    addopts: Option<PytestList>,

    /// An explicit collection scope signals that pytest controls discovery.
    testpaths: Option<PytestList>,

    /// Ordered Python warning filters; later matching entries win.
    filterwarnings: Option<PytestList>,

    /// Whether pytest collects explicitly imported test functions and classes.
    collect_imported_tests: Option<bool>,
}

/// Pytest accepts either a TOML array or a string split according to the option.
#[derive(Deserialize, Serialize, Debug, Clone, PartialEq, Eq)]
#[serde(untagged)]
enum PytestList {
    String(String),
    List(Vec<String>),
}

impl PytestOptions {
    /// Native arrays already contain individual arguments. Only strings need shell splitting.
    fn addopts(&self) -> Cow<'_, [String]> {
        match self
            .addopts
            .as_ref()
            .or_else(|| self.ini_options.as_ref()?.addopts.as_ref())
        {
            Some(PytestList::List(args)) => Cow::Borrowed(args),
            Some(PytestList::String(line)) => Cow::Owned(shlex::split(line).unwrap_or_default()),
            None => Cow::Borrowed(&[]),
        }
    }

    /// Extract literal exclusions without interpreting paths as glob patterns.
    fn ignored_paths(&self) -> Vec<String> {
        let args = self.addopts();
        let mut args = args
            .iter()
            .map(String::as_str)
            .take_while(|arg| *arg != "--")
            .peekable();
        let mut paths = Vec::new();
        while let Some(arg) = args.next() {
            let path = if arg == "--ignore" {
                args.next_if(|value| !value.starts_with('-'))
            } else {
                arg.strip_prefix("--ignore=")
            };
            if let Some(path) = path.filter(|path| !path.is_empty()) {
                paths.push(path.to_owned());
            }
        }
        paths
    }

    /// Pytest collects explicitly named files even outside its filename patterns.
    /// Keep broad discovery if applying the defaults could hide such a file.
    pub(super) fn discovery_exclusions(&self) -> Option<Vec<String>> {
        fn directories_only<'a>(paths: impl Iterator<Item = &'a str>) -> bool {
            let mut paths = paths
                .map(str::trim)
                .filter(|path| !path.is_empty())
                .peekable();
            paths.peek().is_some()
                && paths.all(|path| {
                    !Path::new(path)
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("py"))
                })
        }

        let ignored = self.ignored_paths();
        let infer = match self
            .testpaths
            .as_ref()
            .or_else(|| self.ini_options.as_ref()?.testpaths.as_ref())
        {
            Some(PytestList::String(paths)) => directories_only(paths.split_whitespace()),
            Some(PytestList::List(paths)) => directories_only(paths.iter().map(String::as_str)),
            None => !ignored.is_empty(),
        };
        infer.then_some(ignored)
    }

    /// Explicit patterns take precedence over either discovery default.
    pub(super) fn apply_discovery_patterns(&self, config: &mut Config) {
        let files = self
            .python_files
            .as_ref()
            .or_else(|| self.ini_options.as_ref()?.python_files.as_ref());
        let classes = self
            .python_classes
            .as_ref()
            .or_else(|| self.ini_options.as_ref()?.python_classes.as_ref());
        if files.is_none() && classes.is_none() {
            return;
        }
        let options = config
            .profile
            .entry(DEFAULT_PROFILE.to_owned())
            .or_default();
        let test = options.test.get_or_insert_default();
        for (target, patterns) in [
            (&mut test.python_files, files),
            (&mut test.python_classes, classes),
        ] {
            if let Some(patterns) = patterns {
                target.get_or_insert_with(|| match patterns {
                    PytestList::List(patterns) => patterns.clone(),
                    PytestList::String(line) => {
                        line.split_whitespace().map(str::to_owned).collect()
                    }
                });
            }
        }
    }

    /// Only dotted module names identify providers unambiguously. Bare names
    /// can refer to pytest builtins or entry points unrelated to import names.
    pub(super) fn apply_fixture_providers(&self, config: &mut Config) {
        let args = self.addopts();
        let mut providers = Vec::new();
        let mut args = args
            .iter()
            .map(String::as_str)
            .take_while(|arg| *arg != "--");
        while let Some(arg) = args.next() {
            let plugin = match arg.strip_prefix("-p") {
                Some("") => args.next(),
                Some(name) => Some(name.trim_start_matches('=')),
                None => continue,
            };
            let Some(plugin) = plugin else { break };
            if let Some(disabled) = plugin.strip_prefix("no:") {
                providers.retain(|name| name != disabled);
            } else if plugin.contains('.') && plugin.split('.').all(is_identifier) {
                providers.push(plugin.to_owned());
            }
        }
        if !providers.is_empty() {
            let options = config
                .profile
                .entry(DEFAULT_PROFILE.to_owned())
                .or_default();
            options
                .test
                .get_or_insert_default()
                .fixture_providers
                .get_or_insert(providers);
        }
    }

    /// Imports warning policy into the default profile without overriding an
    /// explicit Karva list, including an empty list. Normal profile and CLI
    /// resolution can replace the imported policy later.
    pub(super) fn apply_warning_filters(&self, config: &mut Config) {
        if let Some(filters) = self
            .ini_options
            .as_ref()
            .and_then(|options| options.filterwarnings.as_ref())
        {
            let options = config
                .profile
                .entry(DEFAULT_PROFILE.to_owned())
                .or_default();
            let test = options.test.get_or_insert_with(TestOptions::default);
            if test.warning_filters.is_none() {
                test.warning_filters = Some(match filters {
                    PytestList::List(filters) => filters.clone(),
                    PytestList::String(lines) => lines
                        .lines()
                        .map(str::trim)
                        .filter(|line| !line.is_empty())
                        .map(str::to_owned)
                        .collect(),
                });
            }
        }
    }

    /// Imports pytest's explicit imported-test policy when Karva has no override.
    pub(super) fn apply_imported_test_collection(&self, config: &mut Config) {
        let Some(value) = self
            .collect_imported_tests
            .or_else(|| self.ini_options.as_ref()?.collect_imported_tests)
        else {
            return;
        };
        let options = config
            .profile
            .entry(DEFAULT_PROFILE.to_owned())
            .or_default();
        let test = options.test.get_or_insert_with(TestOptions::default);
        if test.collect_imported_tests.is_none() {
            test.collect_imported_tests = Some(value);
        }
    }
}
