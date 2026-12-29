use std::collections::HashMap;

use camino::Utf8PathBuf;
use karva_python_semantic::ModulePath;
use pyo3::prelude::*;
use ruff_python_ast::{Expr, Stmt};
use ruff_source_file::{SourceFile, SourceFileBuilder};

use crate::discovery::DiscoveredTestFunction;
use crate::extensions::fixtures::{DiscoveredFixture, RejectedFixture};

/// Represents a single Python file containing tests and/or fixtures.
///
/// Holds the discovered test functions and fixtures along with the
/// source text needed for diagnostic reporting.
#[derive(Debug)]
pub struct DiscoveredModule {
    /// The module's path information including file path and module name.
    path: ModulePath,

    /// Imported only for modules with selected unittest cases.
    pub(crate) unittest_module: Option<Py<PyModule>>,

    /// Test functions discovered in this module.
    test_functions: Vec<DiscoveredTestFunction>,

    /// Fixture definitions discovered in this module.
    fixtures: Vec<DiscoveredFixture>,

    /// Fixture definitions rejected during discovery.
    rejected_fixtures: Vec<RejectedFixture>,

    /// Direct pytest option declarations from this conftest.
    pub(crate) options: Vec<karva_collector::OptionDeclaration>,

    /// Plugin module names explicitly declared by this conftest module.
    pytest_plugins: Vec<String>,

    /// Original source code for diagnostic reporting.
    source_file: SourceFile,
}

impl DiscoveredModule {
    pub(crate) fn new_with_source(path: ModulePath, source_text: String) -> Self {
        let source_file = SourceFileBuilder::new(path.path().as_str(), source_text).finish();
        Self {
            path,
            unittest_module: None,
            test_functions: Vec::new(),
            fixtures: Vec::new(),
            rejected_fixtures: Vec::new(),
            pytest_plugins: Vec::new(),
            options: Vec::new(),
            source_file,
        }
    }

    pub(crate) fn module_path(&self) -> &ModulePath {
        &self.path
    }

    pub(crate) fn path(&self) -> &Utf8PathBuf {
        self.path.path()
    }

    pub(crate) fn name(&self) -> &str {
        self.path.module_name()
    }

    pub(crate) fn test_functions(&self) -> &Vec<DiscoveredTestFunction> {
        &self.test_functions
    }

    pub(crate) fn add_test_function(&mut self, test_function: DiscoveredTestFunction) {
        self.test_functions.push(test_function);
    }

    pub(crate) fn fixtures(&self) -> &Vec<DiscoveredFixture> {
        &self.fixtures
    }

    pub(crate) fn add_fixture(&mut self, fixture: DiscoveredFixture) {
        self.fixtures.push(fixture);
    }

    pub(crate) fn rejected_fixture(&self, name: &str) -> Option<&RejectedFixture> {
        self.rejected_fixtures
            .iter()
            .find(|fixture| fixture.exposure_name() == name)
    }

    /// Finds a rejected fixture by its defining Python symbol rather than its public name.
    pub(crate) fn rejected_fixture_symbol(&self, name: &str) -> Option<&RejectedFixture> {
        self.rejected_fixtures
            .iter()
            .find(|fixture| fixture.statement().name.as_str() == name)
    }

    pub(crate) fn add_rejected_fixture(&mut self, fixture: RejectedFixture) {
        self.rejected_fixtures.push(fixture);
    }

    pub(crate) fn set_pytest_plugins(&mut self, plugins: Vec<String>) {
        self.pytest_plugins = plugins;
    }

    pub(crate) fn pytest_plugins(&self) -> &[String] {
        &self.pytest_plugins
    }

    pub(crate) fn source_file(&self) -> SourceFile {
        self.source_file.clone()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.test_functions.is_empty()
            && self.fixtures.is_empty()
            && self.rejected_fixtures.is_empty()
    }

    /// The collector already emits each class as a block. Only doctests are
    /// appended separately. Merge them using the collecting class's position,
    /// since inherited methods can point into another class or file.
    pub(in crate::discovery) fn merge_doctests(&mut self, body: &[Stmt]) {
        let positions = body
            .iter()
            .filter_map(|statement| match statement {
                Stmt::ClassDef(class) => Some((class.name.as_str(), class.range.start())),
                Stmt::Assign(assign) => match assign.targets.as_slice() {
                    [Expr::Name(name)] => Some((name.id.as_str(), assign.range.start())),
                    _ => None,
                },
                _ => None,
            })
            .collect::<HashMap<_, _>>();
        self.test_functions.sort_by_key(|function| {
            if let Some((class, _)) = function.name().function_name().split_once("::") {
                // Imported classes precede local definitions in collection order.
                positions.get(class).copied().unwrap_or_default()
            } else {
                function.source_range().start()
            }
        });
    }
}
