use std::collections::{BTreeMap, HashMap};

use camino::Utf8PathBuf;
use karva_python_semantic::ModulePath;
use ruff_python_ast::{Stmt, StmtFunctionDef};
use ruff_source_file::SourceFile;
use ruff_text_size::{TextRange, TextSize};

use crate::parametrize::ModuleParameters;
use crate::static_results::{NameEvidence, StaticResults};

/// The Python object whose docstring defines a doctest case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DoctestTarget {
    /// The containing Python module.
    Module,

    /// A module member, named relative to the containing module.
    Object(String),
}

/// One docstring containing examples scheduled as a single doctest case.
#[derive(Debug, Clone)]
pub struct CollectedDoctest {
    /// Python object that owns the docstring.
    pub target: DoctestTarget,

    /// Stable test selector.
    pub name: String,

    /// First executable prompt, or the docstring when no prompt range is available.
    pub range: TextRange,
}

/// Sparse metadata for class methods and explicitly selected parameter cases.
/// Ordinary modules need no selector metadata.
#[derive(Debug, Clone, Default)]
pub struct Selectors {
    pub(super) factory_bases: BTreeMap<String, String>,
    methods: BTreeMap<usize, String>,
    sources: BTreeMap<usize, SourceFile>,
    cases: BTreeMap<usize, Vec<usize>>,
}

impl Selectors {
    /// Expected parent for a class produced by a factory assignment.
    pub fn factory_base(&self, class: &str) -> Option<&str> {
        self.factory_bases.get(class).map(String::as_str)
    }

    /// Defining source for a method inherited from another module.
    pub fn source(&self, index: usize) -> Option<&SourceFile> {
        self.sources.get(&index)
    }

    /// Class-qualified name, when the definition is a method.
    pub fn get(&self, index: usize) -> Option<&String> {
        self.methods.get(&index)
    }
}

/// A collected module containing raw AST definitions and doctest metadata.
/// This is populated during the parallel collection phase.
#[derive(Debug, Clone)]
pub struct CollectedModule {
    /// Python import path and corresponding source path.
    pub path: ModulePath,

    /// Whether source defines tests or package configuration.
    pub module_type: ModuleType,

    /// The source text of the file (cached to avoid re-reading)
    pub source_text: String,

    /// Complete module statements retained for source-aware semantic checks.
    pub module_body: Box<[Stmt]>,

    /// Runtime bindings that can add cases beyond function decorators.
    parameters: ModuleParameters,

    /// Evidence retained before scheduling collection discards function bodies.
    uses_benchmark: bool,

    /// Keep unittest class and module lifecycle in one worker.
    pub has_unittest: bool,

    /// Test definitions; scheduling-only collection discards their bodies.
    pub test_function_defs: Vec<StmtFunctionDef>,

    /// Qualified class selectors aligned with `test_function_defs`.
    pub test_function_selectors: Option<Box<Selectors>>,

    /// Statically known case counts keyed by each definition's start offset.
    parametrize_case_counts: BTreeMap<TextSize, usize>,

    /// Result evidence, present only after scheduling collection.
    static_results: Option<Box<StaticResults>>,

    /// Docstrings containing doctest examples.
    pub doctests: Vec<CollectedDoctest>,

    /// Fixture function definitions (functions with fixture decorators)
    pub fixture_function_defs: Vec<StmtFunctionDef>,
}

impl CollectedModule {
    /// Whether module syntax refers to benchmark fixtures or metadata.
    pub fn uses_benchmark(&self) -> bool {
        self.uses_benchmark
    }

    /// Scheduling must leave hook-generated dimensions to the worker.
    pub fn may_generate_tests(&self) -> bool {
        self.parameters.hook
    }

    pub(super) fn new(
        path: ModulePath,
        module_type: ModuleType,
        module_body: &[Stmt],
        source_text: String,
    ) -> Self {
        Self {
            path,
            module_type,
            parameters: ModuleParameters::collect(module_body),
            uses_benchmark: crate::uses_benchmark(module_body),
            has_unittest: module_body.iter().any(|stmt| {
                matches!(stmt, Stmt::FunctionDef(function)
                if matches!(function.name.as_str(), "setUpModule" | "tearDownModule"))
            }),
            source_text,
            module_body: Box::default(),
            test_function_defs: Vec::new(),
            test_function_selectors: None,
            parametrize_case_counts: BTreeMap::new(),
            static_results: None,
            doctests: Vec::new(),
            fixture_function_defs: Vec::new(),
        }
    }

    /// Returns the case count determined at collection time.
    ///
    /// Unknown counts keep the whole function in one worker assignment.
    pub fn count_parametrize_cases(&self, function: &StmtFunctionDef) -> Option<usize> {
        if self.parameters.tags || self.parameters.hook {
            None
        } else {
            self.parametrize_case_counts
                .get(&function.range.start())
                .copied()
        }
    }

    /// Apply case selections by qualified name after collecting all selectors
    /// for this file together. A whole class takes precedence over a method case.
    pub fn select_cases(&mut self, selectors: &HashMap<String, Option<Vec<usize>>>) {
        for (index, function) in self.test_function_defs.iter().enumerate() {
            let name = self.test_selector(index, function);
            if name
                .split_once("::")
                .is_some_and(|(class, _)| selectors.contains_key(class))
            {
                continue;
            }
            if let Some(Some(cases)) = selectors.get(&name) {
                let mut cases = cases.clone();
                cases.sort_unstable();
                cases.dedup();
                self.test_function_selectors
                    .get_or_insert_with(Default::default)
                    .cases
                    .insert(index, cases);
            }
        }
    }

    /// Explicit indices for this scheduling unit. A bare selector runs every case.
    pub fn selected_cases(&self, index: usize) -> Option<&[usize]> {
        self.test_function_selectors
            .as_ref()?
            .cases
            .get(&index)
            .map(Vec::as_slice)
    }

    /// Returns the CLI selector for a collected definition.
    pub fn test_selector(&self, index: usize, function: &StmtFunctionDef) -> String {
        self.test_function_selectors
            .as_ref()
            .and_then(|names| names.get(index))
            .cloned()
            .unwrap_or_else(|| function.name.to_string())
    }

    /// What source establishes about the names of the tests this module reports,
    /// ignoring the configuration modules it inherits fixtures from.
    ///
    /// Doctests, module tags, and any test without recorded evidence are unknown.
    pub fn name_evidence(&self) -> NameEvidence {
        match &self.static_results {
            Some(results)
                if !self.parameters.tags
                    && self.doctests.is_empty()
                    && self
                        .test_function_defs
                        .iter()
                        .all(|function| results.has_test(function)) =>
            {
                results.evidence()
            }
            _ => NameEvidence::Unknown,
        }
    }

    /// Top-level modules [`Self::name_evidence`] assumes come from outside the
    /// project. A project file of the same name would invalidate it.
    pub fn trusted_modules(&self) -> impl Iterator<Item = &str> {
        self.static_results
            .iter()
            .flat_map(|results| results.trusted_modules())
    }

    /// Whether decorators leave `function` with its bare `module::function` name.
    pub fn has_exact_test_name(&self, function: &StmtFunctionDef) -> bool {
        !self.parameters.tags
            && self
                .static_results
                .as_ref()
                .is_some_and(|results| results.is_single(function))
    }

    pub(super) fn set_static_results(&mut self, results: StaticResults) {
        self.static_results = Some(Box::new(results));
    }

    pub(super) fn add_test_function_def(
        &mut self,
        function_def: StmtFunctionDef,
        case_count: Option<usize>,
    ) {
        if !self.parameters.tags
            && let Some(case_count) = case_count
        {
            self.parametrize_case_counts
                .insert(function_def.range.start(), case_count);
        }
        self.test_function_defs.push(function_def);
    }

    pub(super) fn set_test_function_source(&mut self, index: usize, source: SourceFile) {
        self.test_function_selectors
            .get_or_insert_with(Default::default)
            .sources
            .insert(index, source);
    }

    pub(super) fn set_test_function_selector(&mut self, index: usize, selector: String) {
        self.test_function_selectors
            .get_or_insert_with(Default::default)
            .methods
            .insert(index, selector);
    }

    pub(super) fn add_doctest(&mut self, doctest: CollectedDoctest) {
        self.doctests.push(doctest);
    }

    pub(super) fn add_fixture_function_def(&mut self, function_def: StmtFunctionDef) {
        self.fixture_function_defs.push(function_def);
    }

    fn file_path(&self) -> &Utf8PathBuf {
        self.path.path()
    }

    /// Returns whether module provides tests or package configuration.
    pub fn module_type(&self) -> ModuleType {
        self.module_type
    }

    fn is_empty(&self) -> bool {
        self.test_function_defs.is_empty()
            && self.doctests.is_empty()
            && self.fixture_function_defs.is_empty()
    }
}

/// A collected package containing collected modules and subpackages.
/// This is populated during the parallel collection phase.
#[derive(Debug, Clone)]
pub struct CollectedPackage {
    /// The root directory path of this package.
    pub path: Utf8PathBuf,

    /// Test modules directly contained in this package, keyed by file path.
    pub modules: HashMap<Utf8PathBuf, CollectedModule>,

    /// Subpackages contained in this package, keyed by directory path.
    pub packages: HashMap<Utf8PathBuf, Self>,

    /// The `conftest.py` configuration module for this package, if any.
    pub configuration_module: Option<CollectedModule>,
}

impl CollectedPackage {
    /// Creates an empty package rooted at `path`.
    pub fn new(path: Utf8PathBuf) -> Self {
        Self {
            path,
            modules: HashMap::new(),
            packages: HashMap::new(),
            configuration_module: None,
        }
    }

    fn path(&self) -> &Utf8PathBuf {
        &self.path
    }

    /// Add a module to this package.
    ///
    /// If the module path does not start with our path, do nothing.
    ///
    /// If the module path equals our path, use update method.
    ///
    /// Otherwise, strip the current path from the start and add the module to the appropriate sub-package.
    pub fn add_module(&mut self, module: CollectedModule) {
        if !module.file_path().starts_with(self.path()) {
            return;
        }

        if module.is_empty() {
            return;
        }

        let Some(parent_path) = module.file_path().parent() else {
            return;
        };

        if parent_path == self.path() {
            if let Some(existing_module) = self.modules.get_mut(module.file_path()) {
                existing_module.update(module);
            } else if module.module_type() == ModuleType::Configuration {
                self.update_configuration_module(module);
            } else {
                self.modules.insert(module.file_path().clone(), module);
            }
            return;
        }

        let Ok(relative_path) = module.file_path().strip_prefix(self.path()) else {
            return;
        };

        let Some(first_component) = relative_path.components().next() else {
            return;
        };

        let intermediate_path = self.path().join(first_component);

        if let Some(existing_package) = self.packages.get_mut(&intermediate_path) {
            existing_package.add_module(module);
        } else {
            let mut new_package = Self::new(intermediate_path);
            new_package.add_module(module);
            self.packages
                .insert(new_package.path().clone(), new_package);
        }
    }

    /// Set the configuration module (e.g., `conftest.py`) for this package.
    pub fn add_configuration_module(&mut self, module: CollectedModule) {
        self.configuration_module = Some(module);
    }

    /// Add a package to this package.
    ///
    /// If the package path equals our path, use update method.
    ///
    /// Otherwise, strip the current path from the start and add the package to the appropriate sub-package.
    pub fn add_package(&mut self, package: Self) {
        if !package.path().starts_with(self.path()) {
            return;
        }

        if package.path() == self.path() {
            self.update(package);
            return;
        }

        let Ok(relative_path) = package.path().strip_prefix(self.path()) else {
            return;
        };

        let Some(first_component) = relative_path.components().next() else {
            return;
        };

        let intermediate_path = self.path().join(first_component);

        if let Some(existing_package) = self.packages.get_mut(&intermediate_path) {
            existing_package.add_package(package);
        } else {
            let mut new_package = Self::new(intermediate_path);
            new_package.add_package(package);
            self.packages
                .insert(new_package.path().clone(), new_package);
        }
    }

    fn update(&mut self, package: Self) {
        for (_, module) in package.modules {
            self.add_module(module);
        }
        for (_, package) in package.packages {
            self.add_package(package);
        }

        if let Some(module) = package.configuration_module {
            self.update_configuration_module(module);
        }
    }

    fn update_configuration_module(&mut self, module: CollectedModule) {
        if let Some(current_config_module) = self.configuration_module.as_mut() {
            current_config_module.update(module);
        } else {
            self.configuration_module = Some(module);
        }
    }

    /// Returns the total number of tests in this package and all subpackages.
    pub fn test_count(&self) -> usize {
        let module_tests: usize = self
            .modules
            .values()
            .map(|m| m.test_function_defs.len() + m.doctests.len())
            .sum();
        let package_tests: usize = self.packages.values().map(Self::test_count).sum();
        module_tests + package_tests
    }

    fn is_empty(&self) -> bool {
        self.modules.is_empty() && self.packages.is_empty()
    }

    /// Remove empty modules and packages recursively.
    pub fn shrink(&mut self) {
        for package in self.packages.values_mut() {
            package.shrink();
        }

        self.modules.retain(|_, module| !module.is_empty());
        self.packages.retain(|_, package| !package.is_empty());
    }
}

impl CollectedModule {
    /// Update this module with another module.
    /// Merges function definitions from the other module into this one.
    fn update(&mut self, module: Self) {
        if self.path == module.path {
            self.parameters.tags |= module.parameters.tags;
            self.parameters.hook |= module.parameters.hook;
            self.has_unittest |= module.has_unittest;
            self.uses_benchmark |= module.uses_benchmark;
            self.static_results = self.static_results.take().zip(module.static_results).map(
                |(mut results, other)| {
                    results.merge(*other);
                    results
                },
            );
            let mut selectors = module.test_function_selectors;
            if let Some(incoming) = selectors.as_mut() {
                self.test_function_selectors
                    .get_or_insert_with(Box::default)
                    .factory_bases
                    .append(&mut incoming.factory_bases);
            }
            for (source_index, function) in module.test_function_defs.into_iter().enumerate() {
                let selector = selectors.as_ref().and_then(|names| names.get(source_index));
                let present = self.test_function_defs.iter().enumerate().position(
                    |(existing_index, existing)| {
                        existing.range == function.range
                            && self
                                .test_function_selectors
                                .as_ref()
                                .and_then(|names| names.get(existing_index))
                                == selector
                    },
                );
                let incoming = selectors.as_ref().and_then(|s| s.cases.get(&source_index));
                if let Some(index) = present {
                    if let Some(source) = selectors
                        .as_ref()
                        .and_then(|s| s.source(source_index))
                        .cloned()
                    {
                        self.set_test_function_source(index, source);
                    }
                    if let Some(selectors) = self.test_function_selectors.as_mut() {
                        let cases = &mut selectors.cases;
                        if let Some(incoming) = incoming {
                            if let Some(selected) = cases.get_mut(&index) {
                                selected.extend(incoming);
                                selected.sort_unstable();
                                selected.dedup();
                            }
                        } else {
                            cases.remove(&index);
                        }
                    }
                } else {
                    if let Some(indices) = incoming {
                        self.test_function_selectors
                            .get_or_insert_with(Default::default)
                            .cases
                            .insert(self.test_function_defs.len(), indices.clone());
                    }
                    let count = module
                        .parametrize_case_counts
                        .get(&function.range.start())
                        .copied();
                    self.add_test_function_def(function, count);
                    if let Some(source) = selectors
                        .as_ref()
                        .and_then(|s| s.source(source_index))
                        .cloned()
                    {
                        self.set_test_function_source(self.test_function_defs.len() - 1, source);
                    }
                    if let Some(selector) = selector {
                        let index = self.test_function_defs.len() - 1;
                        self.set_test_function_selector(index, selector.clone());
                    }
                }
            }
            for doctest in module.doctests {
                if !self
                    .doctests
                    .iter()
                    .any(|existing| existing.target == doctest.target)
                {
                    self.doctests.push(doctest);
                }
            }
            add_new_definitions(
                &mut self.fixture_function_defs,
                module.fixture_function_defs,
            );
        }
    }
}

fn add_new_definitions(existing: &mut Vec<StmtFunctionDef>, new_defs: Vec<StmtFunctionDef>) {
    for def in new_defs {
        if !existing.iter().any(|existing| existing.range == def.range) {
            existing.push(def);
        }
    }
}

/// The type of module.
/// Differentiates between test modules and configuration modules (e.g., `conftest.py`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModuleType {
    /// A test module containing test function definitions.
    Test,

    /// A configuration module (e.g., `conftest.py`) containing fixtures and hooks.
    Configuration,
}

impl From<&Utf8PathBuf> for ModuleType {
    fn from(path: &Utf8PathBuf) -> Self {
        if path
            .file_name()
            .is_some_and(|file_name| file_name == "conftest.py")
        {
            Self::Configuration
        } else {
            Self::Test
        }
    }
}

#[cfg(test)]
mod tests {
    use camino::Utf8PathBuf;

    use super::CollectedPackage;

    #[test]
    fn shrink_removes_packages_that_become_empty_after_child_shrink() {
        let mut root = CollectedPackage::new(Utf8PathBuf::from("/project"));
        let mut child = CollectedPackage::new(Utf8PathBuf::from("/project/pkg"));
        let empty_path = Utf8PathBuf::from("/project/pkg/empty");
        child
            .packages
            .insert(empty_path.clone(), CollectedPackage::new(empty_path));
        root.packages
            .insert(Utf8PathBuf::from("/project/pkg"), child);

        root.shrink();

        assert!(root.packages.is_empty());
    }
}
