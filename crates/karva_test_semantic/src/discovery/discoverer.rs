use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;

use camino::{Utf8Path, Utf8PathBuf};
use karva_collector::{CollectedModule, CollectedPackage, read_python_source};
use karva_project::path::{TestPath, TestPathFunction};
use karva_python_semantic::ModulePath;
use pyo3::prelude::*;
use ruff_python_ast::{PythonVersion, Stmt};
use ruff_python_parser::{Mode, ParseOptions, parse_unchecked};

use crate::collection::TestFunctionCollector;
use crate::discovery::models::function::SelectedCases;
use crate::discovery::visitor::{
    FixtureProviders, ModuleDefinitions, discover, discover_explicit_plugin, is_generator,
};
use crate::discovery::{
    DiscoveredModule, DiscoveredPackage, DiscoveryError, DiscoveryIssue, DiscoveryOutput,
};
use crate::extensions::fixtures::{DiscoveredFixture, RejectedFixture};
use crate::extensions::tags::validation::unknown_tags;
use crate::{Context, SelectedFunction};

/// Maps `(file path, function name)` to the parametrize indices the worker
/// should run for that function.
///
/// `None` means the function appeared without an `[idx]` suffix at least once,
/// so every case should run. `Some(indices)` means only those indices.
type CaseFilterMap = HashMap<(Utf8PathBuf, String), SelectedCases>;

/// Discovers test functions and fixtures from Python source files.
///
/// Handles the conversion from collected AST information to fully discovered
/// test entities by importing Python modules and resolving function references.
pub struct StandardDiscoverer<'ctx, 'a> {
    /// Reference to the test execution context.
    context: &'ctx Context<'a>,

    /// Ordered issues produced across all modules in the package tree.
    issues: Vec<DiscoveryIssue>,

    /// Parsed modules that provide fixtures imported by other modules.
    fixture_providers: FixtureProviders,

    /// Active conftest hooks, outermost first. Sibling packages never share local hooks.
    generation_hooks: Vec<Py<PyAny>>,
}

impl<'ctx, 'a> StandardDiscoverer<'ctx, 'a> {
    pub fn new(context: &'ctx Context<'a>) -> Self {
        Self {
            context,
            issues: Vec::new(),
            fixture_providers: FixtureProviders::default(),
            generation_hooks: Vec::new(),
        }
    }

    pub(crate) fn discover_with_py(
        mut self,
        py: Python<'_>,
        functions: Vec<SelectedFunction>,
        tests: &[(usize, Option<usize>)],
    ) -> DiscoveryOutput {
        let cwd = self.context.cwd();

        if super::ensure_import_root(py, cwd).is_err() {
            return DiscoveryOutput {
                package: DiscoveredPackage::new(cwd.to_path_buf()),
                issues: self.issues,
            };
        }

        let mut selected_functions = Vec::with_capacity(functions.len());
        let mut counted_cases = Vec::with_capacity(functions.len());
        for function in functions {
            selected_functions.push(match function.path {
                Ok(TestPath::Function(path)) => Some(path),
                Ok(TestPath::Directory(_) | TestPath::File(_)) | Err(_) => None,
            });
            counted_cases.push(function.counted_cases);
        }

        let preserve_order = self.context.settings().test().failed_first;
        let case_filter =
            build_case_filter(&selected_functions, &counted_cases, tests, preserve_order);
        let test_order = if preserve_order {
            let mut seen_tests = HashSet::new();
            tests
                .iter()
                .filter(|test| seen_tests.insert(**test))
                .filter_map(|(position, case)| {
                    let function = selected_functions.get(*position)?.as_ref()?;
                    Some((function.path.clone(), function.function_name.clone(), *case))
                })
                .collect()
        } else {
            Vec::new()
        };

        let collector =
            TestFunctionCollector::new(self.context.cwd(), self.context.collection_settings());

        let collected_package =
            match collector.collect_all(selected_functions.into_iter().flatten().collect()) {
                Ok(package) => package,
                Err(error) => {
                    self.issues
                        .push(DiscoveryIssue::Error(DiscoveryError::Collection(error)));
                    return DiscoveryOutput {
                        package: DiscoveredPackage::new(cwd.to_path_buf()),
                        issues: self.issues,
                    };
                }
            };

        let mut session_package = self.convert_package(py, collected_package, &case_filter);
        for name in &self.context.settings().test().fixture_providers {
            if session_package
                .plugin_modules()
                .iter()
                .any(|module| module.name() == name)
            {
                continue;
            }
            match self.convert_explicit_plugin(py, name) {
                Ok(module) => session_package.add_plugin_module(module),
                Err(error) => self
                    .issues
                    .push(DiscoveryIssue::Error(DiscoveryError::Import {
                        module_name: name.clone(),
                        reason: error.to_string(),
                    })),
            }
        }
        session_package.set_test_order(test_order);

        session_package.shrink();

        session_package.set_framework_module(discover_framework_fixtures(
            py,
            self.context.python_version(),
        ));

        DiscoveryOutput {
            package: session_package,
            issues: self.issues,
        }
    }

    /// Convert a collected package to a discovered package by importing Python modules
    /// and resolving test functions and fixtures.
    fn convert_package(
        &mut self,
        py: Python,
        collected_package: CollectedPackage,
        case_filter: &CaseFilterMap,
    ) -> DiscoveredPackage {
        let CollectedPackage {
            path,
            modules,
            packages,
            configuration_module,
        } = collected_package;

        let inherited_hooks = self.generation_hooks.len();
        let mut discovered_package = DiscoveredPackage::new(path);

        if let Some(collected_module) = configuration_module {
            let configuration_module = self.convert_module(py, collected_module, case_filter);
            let plugin_names = configuration_module.pytest_plugins().to_vec();
            discovered_package.set_configuration_module(Some(configuration_module));
            for plugin_name in plugin_names {
                match self.convert_explicit_plugin(py, &plugin_name) {
                    Ok(module) => discovered_package.add_plugin_module(module),
                    Err(error) => {
                        tracing::debug!(plugin = plugin_name, %error, "Skipping unavailable pytest plugin");
                    }
                }
            }
        }

        for collected_module in modules.into_values() {
            let issues = self.issues.len();
            let path = collected_module.path.path().clone();
            discovered_package.add_direct_module(self.convert_module(
                py,
                collected_module,
                case_filter,
            ));
            // Another worker importing this file would report the same problems.
            if self.issues.len() > issues
                && let Some(claims) = self.context.claims()
            {
                claims.claim_file(&path);
            }
        }

        for collected_subpackage in packages.into_values() {
            discovered_package.add_direct_subpackage(self.convert_package(
                py,
                collected_subpackage,
                case_filter,
            ));
        }

        self.generation_hooks.truncate(inherited_hooks);
        discovered_package
    }

    fn convert_explicit_plugin(
        &mut self,
        py: Python,
        plugin_name: &str,
    ) -> PyResult<DiscoveredModule> {
        let py_module = py.import(plugin_name)?;
        let file_name = py_module.getattr("__file__")?.extract::<String>()?;
        let file_path = Utf8Path::new(&file_name);
        let source_text = read_python_source(file_path)?;
        let module_path =
            ModulePath::new_with_name(file_path.to_path_buf(), plugin_name.to_owned());
        let mut module = DiscoveredModule::new_with_source(module_path, source_text);
        self.issues.extend(discover_explicit_plugin(
            self.context,
            py,
            &mut module,
            &mut self.fixture_providers,
            py_module,
        ));
        Ok(module)
    }

    fn convert_module(
        &mut self,
        py: Python,
        collected_module: CollectedModule,
        case_filter: &CaseFilterMap,
    ) -> DiscoveredModule {
        let CollectedModule {
            path,
            module_type: _,
            source_text,
            module_body,
            test_function_defs,
            test_function_selectors,
            doctests,
            fixture_function_defs,
            ..
        } = collected_module;

        let module_file_path = path.path().clone();
        let mut module = DiscoveredModule::new_with_source(path, source_text);

        if self.context.settings().test().strict_tags {
            let mut has_unknown_tags = false;
            for (index, function) in test_function_defs
                .iter()
                .chain(&fixture_function_defs)
                .enumerate()
            {
                for unknown in unknown_tags(function, self.context.settings().tags()) {
                    self.issues
                        .push(DiscoveryIssue::Error(DiscoveryError::UnknownTag {
                            source_file: test_function_selectors
                                .as_ref()
                                .and_then(|s| s.source(index))
                                .cloned()
                                .unwrap_or_else(|| module.source_file()),
                            name: unknown.name,
                            range: unknown.range,
                            suggestion: unknown.suggestion,
                        }));
                    has_unknown_tags = true;
                }
            }
            if has_unknown_tags {
                return module;
            }
        }

        let test_function_defs: Vec<_> = if case_filter.is_empty() {
            test_function_defs
                .into_iter()
                .enumerate()
                .map(|(index, def)| {
                    let selector = test_function_selectors
                        .as_ref()
                        .and_then(|names| names.get(index))
                        .cloned()
                        .unwrap_or_else(|| def.name.to_string());
                    (def, SelectedCases::default(), selector)
                })
                .collect()
        } else {
            test_function_defs
                .into_iter()
                .enumerate()
                .map(|(index, def)| {
                    let selector = test_function_selectors
                        .as_ref()
                        .and_then(|names| names.get(index))
                        .cloned()
                        .unwrap_or_else(|| def.name.to_string());
                    let key = (module_file_path.clone(), selector.clone());
                    let filter = case_filter.get(&key).cloned().unwrap_or_default();
                    (def, filter, selector)
                })
                .collect()
        };

        self.issues.extend(discover(
            self.context,
            py,
            &mut module,
            &mut self.fixture_providers,
            &mut self.generation_hooks,
            ModuleDefinitions {
                body: module_body,
                tests: test_function_defs,
                selectors: test_function_selectors,
                doctests,
                fixtures: fixture_function_defs,
            },
        ));

        module
    }
}

/// Collects the parametrize cases selected for each function.
///
/// Functions that run every case are left out. Any selector without a case wins
/// over selectors that name one; otherwise the cases are merged.
fn build_case_filter(
    functions: &[Option<TestPathFunction>],
    counted_cases: &[Option<usize>],
    tests: &[(usize, Option<usize>)],
    preserve_order: bool,
) -> CaseFilterMap {
    let mut selected = vec![Some(Vec::new()); functions.len()];
    for (position, case) in tests {
        let Some(cases) = selected.get_mut(*position) else {
            continue;
        };
        match (case, cases.as_mut()) {
            (Some(case), Some(cases)) => cases.push(*case),
            (None, _) => *cases = None,
            (Some(_), None) => {}
        }
    }

    functions
        .iter()
        .zip(selected)
        .zip(counted_cases)
        .filter_map(|((function, cases), counted)| {
            let function = function.as_ref()?;
            let mut cases = cases?;
            if preserve_order {
                let mut seen = HashSet::new();
                cases.retain(|case| seen.insert(*case));
            } else {
                cases.sort_unstable();
                cases.dedup();
            }
            Some((
                (function.path.clone(), function.function_name.clone()),
                SelectedCases {
                    indices: Some(cases),
                    counted: *counted,
                },
            ))
        })
        .collect()
}

/// Discovers all fixtures defined in `karva._builtins` by importing the module at
/// runtime and parsing its source file.
///
/// Returns a synthetic `DiscoveredModule` holding the discovered fixtures, or
/// `None` if `karva._builtins` cannot be imported or parsed. The returned
/// module is intended to be attached to the session root's `framework_module`
/// slot so that fixture resolution walks through it via `HasFixtures`.
///
/// Any failure to locate, read, or parse the module is logged at warn level
/// so users who end up with an empty framework module (and thus "fixture not
/// found" errors for `tmp_path`, `monkeypatch`, etc.) can trace the cause.
fn discover_framework_fixtures(
    py: Python<'_>,
    python_version: PythonVersion,
) -> Option<DiscoveredModule> {
    let builtins_module = match py.import("karva._builtins") {
        Ok(module) => module,
        Err(err) => {
            tracing::warn!("Failed to import `karva._builtins`: {err}");
            return None;
        }
    };

    let file_path_obj = match builtins_module.getattr("__file__") {
        Ok(obj) => obj,
        Err(err) => {
            tracing::warn!("`karva._builtins` is missing a `__file__` attribute: {err}");
            return None;
        }
    };
    let file_path_str: String = match file_path_obj.extract() {
        Ok(path) => path,
        Err(err) => {
            tracing::warn!("`karva._builtins.__file__` is not a string: {err}");
            return None;
        }
    };
    let Some(utf8_path) = Utf8Path::from_path(Path::new(&file_path_str)) else {
        tracing::warn!("`karva._builtins.__file__` ({file_path_str}) is not valid UTF-8");
        return None;
    };

    let source_text = match read_python_source(utf8_path) {
        Ok(text) => text,
        Err(err) => {
            tracing::warn!("Failed to read `karva._builtins` source at {utf8_path}: {err}");
            return None;
        }
    };

    let module_path = ModulePath::new_with_name(utf8_path, "karva._builtins".to_string());

    let mut parse_options = ParseOptions::from(Mode::Module);
    parse_options = parse_options.with_target_version(python_version);
    let Some(parsed) = parse_unchecked(&source_text, parse_options).try_into_module() else {
        tracing::warn!("Failed to parse `karva._builtins` as a Python module");
        return None;
    };

    let mut framework_module = DiscoveredModule::new_with_source(module_path.clone(), source_text);

    for stmt in parsed.into_syntax().body {
        let Stmt::FunctionDef(function_def) = stmt else {
            continue;
        };
        if function_def.name.starts_with('_') {
            continue;
        }
        let fixture_name = function_def.name.to_string();
        let is_gen = is_generator(&function_def);
        let stmt_rc = Rc::new(function_def);
        match DiscoveredFixture::try_from_function(
            py,
            Rc::clone(&stmt_rc),
            &builtins_module,
            &module_path,
            framework_module.source_file(),
            is_gen,
        ) {
            Ok(fixture) => framework_module.add_fixture(fixture),
            Err(err) => {
                let source_file = framework_module.source_file();
                framework_module.add_rejected_fixture(RejectedFixture::new(
                    fixture_name.clone(),
                    err.value(py).to_string(),
                    stmt_rc,
                    source_file,
                    module_path.clone(),
                ));
                tracing::warn!(
                    "Failed to discover framework fixture `{fixture_name}` from `karva._builtins`: {err}"
                );
            }
        }
    }

    Some(framework_module)
}

#[cfg(test)]
mod tests {
    use camino::Utf8PathBuf;
    use karva_project::path::TestPathFunction;
    use rstest::rstest;

    use super::build_case_filter;

    #[rstest]
    fn case_filter_deduplicates_nonadjacent_indices(#[values(false, true)] preserve_order: bool) {
        let function = TestPathFunction {
            path: Utf8PathBuf::from("test.py"),
            function_name: "test_case".to_string(),
            parametrize_index: None,
        };
        let key = (function.path.clone(), function.function_name.clone());

        let filter = build_case_filter(
            &[Some(function)],
            &[Some(3)],
            &[(0, Some(2)), (0, Some(0)), (0, Some(2))],
            preserve_order,
        );

        let selected = filter.get(&key).expect("selected cases");
        let expected = if preserve_order {
            vec![2, 0]
        } else {
            vec![0, 2]
        };
        assert_eq!(selected.indices, Some(expected));
        assert_eq!(selected.counted, Some(3));
    }

    #[test]
    fn selecting_a_whole_function_runs_every_case() {
        let function = TestPathFunction {
            path: Utf8PathBuf::from("test.py"),
            function_name: "test_case".to_string(),
            parametrize_index: None,
        };

        let filter = build_case_filter(
            &[Some(function)],
            &[Some(3)],
            &[(0, Some(2)), (0, None), (0, Some(1))],
            false,
        );

        assert!(filter.is_empty());
    }
}
