use std::collections::{HashMap, HashSet};
use std::io;
use std::path::Path;
use std::rc::Rc;

use camino::{Utf8Path, Utf8PathBuf};
use fs_err as fs;
use karva_collector::{CollectedDoctest, DoctestTarget};
use karva_python_semantic::ModulePath;
use pyo3::exceptions::PyAttributeError;
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyFunction, PyModule, PyType};
use ruff_python_ast::visitor::source_order::{self, SourceOrderVisitor};
use ruff_python_ast::visitor::{Visitor, walk_stmt};
use ruff_python_ast::{Expr, PythonVersion, Stmt, StmtFunctionDef};
use ruff_python_parser::{Mode, ParseOptions, parse_unchecked};
use ruff_source_file::{SourceFile, SourceFileBuilder};
use ruff_text_size::TextRange;

use crate::Context;
use crate::discovery::models::function::{Binding, Method, SelectedCases};
use crate::discovery::{DiscoveredModule, DiscoveredTestFunction, DiscoveryError, DiscoveryIssue};
use crate::extensions::fixtures::python::FixtureFunctionDefinition;
use crate::extensions::fixtures::{DiscoveredFixture, RejectedFixture};
use crate::extensions::tags::Tags;
use crate::extensions::tags::skip::{extract_skip_reason, is_skip_exception};
use crate::extensions::tags::validation::unknown_runtime_tags;

/// Source definitions collected from one module before its Python module is imported.
pub struct ModuleDefinitions {
    /// Complete module statements used to locate runtime-discovered module marks.
    pub body: Box<[Stmt]>,

    /// Test functions with their selected parametrize cases and qualified names.
    pub tests: Vec<(StmtFunctionDef, SelectedCases, String)>,

    /// Sparse method metadata, including the source of inherited tests.
    pub selectors: Option<Box<karva_collector::Selectors>>,

    pub doctests: Vec<CollectedDoctest>,

    pub fixtures: Vec<StmtFunctionDef>,
}

/// Parsed modules that provide imported fixtures, shared across one discovery pass.
///
/// The file is still read for every fixture, so a provider rewritten during the pass is
/// parsed again and diagnostics always point into the current source.
#[derive(Default)]
pub struct FixtureProviders(HashMap<Utf8PathBuf, FixtureProvider>);

struct FixtureProvider {
    /// Shared by every fixture from this provider instead of one source copy per fixture.
    source_file: SourceFile,

    body: Box<[Stmt]>,
}

impl FixtureProviders {
    /// Returns `None` when the source is not a Python module.
    fn load(
        &mut self,
        path: &Utf8Path,
        python_version: PythonVersion,
    ) -> io::Result<Option<&FixtureProvider>> {
        let source_text = fs::read_to_string(path)?;

        let is_current = self
            .0
            .get(path)
            .is_some_and(|provider| provider.source_file.source_text() == source_text);
        if !is_current {
            let options = ParseOptions::from(Mode::Module).with_target_version(python_version);
            let Some(parsed) = parse_unchecked(&source_text, options).try_into_module() else {
                return Ok(None);
            };
            let provider = FixtureProvider {
                body: parsed.into_syntax().body.into(),
                source_file: SourceFileBuilder::new(path.as_str(), source_text).finish(),
            };
            self.0.insert(path.to_path_buf(), provider);
        }

        Ok(self.0.get(path))
    }
}

/// Visitor for discovering executable tests and fixture definitions in a given module.
///
/// Resolves collected source definitions and doctest metadata against the imported Python module.
struct FunctionDefinitionVisitor<'ctx, 'py, 'a, 'b> {
    /// Reference to the test execution context.
    context: &'ctx Context<'a>,

    /// The module being populated with discovered test functions and fixtures.
    module: &'b mut DiscoveredModule,

    /// Parsed provider modules reused across the discovery pass.
    fixture_providers: &'b mut FixtureProviders,

    /// Complete module statements used to locate runtime-discovered module marks.
    module_body: Box<[Stmt]>,

    /// Lazily-loaded Python module, imported only when needed to avoid side effects.
    py_module: Option<Bound<'py, PyModule>>,

    /// Python interpreter handle for this visitor.
    py: Python<'py>,

    /// Flag to prevent multiple import attempts for the same module.
    tried_to_import_module: bool,

    /// Module-level native tags parsed once and shared by every test.
    module_tags: Tags,

    /// Cache class validation so inherited setup is inspected and reported once.
    valid_classes: HashMap<String, Option<bool>>,

    /// Cache class fixture discovery so each class MRO is inspected once.
    class_fixtures: HashMap<String, Rc<[DiscoveredFixture]>>,

    /// Issues produced while discovering this module, in source order.
    issues: Vec<DiscoveryIssue>,
}

impl<'ctx, 'py, 'a, 'b> FunctionDefinitionVisitor<'ctx, 'py, 'a, 'b> {
    fn new(
        py: Python<'py>,
        context: &'ctx Context<'a>,
        module: &'b mut DiscoveredModule,
        fixture_providers: &'b mut FixtureProviders,
        module_body: Box<[Stmt]>,
    ) -> Self {
        Self {
            context,
            module,
            fixture_providers,
            module_body,
            py_module: None,
            py,
            tried_to_import_module: false,
            module_tags: Tags::default(),
            valid_classes: HashMap::new(),
            class_fixtures: HashMap::new(),
            issues: Vec::new(),
        }
    }

    /// Try to import the current python module.
    ///
    /// If we have already tried to import the module, we don't try again.
    /// This ensures that we only first import the module when we need to.
    fn try_import_module(&mut self) {
        if self.tried_to_import_module {
            return;
        }

        self.tried_to_import_module = true;

        let package_import = package_relative_import(self.module.path());
        if let Some((import_name, import_root)) = package_import.as_ref()
            && import_name != self.module.name()
        {
            match import_package_relative(
                self.py,
                self.module.name(),
                self.module.path(),
                import_name,
                import_root,
            ) {
                Ok(py_module) => self.process_imported_module(py_module),
                Err(error) => self.process_import_error(&error),
            }
            return;
        }

        // Pytest's default import mode exposes a test file below a directory
        // without `__init__.py` under its basename. Import that name from the
        // file's directory while retaining Karva's project-relative selector.
        if package_import.is_none()
            && self.module.path().file_stem() != Some("conftest")
            && !has_explicit_relative_imports(&self.module_body)
            && let Some((import_name, import_root)) = standalone_import(self.module.path())
        {
            match import_standalone(
                self.py,
                self.module.name(),
                self.module.path(),
                &import_name,
                &import_root,
            ) {
                Ok(py_module) => self.process_imported_module(py_module),
                Err(error) => self.process_import_error(&error),
            }
            return;
        }

        match self.py.import(self.module.name()) {
            Ok(py_module) => self.process_imported_module(py_module),
            Err(error) => self.process_import_error(&error),
        }
    }

    fn process_import_error(&mut self, error: &PyErr) {
        if is_skip_exception(self.py, error) {
            self.issues.push(DiscoveryIssue::SkippedModule {
                module_path: self.module.module_path().clone(),
                reason: extract_skip_reason(self.py, error),
            });
        } else {
            self.issues
                .push(DiscoveryIssue::Error(DiscoveryError::Import {
                    module_name: self.module.name().to_string(),
                    reason: error.value(self.py).to_string(),
                }));
        }
    }

    fn process_imported_module(&mut self, py_module: Bound<'py, PyModule>) {
        // An explicit selector can omit every case in a mixed module.
        if ["setUpModule", "tearDownModule"]
            .iter()
            .any(|name| py_module.dict().contains(*name).unwrap_or(false))
        {
            self.module.unittest_module = Some(py_module.clone().unbind());
        }
        match py_module.dict().get_item("karva_tag") {
            Ok(Some(module_tags)) => match Tags::from_karva_module_value(self.py, &module_tags) {
                Ok(module_tags) => {
                    self.module_tags = module_tags;
                    self.py_module = Some(py_module);
                }
                Err(error) => self
                    .issues
                    .push(DiscoveryIssue::Error(DiscoveryError::Import {
                        module_name: self.module.name().to_string(),
                        reason: error.value(self.py).to_string(),
                    })),
            },
            Ok(None) => self.py_module = Some(py_module),
            Err(error) => self
                .issues
                .push(DiscoveryIssue::Error(DiscoveryError::Import {
                    module_name: self.module.name().to_string(),
                    reason: error.value(self.py).to_string(),
                })),
        }
    }

    /// Returns plugin modules explicitly declared by an imported conftest.
    fn explicit_plugin_names(&self) -> Vec<String> {
        let Some(module) = self.py_module.as_ref() else {
            return Vec::new();
        };
        let Ok(value) = module.getattr("pytest_plugins") else {
            return Vec::new();
        };
        if let Ok(name) = value.extract::<String>() {
            return vec![name];
        }
        value.extract::<Vec<String>>().unwrap_or_default()
    }
}

/// Reports whether a module contains a relative import at any syntax depth.
/// Relative imports require the project-relative module name to provide the
/// package context that Python uses to resolve the import.
fn has_explicit_relative_imports(body: &[Stmt]) -> bool {
    struct RelativeImportVisitor(bool);

    impl<'a> Visitor<'a> for RelativeImportVisitor {
        // Import statements cannot occur inside expressions.
        fn visit_expr(&mut self, _expression: &'a Expr) {}

        fn visit_stmt(&mut self, statement: &'a Stmt) {
            if matches!(statement, Stmt::ImportFrom(import) if import.level > 0) {
                self.0 = true;
            } else if !self.0 {
                walk_stmt(self, statement);
            }
        }
    }

    let mut visitor = RelativeImportVisitor(false);
    visitor.visit_body(body);
    visitor.0
}

/// Returns the normal import name and its temporary `sys.path` parent for a
/// module below the nearest directory chain containing `__init__.py` files.
fn package_relative_import(module_path: &Utf8Path) -> Option<(String, Utf8PathBuf)> {
    let mut package_dirs = Vec::new();
    let mut current = module_path.parent();
    while let Some(directory) = current
        && directory.join("__init__.py").is_file()
    {
        package_dirs.push(directory.to_path_buf());
        current = directory.parent();
    }
    package_dirs.reverse();

    let package_names = package_dirs
        .iter()
        .map(|directory| directory.file_name())
        .collect::<Option<Vec<_>>>()?;
    let package_root = package_dirs.first()?;
    let import_root = package_root.parent()?.to_path_buf();
    let leaf_name = module_path.file_stem()?;
    let import_name = if leaf_name == "__init__" {
        package_names.join(".")
    } else {
        format!("{}.{}", package_names.join("."), leaf_name)
    };
    Some((import_name, import_root))
}

/// Returns the basename import used by pytest for a module outside a package.
fn standalone_import(module_path: &Utf8Path) -> Option<(String, Utf8PathBuf)> {
    Some((
        module_path.file_stem()?.to_owned(),
        module_path.parent()?.to_path_buf(),
    ))
}

/// Imports a standalone module while rejecting a basename already bound to a
/// different file. Keep the selector separate from Python’s module registry.
/// Warning capture scans each entry twice per test, including aliases.
fn import_standalone<'py>(
    py: Python<'py>,
    original_name: &str,
    module_path: &Utf8Path,
    import_name: &str,
    import_root: &Utf8Path,
) -> PyResult<Bound<'py, PyModule>> {
    let sys = py.import("sys")?;
    let modules = sys.getattr("modules")?.cast_into::<PyDict>()?;
    if original_name != import_name
        && let Some(existing) =
            existing_module_at_path(&modules, original_name, module_path, "Module")?
    {
        return Ok(existing);
    }
    if let Some(existing) = existing_module_at_path(&modules, import_name, module_path, "Module")? {
        return Ok(existing);
    }

    let sys_path = sys.getattr("path")?;
    let path_already_present = sys_path
        .call_method1("__contains__", (import_root.as_str(),))?
        .extract::<bool>()?;
    if !path_already_present {
        sys_path.call_method1("insert", (0, import_root.as_str()))?;
    }
    let imported = match py.import(import_name) {
        Ok(imported) => imported,
        Err(error) => {
            if !path_already_present {
                sys_path.call_method1("remove", (import_root.as_str(),))?;
            }
            return Err(error);
        }
    };
    let imported_file = imported.getattr("__file__")?.extract::<String>()?;
    if Path::new(&imported_file) != module_path.as_std_path() {
        if !path_already_present {
            sys_path.call_method1("remove", (import_root.as_str(),))?;
        }
        return Err(pyo3::exceptions::PyImportError::new_err(format!(
            "Module `{import_name}` resolved to another path"
        )));
    }
    Ok(imported)
}

/// Imports a package module with its real package name while retaining the
/// project-relative name used by selectors and result identities.
fn import_package_relative<'py>(
    py: Python<'py>,
    original_name: &str,
    module_path: &Utf8Path,
    import_name: &str,
    import_root: &Utf8Path,
) -> PyResult<Bound<'py, PyModule>> {
    let sys = py.import("sys")?;
    let modules = sys.getattr("modules")?.cast_into::<PyDict>()?;
    if original_name != import_name
        && let Some(existing) =
            existing_module_at_path(&modules, original_name, module_path, "Module")?
    {
        return Ok(existing);
    }
    if let Some(existing) = existing_module_at_path(&modules, import_name, module_path, "Module")? {
        if original_name != import_name {
            modules.set_item(original_name, &existing)?;
        }
        return Ok(existing);
    }

    let package_name = import_name.split('.').next().ok_or_else(|| {
        pyo3::exceptions::PyImportError::new_err(format!(
            "Invalid package module name `{original_name}`"
        ))
    })?;
    let expected_file = import_root.join(package_name).join("__init__.py");
    existing_module_at_path(&modules, package_name, &expected_file, "Package")?;

    let sys_path = sys.getattr("path")?;
    sys_path.call_method1("insert", (0, import_root.as_str()))?;
    let imported = py.import(import_name);
    let removed = sys_path.call_method1("remove", (import_root.as_str(),));
    removed?;
    let imported = imported?;
    let imported_file = imported.getattr("__file__")?.extract::<String>()?;
    if Path::new(&imported_file) != module_path.as_std_path() {
        return Err(pyo3::exceptions::PyImportError::new_err(format!(
            "Module `{import_name}` resolved to another path"
        )));
    }
    if original_name != import_name
        && existing_module_at_path(&modules, original_name, module_path, "Module")?.is_none()
    {
        modules.set_item(original_name, &imported)?;
    }
    Ok(imported)
}

fn existing_module_at_path<'py>(
    modules: &Bound<'py, PyDict>,
    name: &str,
    expected_path: &Utf8Path,
    kind: &str,
) -> PyResult<Option<Bound<'py, PyModule>>> {
    let Some(existing) = modules.get_item(name)? else {
        return Ok(None);
    };
    let existing_file = existing
        .getattr("__file__")
        .ok()
        .and_then(|file| file.extract::<String>().ok());
    if existing_file
        .as_deref()
        .is_some_and(|file| Path::new(file) == expected_path.as_std_path())
    {
        return Ok(Some(existing.cast_into::<PyModule>()?));
    }
    Err(pyo3::exceptions::PyImportError::new_err(format!(
        "{kind} `{name}` is already imported from another path"
    )))
}

impl FunctionDefinitionVisitor<'_, '_, '_, '_> {
    fn process_fixture_function(
        &mut self,
        stmt_function_def: StmtFunctionDef,
        is_conftest: bool,
    ) -> Option<(DiscoveredFixture, Rc<StmtFunctionDef>)> {
        self.try_import_module();

        let py_module = self.py_module.as_ref()?;

        let name = stmt_function_def.name.as_str();
        if let Ok(Some(value)) = py_module.dict().get_item(name)
            && let Ok(function) = DiscoveredFixture::source_function(&value)
            && let Ok(function) = function.cast::<PyFunction>()
            && self.is_other_fixture_definition(function, &stmt_function_def)
        {
            // Execute the replacement, but retain its declaration for duplicate diagnostics.
            let fixture = self.resolve_runtime_fixture(name, &value, is_conftest, false)?;
            return Some((fixture, Rc::new(stmt_function_def)));
        }

        let is_generator_function = is_generator(&stmt_function_def);

        let stmt_function_def = Rc::new(stmt_function_def);

        match DiscoveredFixture::try_from_function(
            self.py,
            stmt_function_def.clone(),
            py_module,
            self.module.module_path(),
            self.module.source_file(),
            is_generator_function,
        ) {
            Ok(fixture_def) => Some((fixture_def, stmt_function_def)),
            Err(error) => {
                let source_file = self.module.source_file();
                let exposure_name =
                    DiscoveredFixture::exposure_name_from_function(&stmt_function_def, py_module);
                self.module.add_rejected_fixture(RejectedFixture::new(
                    exposure_name,
                    error.value(self.py).to_string(),
                    Rc::clone(&stmt_function_def),
                    source_file,
                    self.module.module_path().clone(),
                ));
                self.issues
                    .push(DiscoveryIssue::Error(DiscoveryError::InvalidFixture {
                        source_file: self.module.source_file(),
                        definition: stmt_function_def,
                        reason: error.value(self.py).to_string(),
                    }));
                None
            }
        }
    }

    /// Python records the actual import name on functions and classes, while
    /// selectors always use the project-relative path. Confusing these names
    /// sends local fixtures through the external provider parser a second time.
    fn is_local_module(&self, name: &str) -> bool {
        self.py_module
            .as_ref()
            .is_some_and(|module| module.name().is_ok_and(|actual| actual == name))
    }

    /// Detects a replacement callable while leaving duplicate fixture declarations to validation.
    fn is_other_fixture_definition(
        &self,
        function: &Bound<'_, PyFunction>,
        definition: &StmtFunctionDef,
    ) -> bool {
        let Ok(qualified_name) = function
            .getattr("__qualname__")
            .and_then(|value| value.extract::<String>())
        else {
            return false;
        };
        if qualified_name.contains('.') {
            return false;
        }
        if qualified_name != definition.name.as_str()
            || function
                .getattr("__module__")
                .and_then(|value| value.extract::<String>())
                .is_ok_and(|module| !self.is_local_module(&module))
        {
            return true;
        }

        let Some(line) = function_first_line(function.as_any()) else {
            return false;
        };
        let source_file = self.module.source_file();
        let source = source_file.to_source_code();
        if source.line_index(definition.range.start()).get() == line {
            return false;
        }

        matching_module_functions(&self.module_body, &qualified_name)
            .into_iter()
            .any(|candidate| source.line_index(candidate.range.start()).get() == line)
    }

    fn process_test_function(
        &mut self,
        stmt_function_def: StmtFunctionDef,
        cases: SelectedCases,
        selector: String,
        factory_base: Option<&str>,
        source_file: Option<SourceFile>,
        generation_hooks: &[Py<PyAny>],
    ) {
        self.try_import_module();

        let Some(py_module) = self.py_module.clone() else {
            return;
        };

        let (py_function, method, class_fixtures) =
            if let Some((class_name, method_name)) = selector.split_once("::") {
                let Ok(class) = py_module.getattr(class_name) else {
                    self.issues
                    .push(DiscoveryIssue::Error(DiscoveryError::Import {
                        module_name: self.module.name().to_string(),
                        reason: format!(
                            "test class `{class_name}` was not found while discovering `{selector}`"
                        ),
                    }));
                    return;
                };
                let Some(unittest) = *self
                    .valid_classes
                    .entry(class_name.to_owned())
                    .or_insert_with(|| {
                        match validate_test_class(&class, class_name, &py_module, factory_base) {
                            Ok(unittest) => unittest,
                            Err(error) => {
                                self.issues
                                    .push(DiscoveryIssue::Error(DiscoveryError::Import {
                                        module_name: self.module.name().to_string(),
                                        reason: error,
                                    }));
                                None
                            }
                        }
                    })
                else {
                    return;
                };
                if unittest {
                    if let Err(error) = self
                        .py
                        .import("karva._unittest")
                        .and_then(|adapter| adapter.call_method1("validate", (&class, method_name)))
                    {
                        self.process_import_error(&error);
                        return;
                    }
                    self.module
                        .unittest_module
                        .get_or_insert_with(|| py_module.clone().unbind());
                } else if !self.context.collection_settings().matches_class(class_name) {
                    return;
                }
                let class_fixtures = if let Some(fixtures) = self.class_fixtures.get(class_name) {
                    Rc::clone(fixtures)
                } else {
                    let fixtures = Rc::from(self.discover_class_fixtures(&class));
                    self.class_fixtures
                        .insert(class_name.to_owned(), Rc::clone(&fixtures));
                    fixtures
                };
                let py_function = match class.getattr(method_name) {
                    Ok(function) => function,
                    Err(error) => {
                        self.issues
                            .push(DiscoveryIssue::Error(DiscoveryError::Import {
                                module_name: self.module.name().to_string(),
                                reason: format!(
                                    "test method `{selector}` could not be resolved: {error}"
                                ),
                            }));
                        return;
                    }
                };
                let has_receiver = !stmt_function_def.decorator_list.iter().any(|decorator| {
                matches!(&decorator.expression, Expr::Name(name) if name.id == "staticmethod")
            });
                (
                    py_function,
                    Some(Method {
                        class: class.unbind(),
                        name: method_name.to_owned(),
                        has_receiver,
                        unittest,
                    }),
                    class_fixtures,
                )
            } else {
                let function = match py_module.getattr(selector.as_str()) {
                    Ok(function) => function,
                    Err(error)
                        if source_file.is_some()
                            && error.is_instance_of::<PyAttributeError>(self.py) =>
                    {
                        return;
                    }
                    Err(error) => {
                        self.issues
                            .push(DiscoveryIssue::Error(DiscoveryError::Import {
                                module_name: self.module.name().to_string(),
                                reason: format!(
                                    "test function `{selector}` could not be resolved: {error}"
                                ),
                            }));
                        return;
                    }
                };
                if source_file.is_some() {
                    if !function.is_callable() {
                        return;
                    }
                    match test_enabled(&function, &selector) {
                        Ok(true) => {}
                        Ok(false) => return,
                        Err(reason) => {
                            self.issues
                                .push(DiscoveryIssue::Error(DiscoveryError::Import {
                                    module_name: self.module.name().to_string(),
                                    reason,
                                }));
                            return;
                        }
                    }
                }
                (function, None, Rc::from([]))
            };
        match DiscoveredTestFunction::new_function(
            self.py,
            self.module,
            &py_module,
            &self.module_tags,
            Rc::new(stmt_function_def),
            Binding {
                selector,
                function: py_function.unbind(),
                method,
                source_file,
            },
            cases,
            class_fixtures,
        ) {
            Ok(mut test_function) => {
                if let Err(error) = test_function.generate_cases(&py_module, generation_hooks) {
                    self.issues
                        .push(DiscoveryIssue::Error(DiscoveryError::Generation {
                            source_file: test_function.source_file().clone(),
                            range: test_function.diagnostic_range(),
                            reason: error.to_string(),
                        }));
                    return;
                }
                if self.context.settings().test().strict_tags {
                    let unknown = unknown_runtime_tags(
                        test_function.function_statement(),
                        test_function.diagnostic_range(),
                        &self.module_body,
                        &test_function.tags,
                        self.context.settings().tags(),
                    );
                    if !unknown.is_empty() {
                        for unknown in unknown {
                            self.issues
                                .push(DiscoveryIssue::Error(DiscoveryError::UnknownTag {
                                    source_file: test_function.source_file().clone(),
                                    name: unknown.name,
                                    range: unknown.range,
                                    suggestion: unknown.suggestion,
                                }));
                        }
                        return;
                    }
                }
                self.module.add_test_function(test_function);
            }
            Err(error) => {
                self.issues
                    .push(DiscoveryIssue::Error(DiscoveryError::Import {
                        module_name: self.module.name().to_string(),
                        reason: error.value(self.py).to_string(),
                    }));
            }
        }
    }

    fn discover_class_fixtures(&mut self, class: &Bound<'_, PyAny>) -> Vec<DiscoveredFixture> {
        let mut fixtures = Vec::new();
        let mut seen = HashSet::new();
        let class_instance = Rc::new(std::cell::RefCell::new(None));
        let Ok(mro) = class.getattr("__mro__").and_then(|value| value.try_iter()) else {
            return fixtures;
        };
        for base in mro.flatten() {
            if base.is(self.py.get_type::<PyAny>()) {
                break;
            }
            let Ok(items) = base
                .getattr("__dict__")
                .and_then(|dict| dict.call_method0("items"))
                .and_then(|items| items.try_iter())
            else {
                continue;
            };
            for item in items.flatten() {
                let Ok((name, value)) = item.extract::<(String, Bound<'_, PyAny>)>() else {
                    continue;
                };
                let static_value = value.getattr("__func__").ok();
                let fixture_value = static_value.as_ref().unwrap_or(&value);
                if !seen.insert(name.clone()) || !is_fixture_value(fixture_value) {
                    continue;
                }
                let Ok(source) = DiscoveredFixture::source_function(fixture_value) else {
                    continue;
                };
                let Some(class_name) = base
                    .getattr("__name__")
                    .ok()
                    .and_then(|value| value.extract::<String>().ok())
                else {
                    continue;
                };
                let module_name = base
                    .getattr("__module__")
                    .ok()
                    .and_then(|value| value.extract::<String>().ok())
                    .unwrap_or_default();
                let (provider_path, source_file, statement) = if self.is_local_module(&module_name)
                {
                    let Some(statement) =
                        find_class_method_statement(&self.module_body, &class_name, &name)
                    else {
                        continue;
                    };
                    (
                        self.module.module_path().clone(),
                        self.module.source_file(),
                        statement,
                    )
                } else {
                    let Ok(imported_module) = self.py.import(&module_name) else {
                        continue;
                    };
                    let Ok(file_name) = imported_module
                        .getattr("__file__")
                        .and_then(|value| value.extract::<String>())
                    else {
                        continue;
                    };
                    let Some(file_name) = Utf8Path::from_path(Path::new(&file_name)) else {
                        continue;
                    };
                    let Ok(Some(provider)) = self
                        .fixture_providers
                        .load(file_name, self.context.python_version())
                    else {
                        continue;
                    };
                    let Some(statement) =
                        find_class_method_statement(&provider.body, &class_name, &name)
                    else {
                        continue;
                    };
                    let Some(provider_path) = ModulePath::new(file_name, self.context.cwd()) else {
                        continue;
                    };
                    (provider_path, provider.source_file.clone(), statement)
                };
                let Ok(public_name) =
                    DiscoveredFixture::exposure_name_from_value(fixture_value, &name, None)
                else {
                    continue;
                };
                let is_generator_function = is_generator(statement.as_ref());
                let Ok(mut fixture) = DiscoveredFixture::try_from_value(
                    self.py,
                    statement,
                    fixture_value,
                    &provider_path,
                    source_file,
                    is_generator_function,
                    public_name,
                ) else {
                    continue;
                };
                // Either decorator can be outermost. Inspect the raw class
                // dictionary and the fixture source without invoking __get__.
                let Ok(classmethod) = self
                    .py
                    .import("builtins")
                    .and_then(|m| m.getattr("classmethod"))
                else {
                    continue;
                };
                let is_static = static_value.is_some()
                    || self
                        .py
                        .import("builtins")
                        .and_then(|m| m.getattr("staticmethod"))
                        .and_then(|descriptor| source.is_instance(&descriptor))
                        .unwrap_or(false);
                let class_function = if source.is_instance(&classmethod).unwrap_or(false) {
                    source.getattr("__func__").ok()
                } else if value.is_instance(&classmethod).unwrap_or(false) {
                    Some(source)
                } else {
                    None
                };
                if !is_static || class_function.is_some() {
                    let Some(owner_name) = class
                        .getattr("__name__")
                        .ok()
                        .and_then(|value| value.extract::<String>().ok())
                    else {
                        continue;
                    };
                    if let Some(function) = class_function {
                        fixture.mark_class_method(
                            class.clone().unbind(),
                            &owner_name,
                            function.unbind(),
                        );
                    } else {
                        fixture.mark_method(
                            class.clone().unbind(),
                            &owner_name,
                            Rc::clone(&class_instance),
                        );
                    }
                }
                fixtures.push(fixture);
            }
        }
        fixtures
    }

    fn process_doctests(&mut self, doctests: Vec<CollectedDoctest>) {
        if doctests.is_empty() {
            return;
        }

        self.try_import_module();
        let Some(py_module) = self.py_module.clone() else {
            return;
        };
        let functions = match crate::doctest::find_doctest_functions(self.py, &py_module) {
            Ok(functions) => functions,
            Err(error) => {
                self.issues
                    .push(DiscoveryIssue::Error(DiscoveryError::Import {
                        module_name: self.module.name().to_string(),
                        reason: error.value(self.py).to_string(),
                    }));
                return;
            }
        };

        for doctest in doctests {
            let object_name = match &doctest.target {
                DoctestTarget::Module => self.module.name().to_string(),
                DoctestTarget::Object(object_name) => {
                    format!("{}.{}", self.module.name(), object_name)
                }
            };
            let (function, missing_reason) = match functions.get_item(&object_name) {
                Ok(Some(function)) => (function, None),
                Ok(None) => {
                    let reason =
                        format!("Doctest `{object_name}` is not available after module import");
                    match crate::doctest::missing_doctest_function(self.py, &reason) {
                        Ok(function) => (function, Some(reason)),
                        Err(error) => {
                            self.issues
                                .push(DiscoveryIssue::Error(DiscoveryError::Import {
                                    module_name: self.module.name().to_string(),
                                    reason: error.value(self.py).to_string(),
                                }));
                            continue;
                        }
                    }
                }
                Err(error) => {
                    self.issues
                        .push(DiscoveryIssue::Error(DiscoveryError::Import {
                            module_name: self.module.name().to_string(),
                            reason: error.value(self.py).to_string(),
                        }));
                    continue;
                }
            };
            match DiscoveredTestFunction::new_doctest(
                self.py,
                self.module,
                &py_module,
                &self.module_tags,
                doctest.name,
                doctest.range,
                function.unbind(),
            ) {
                Ok(mut test_function) => {
                    test_function.tags.remove_parametrize();
                    if let Some(reason) = missing_reason {
                        test_function.tags.add_skip(reason);
                    }
                    if self.context.settings().test().strict_tags {
                        let unknown = unknown_runtime_tags(
                            test_function.function_statement(),
                            test_function.diagnostic_range(),
                            &self.module_body,
                            &test_function.tags,
                            self.context.settings().tags(),
                        );
                        if !unknown.is_empty() {
                            for unknown in unknown {
                                self.issues.push(DiscoveryIssue::Error(
                                    DiscoveryError::UnknownTag {
                                        source_file: self.module.source_file(),
                                        name: unknown.name,
                                        range: unknown.range,
                                        suggestion: unknown.suggestion,
                                    },
                                ));
                            }
                            continue;
                        }
                    }
                    self.module.add_test_function(test_function);
                }
                Err(error) => {
                    self.issues
                        .push(DiscoveryIssue::Error(DiscoveryError::Import {
                            module_name: self.module.name().to_string(),
                            reason: error.value(self.py).to_string(),
                        }));
                }
            }
        }
    }

    fn find_extra_fixtures(&mut self, is_conftest: bool) {
        let Some(py_module) = self.py_module.clone() else {
            return;
        };

        let scan_all_callables = is_conftest || self.context.settings().test().try_import_fixtures;
        let pytest_fixture_type = if scan_all_callables {
            None
        } else {
            loaded_pytest_fixture_type(self.py)
        };

        // Snapshot candidates before inspecting markers or evaluating fixture scopes.
        let bindings: Vec<_> = py_module
            .dict()
            .iter()
            .filter(|(_, value)| {
                if scan_all_callables {
                    value.is_callable()
                } else {
                    value.is_exact_instance_of::<FixtureFunctionDefinition>()
                        || value.is_exact_instance_of::<PyFunction>()
                        || pytest_fixture_type
                            .as_ref()
                            .is_some_and(|fixture_type| value.is_exact_instance(fixture_type))
                }
            })
            .collect();
        for (name_obj, value) in bindings {
            let Ok(name) = name_obj.extract::<String>() else {
                continue;
            };
            if is_fixture_value(&value)
                && let Some(fixture) = self.resolve_extra_fixture(&name, &value, is_conftest)
            {
                self.module.add_fixture(fixture);
            }
        }
    }

    fn resolve_extra_fixture(
        &mut self,
        name: &str,
        value: &Bound<'_, PyAny>,
        is_conftest: bool,
    ) -> Option<DiscoveredFixture> {
        if self
            .module
            .test_functions()
            .iter()
            .any(|f| f.name().function_name() == name)
        {
            return None;
        }

        if self.module.rejected_fixture_symbol(name).is_some() {
            return None;
        }

        self.resolve_runtime_fixture(name, value, is_conftest, true)
    }

    /// Resolves a runtime binding against the callable's source definition.
    /// Additional bindings share the provider's public namespace, while declared fixtures
    /// enter duplicate validation with their original definition sites.
    fn resolve_runtime_fixture(
        &mut self,
        name: &str,
        value: &Bound<'_, PyAny>,
        is_conftest: bool,
        is_extra_binding: bool,
    ) -> Option<DiscoveredFixture> {
        let function = DiscoveredFixture::source_function(value).ok()?;
        let function_name = || function.getattr("__name__").ok()?.extract::<String>().ok();
        let source_name = if is_conftest {
            Some(function_name()?)
        } else {
            None
        };
        let public_name = DiscoveredFixture::exposure_name_from_value(
            value,
            source_name.as_deref().unwrap_or(name),
            (!is_conftest).then_some(name),
        );
        if is_extra_binding
            && let Ok(public_name) = &public_name
            && (self
                .module
                .fixtures()
                .iter()
                .any(|fixture| fixture.name().function_name() == public_name)
                || self.module.rejected_fixture(public_name).is_some())
        {
            return None;
        }

        let func_name = source_name.or_else(function_name)?;
        let module_name = function
            .getattr("__module__")
            .ok()?
            .extract::<String>()
            .ok()?;
        let imported_module = self.py.import(&module_name).ok()?;
        let file_name = imported_module
            .getattr("__file__")
            .ok()?
            .extract::<String>()
            .ok()?;
        let utf8_file_name = Utf8Path::from_path(Path::new(&file_name))?;
        let provider_path = if is_conftest {
            ModulePath::new(utf8_file_name, self.context.cwd())?
        } else {
            // Different test modules can bind the same name to different callables.
            self.module.module_path().clone()
        };

        let provider = match self
            .fixture_providers
            .load(utf8_file_name, self.context.python_version())
        {
            Ok(provider) => provider?,
            Err(err) => {
                self.issues
                    .push(DiscoveryIssue::Error(DiscoveryError::ImportedFixture {
                        fixture_name: name.to_string(),
                        source_path: utf8_file_name.to_path_buf(),
                        error: err,
                    }));
                return None;
            }
        };

        let stmt_function_def =
            find_function_statement(&func_name, function_first_line(&function), provider)?;

        let is_generator_function = is_generator(&stmt_function_def);
        let source_file = provider.source_file.clone();
        let rejected_name = if is_conftest {
            name
        } else {
            public_name.as_deref().unwrap_or(name)
        }
        .to_owned();

        match public_name.and_then(|name| {
            DiscoveredFixture::try_from_value(
                self.py,
                stmt_function_def.clone(),
                value,
                &provider_path,
                source_file.clone(),
                is_generator_function,
                name,
            )
        }) {
            Ok(fixture_def) => Some(fixture_def),
            Err(error) => {
                self.module.add_rejected_fixture(RejectedFixture::new(
                    rejected_name,
                    error.value(self.py).to_string(),
                    Rc::clone(&stmt_function_def),
                    source_file.clone(),
                    provider_path,
                ));
                self.issues
                    .push(DiscoveryIssue::Error(DiscoveryError::InvalidFixture {
                        source_file,
                        definition: stmt_function_def,
                        reason: error.value(self.py).to_string(),
                    }));
                None
            }
        }
    }
}

/// Binds collected AST definitions to imported Python callables.
///
/// Duplicate or invalid definitions emit diagnostics and are excluded. The runtime namespace
/// supplies imported and assigned fixtures once the module has been loaded. The module body
/// provides source ranges for marks inherited by each test at runtime.
pub fn discover(
    context: &Context,
    py: Python,
    module: &mut DiscoveredModule,
    fixture_providers: &mut FixtureProviders,
    generation_hooks: &mut Vec<Py<PyAny>>,
    definitions: ModuleDefinitions,
) -> Vec<DiscoveryIssue> {
    let ModuleDefinitions {
        body,
        tests: test_function_defs,
        selectors,
        doctests,
        fixtures: fixture_function_defs,
    } = definitions;

    let is_conftest = module
        .path()
        .file_name()
        .is_some_and(|name| name == "conftest.py");

    if is_conftest {
        module.options = karva_collector::option_declarations(&body);
    }
    let mut visitor = FunctionDefinitionVisitor::new(py, context, module, fixture_providers, body);

    let duplicate_test_indices = duplicate_definition_indices(
        &test_function_defs,
        |(_, _, selector)| selector.clone(),
        |(test_function_def, _, _)| test_function_def.range,
        |name, first_definition, duplicate_definition| {
            visitor
                .issues
                .push(DiscoveryIssue::Error(DiscoveryError::DuplicateTest {
                    source_file: visitor.module.source_file(),
                    test_name: name.to_string(),
                    first_definition: Rc::new(first_definition.0.clone()),
                    duplicate_definition: Rc::new(duplicate_definition.0.clone()),
                }));
        },
    );

    for (index, (test_function_def, cases, selector)) in test_function_defs.into_iter().enumerate()
    {
        if duplicate_test_indices.contains(&index) {
            continue;
        }

        if is_generator(&test_function_def) {
            visitor
                .issues
                .push(DiscoveryIssue::Error(DiscoveryError::GeneratorTest {
                    source_file: selectors
                        .as_ref()
                        .and_then(|s| s.source(index))
                        .cloned()
                        .unwrap_or_else(|| visitor.module.source_file()),
                    definition: Rc::new(test_function_def),
                }));
            continue;
        }

        let factory_base = selector
            .split_once("::")
            .and_then(|(class, _)| selectors.as_ref()?.factory_base(class));
        visitor.process_test_function(
            test_function_def,
            cases,
            selector,
            factory_base,
            selectors.as_ref().and_then(|s| s.source(index)).cloned(),
            generation_hooks,
        );
    }

    visitor.process_doctests(doctests);

    let mut fixtures = Vec::with_capacity(fixture_function_defs.len());
    for fixture_function_def in fixture_function_defs {
        if let Some(fixture) = visitor.process_fixture_function(fixture_function_def, is_conftest) {
            fixtures.push(fixture);
        }
    }

    let duplicate_fixture_indices = duplicate_definition_indices(
        &fixtures,
        |(fixture, _)| fixture.name().function_name().to_string(),
        |(_, declaration)| declaration.range,
        |name, (_, first_declaration), (_, duplicate_declaration)| {
            visitor
                .issues
                .push(DiscoveryIssue::Error(DiscoveryError::DuplicateFixture {
                    source_file: visitor.module.source_file(),
                    fixture_name: name.to_string(),
                    first_definition: Rc::clone(first_declaration),
                    duplicate_definition: Rc::clone(duplicate_declaration),
                }));
        },
    );

    for (index, (fixture, declaration)) in fixtures.into_iter().enumerate() {
        if duplicate_fixture_indices.contains(&index) {
            let name = fixture.name().function_name().to_owned();
            let source_file = visitor.module.source_file();
            let module_path = visitor.module.module_path().clone();
            visitor.module.add_rejected_fixture(RejectedFixture::new(
                name.clone(),
                format!("Fixture `{name}` is defined more than once"),
                declaration,
                source_file,
                module_path,
            ));
            continue;
        }

        visitor.module.add_fixture(fixture);
    }

    if is_conftest || context.settings().test().try_import_fixtures {
        visitor.try_import_module();
    }
    visitor.find_extra_fixtures(is_conftest);
    if is_conftest {
        if let Some(module) = &visitor.py_module
            && let Ok(Some(hook)) = module.dict().get_item("pytest_generate_tests")
        {
            generation_hooks.push(hook.unbind());
        }
        let plugin_names = visitor.explicit_plugin_names();
        visitor.module.set_pytest_plugins(plugin_names);
    }

    visitor.issues
}

/// Discovers fixtures from a module named by `pytest_plugins` or the test settings.
///
/// The plugin has already been imported by the caller; this function only
/// parses its source and inspects fixture definitions. It does not discover
/// plugins transitively or load entry points.
pub(super) fn discover_explicit_plugin(
    context: &Context,
    py: Python,
    module: &mut DiscoveredModule,
    fixture_providers: &mut FixtureProviders,
    py_module: Bound<'_, PyModule>,
) -> Vec<DiscoveryIssue> {
    let source_text = module.source_file().source_text().to_owned();
    let options = ParseOptions::from(Mode::Module).with_target_version(context.python_version());
    let Some(parsed) = parse_unchecked(&source_text, options).try_into_module() else {
        return Vec::new();
    };
    let mut visitor = FunctionDefinitionVisitor::new(
        py,
        context,
        module,
        fixture_providers,
        parsed.into_syntax().body.into(),
    );
    visitor.process_imported_module(py_module);
    visitor.find_extra_fixtures(false);
    visitor.issues
}

fn duplicate_definition_indices<T>(
    definitions: &[T],
    mut name: impl FnMut(&T) -> String,
    mut range: impl FnMut(&T) -> TextRange,
    mut report: impl FnMut(&str, &T, &T),
) -> HashSet<usize> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut duplicates: HashSet<usize> = HashSet::new();

    for (index, definition) in definitions.iter().enumerate() {
        let definition_name = name(definition);

        if let Some(first_index) = seen.get(&definition_name) {
            let first_definition = &definitions[*first_index];
            if range(first_definition) == range(definition) {
                duplicates.insert(index);
                continue;
            }

            report(&definition_name, first_definition, definition);
            duplicates.insert(*first_index);
            duplicates.insert(index);
        } else {
            seen.insert(definition_name, index);
        }
    }

    duplicates
}

/// Returns `true` if the function body contains a yield or yield-from expression.
pub fn is_generator(stmt_function_def: &StmtFunctionDef) -> bool {
    let mut visitor = GeneratorFunctionVisitor::default();
    source_order::walk_body(&mut visitor, &stmt_function_def.body);
    visitor.is_generator
}

/// Visitor that detects whether a function contains yield expressions.
///
/// Used to identify generator functions, which is important for fixture
/// finalization behavior.
#[derive(Default)]
struct GeneratorFunctionVisitor {
    /// Set to true if a yield or yield-from expression is found.
    is_generator: bool,
}

impl SourceOrderVisitor<'_> for GeneratorFunctionVisitor {
    fn visit_stmt(&mut self, stmt: &'_ Stmt) {
        match stmt {
            Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {}
            _ => source_order::walk_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &'_ Expr) {
        if let Expr::Yield(_) | Expr::YieldFrom(_) = *expr {
            self.is_generator = true;
        } else {
            source_order::walk_expr(self, expr);
        }
    }
}

/// `CPython` uses the first decorator's line, or the function's first line when undecorated.
fn function_first_line(function: &Bound<'_, PyAny>) -> Option<usize> {
    function
        .getattr("__code__")
        .and_then(|code| code.getattr("co_firstlineno"))
        .and_then(|line| line.extract())
        .ok()
}

/// Pytest collects an object unless its runtime `__test__` flag is false.
fn test_enabled(object: &Bound<'_, PyAny>, name: &str) -> Result<bool, String> {
    match object.getattr("__test__").and_then(|flag| flag.is_truthy()) {
        Ok(enabled) => Ok(enabled),
        Err(error) if error.is_instance_of::<PyAttributeError>(object.py()) => Ok(true),
        Err(error) => Err(format!("cannot read `{name}.__test__`: {error}")),
    }
}

/// Return whether the class uses unittest, or exclude it when an inherited
/// or computed pytest collection flag disables it at import time.
fn validate_test_class(
    class: &Bound<'_, PyAny>,
    name: &str,
    module: &Bound<'_, PyModule>,
    factory_base: Option<&str>,
) -> Result<Option<bool>, String> {
    if let Some(base) = factory_base {
        let (Ok(ty), Ok(Some(parent))) = (class.cast::<PyType>(), module.dict().get_item(base))
        else {
            return Ok(None);
        };
        if class.is(&parent) || !ty.is_subclass(&parent).unwrap_or(false) {
            return Ok(None);
        }
    }
    if !test_enabled(class, name)? {
        return Ok(None);
    }
    let object = class.py().get_type::<PyAny>();
    for key in ["__init__", "__new__"] {
        if class
            .getattr(key)
            .and_then(|value| Ok(!value.is(&object.getattr(key)?)))
            .unwrap_or(true)
        {
            if let Ok(modules) = class
                .py()
                .import("sys")
                .and_then(|sys| sys.getattr("modules"))
                && let Ok(case) = modules
                    .get_item("unittest")
                    .and_then(|module| module.getattr("TestCase"))
                && class
                    .cast::<PyType>()
                    .is_ok_and(|ty| ty.is_subclass(&case).unwrap_or(false))
            {
                return Ok(Some(true));
            }
            return Err(format!(
                "test class `{name}` defines a custom constructor. Move setup into fixtures."
            ));
        }
    }
    Ok(factory_base.is_none().then_some(false))
}

/// Recent pytest versions wrap fixtures in a dedicated class. Earlier versions use functions.
fn loaded_pytest_fixture_type(py: Python<'_>) -> Option<Bound<'_, PyAny>> {
    let modules = py
        .import("sys")
        .ok()?
        .getattr("modules")
        .ok()?
        .cast_into::<PyDict>()
        .ok()?;
    let module = modules
        .get_item("_pytest.fixtures")
        .ok()??
        .cast_into::<PyModule>()
        .ok()?;
    module.dict().get_item("FixtureFunctionDefinition").ok()?
}

/// Returns `true` if `value` is a fixture — either a pytest-decorated function
/// (detected via `_fixture_function_marker` / `_pytestfixturefunction`) or a
/// Karva `FixtureFunctionDefinition` object.
fn is_fixture_value(value: &Bound<'_, PyAny>) -> bool {
    value.getattr("_fixture_function_marker").is_ok()
        || value.getattr("_pytestfixturefunction").is_ok()
        || value.cast::<FixtureFunctionDefinition>().is_ok()
}

/// Matches repeated definitions by the callable's source line.
fn find_function_statement(
    name: &str,
    first_line: Option<usize>,
    provider: &FixtureProvider,
) -> Option<Rc<StmtFunctionDef>> {
    let definitions = matching_module_functions(&provider.body, name);
    let definition = if let [definition] = definitions.as_slice() {
        *definition
    } else {
        let first_line = first_line?;
        let source = provider.source_file.to_source_code();
        definitions
            .into_iter()
            .find(|definition| source.line_index(definition.range.start()).get() == first_line)?
    };
    Some(Rc::new(definition.clone()))
}

/// Finds definitions in the module's namespace, including control-flow blocks.
fn matching_module_functions<'ast>(body: &'ast [Stmt], name: &str) -> Vec<&'ast StmtFunctionDef> {
    struct MatchingFunctions<'ast, 'name> {
        name: &'name str,
        definitions: Vec<&'ast StmtFunctionDef>,
    }

    impl<'ast> SourceOrderVisitor<'ast> for MatchingFunctions<'ast, '_> {
        fn visit_stmt(&mut self, stmt: &'ast Stmt) {
            match stmt {
                Stmt::FunctionDef(definition) => {
                    if definition.name.as_str() == self.name {
                        self.definitions.push(definition);
                    }
                }
                Stmt::ClassDef(_) => {}
                _ => source_order::walk_stmt(self, stmt),
            }
        }

        fn visit_expr(&mut self, _expr: &Expr) {}
    }

    let mut finder = MatchingFunctions {
        name,
        definitions: Vec::new(),
    };
    source_order::walk_body(&mut finder, body);
    finder.definitions
}

fn find_class_method_statement(
    body: &[Stmt],
    class_name: &str,
    method_name: &str,
) -> Option<Rc<StmtFunctionDef>> {
    for statement in body {
        let Stmt::ClassDef(class) = statement else {
            continue;
        };
        if class.name.as_str() == class_name {
            return class.body.iter().find_map(|statement| {
                let Stmt::FunctionDef(function) = statement else {
                    return None;
                };
                (function.name.as_str() == method_name).then(|| Rc::new(function.clone()))
            });
        }
    }
    None
}
