//! Fast, syntax-only collection of Python test and fixture definitions.

use std::collections::{HashMap, HashSet};

use camino::{Utf8Path, Utf8PathBuf};
use glob::Pattern;
use ruff_python_ast::visitor::{Visitor, walk_expr, walk_parameter, walk_stmt};
use ruff_python_ast::{Expr, Parameter, PythonVersion, Stmt, StmtClassDef, StmtFunctionDef};
use ruff_python_parser::{Mode, ParseOptions, Parsed, parse_unchecked};
use ruff_source_file::{SourceFile, SourceFileBuilder};
use ruff_text_size::{Ranged, TextRange, TextSize};
use thiserror::Error;

use karva_python_semantic::ModulePath;
use karva_python_semantic::{DecoratorBindings, is_fixture_function_with_bindings};

mod compatibility;
mod conditions;
mod constants;
mod imports;
mod models;
mod parametrize;
mod source;
mod static_results;

pub use compatibility::{
    CompatibilityFinding, OptionDeclaration, OptionDefault, PytestCompatibility,
    option_declarations, option_defaults,
};
pub use constants::SequenceConstants;
pub use imports::project_import_paths;
pub use models::{
    CollectedDoctest, CollectedModule, CollectedPackage, DoctestTarget, ModuleType, Selectors,
};
pub use parametrize::count_parametrize_cases_with_bindings;
pub use source::read_python_source;
pub use static_results::NameEvidence;
use static_results::{StaticExpansion, StaticResults};

/// Detects measurement references before releasing scheduling-only syntax.
fn uses_benchmark(body: &[Stmt]) -> bool {
    let mut visitor = BenchmarkVisitor::default();
    visitor.visit_body(body);
    visitor.found
}

/// Finds fixture parameters, references, and benchmark marker attributes.
#[derive(Default)]
struct BenchmarkVisitor {
    found: bool,

    /// Whether an enclosing function assigns its own `benchmark` variable, so
    /// the bare name cannot refer to the fixture or marker.
    shadowed: bool,
}

impl<'a> Visitor<'a> for BenchmarkVisitor {
    fn visit_stmt(&mut self, statement: &'a Stmt) {
        let outer = self.shadowed;
        if let Stmt::FunctionDef(function) = statement {
            for decorator in &function.decorator_list {
                self.visit_decorator(decorator);
            }
            // Defaults are evaluated outside the function.
            self.visit_parameters(&function.parameters);
            self.shadowed |= assigns_local_benchmark(&function.body);
        }
        walk_stmt(self, statement);
        self.shadowed = outer;
    }

    fn visit_expr(&mut self, expression: &'a Expr) {
        self.found |= match expression {
            Expr::Name(name) => !self.shadowed && name.id == "benchmark",
            Expr::Attribute(attribute) => attribute.attr.id == "benchmark",
            _ => false,
        };
        if !self.found {
            walk_expr(self, expression);
        }
    }

    fn visit_parameter(&mut self, parameter: &'a Parameter) {
        self.found |= parameter.name.id == "benchmark";
        walk_parameter(self, parameter);
    }
}

/// Whether assigning `benchmark` makes it a local variable throughout a function.
///
/// Python gives a name one scope for the whole function, so reads before the
/// assignment are local too. A `global` or `nonlocal` statement could redirect
/// the name, so any such statement disqualifies the function.
fn assigns_local_benchmark(body: &[Stmt]) -> bool {
    struct ScopeDeclarations(bool);

    impl<'a> Visitor<'a> for ScopeDeclarations {
        fn visit_stmt(&mut self, statement: &'a Stmt) {
            self.0 |= matches!(statement, Stmt::Global(_) | Stmt::Nonlocal(_));
            walk_stmt(self, statement);
        }
    }

    let assigned = body.iter().any(|statement| {
        matches!(statement, Stmt::Assign(assign)
        if assign.targets.iter().any(|target| {
            matches!(target, Expr::Name(name) if name.id == "benchmark")
        }))
    });
    if !assigned {
        return false;
    }
    let mut declarations = ScopeDeclarations(false);
    declarations.visit_body(body);
    !declarations.0
}

#[derive(Debug, Error)]
/// Failure to load source required for syntax collection.
pub enum CollectionError {
    /// Python source could not be read from disk.
    #[error("failed to read Python source file `{path}`: {source}")]
    ReadSource {
        /// Source path that could not be read.
        path: Utf8PathBuf,

        /// Underlying filesystem error.
        #[source]
        source: std::io::Error,
    },
}

/// Settings that control how test files are collected and parsed.
#[expect(
    clippy::struct_excessive_bools,
    reason = "collection switches describe independent opt-in behaviors"
)]
pub struct CollectionSettings<'a> {
    /// The Python version to use when parsing source files.
    pub python_version: PythonVersion,

    /// Pytest class prefixes and globs. None uses the default Test prefix.
    pub python_classes: Option<&'a [String]>,

    /// The prefix used to identify test functions (e.g., `"test_"`).
    pub test_function_prefix: &'a str,

    /// Whether to respect `.gitignore` and similar ignore files during file discovery.
    pub respect_ignore_files: bool,

    /// Whether to collect fixture function definitions in addition to test functions.
    pub collect_fixtures: bool,

    /// Whether to collect project-local test functions and classes explicitly imported by a test module.
    pub collect_imported_tests: bool,

    /// Whether to collect docstrings containing doctest examples.
    pub collect_doctests: bool,
}

impl CollectionSettings<'_> {
    /// Pytest treats plain names as prefixes and wildcard patterns as full matches.
    pub fn matches_class(&self, name: &str) -> bool {
        let Some(patterns) = self.python_classes else {
            return name.starts_with("Test");
        };
        patterns.iter().any(|pattern| {
            name.starts_with(pattern)
                || (pattern.contains(['*', '?', '['])
                    && Pattern::new(pattern).is_ok_and(|glob| glob.matches(name)))
        })
    }
}

/// Collects tests and fixtures from a Python file.
///
/// If `function_names` is empty, all matching tests are collected. Otherwise, only tests whose
/// function name or doctest selector appears in the list are collected.
/// Fixtures are always collected regardless of the filter.
pub fn collect_file(
    path: &Utf8PathBuf,
    cwd: &Utf8Path,
    settings: &CollectionSettings,
    function_names: &[String],
) -> Result<Option<CollectedModule>, CollectionError> {
    if ModulePath::new(path, cwd).is_none() {
        return Ok(None);
    }

    let source_text = read_python_source(path).map_err(|source| CollectionError::ReadSource {
        path: path.clone(),
        source,
    })?;
    let module_path = ModulePath::new(path, cwd).expect("module path was checked above");
    let options = ParseOptions::from(Mode::Module).with_target_version(settings.python_version);
    let parsed = parse_unchecked(&source_text, options).try_into_module();
    let Some(parsed) = parsed else {
        return Ok(None);
    };
    let module_body = conditions::resolve(parsed.into_suite(), settings.python_version);
    let imports = imported_definitions(path, cwd, &module_body, settings);

    Ok(Some(collect_source_from_body(
        module_path,
        source_text,
        settings,
        function_names,
        module_body.into_boxed_slice(),
        &imports,
    )))
}

/// Collects only metadata needed by controller-side test scheduling.
///
/// Source text, the module tree, and test function bodies are discarded before
/// returning. Test signatures, decorators, names, and source ranges are retained.
/// Requested fixture definitions remain complete.
pub fn collect_file_for_scheduling(
    path: &Utf8PathBuf,
    cwd: &Utf8Path,
    settings: &CollectionSettings,
    function_names: &[String],
) -> Result<Option<CollectedModule>, CollectionError> {
    if ModulePath::new(path, cwd).is_none() {
        return Ok(None);
    }

    let source_text = read_python_source(path).map_err(|source| CollectionError::ReadSource {
        path: path.clone(),
        source,
    })?;
    let options = ParseOptions::from(Mode::Module).with_target_version(settings.python_version);
    let parsed = parse_unchecked(&source_text, options).try_into_module();
    let Some(parsed) = parsed else {
        return Ok(None);
    };
    let is_valid = parsed.has_valid_syntax();
    let body = conditions::resolve(parsed.into_suite(), settings.python_version);
    let imports = imported_definitions(path, cwd, &body, settings);

    let module_path = ModulePath::new(path, cwd).expect("module path was checked above");
    Ok(Some(collect_source_for_scheduling_with_imports(
        module_path,
        &source_text,
        settings,
        function_names,
        is_valid,
        &body,
        &imports,
    )))
}

fn collect_source_for_scheduling_with_imports(
    module_path: ModulePath,
    source_text: &str,
    settings: &CollectionSettings,
    function_names: &[String],
    is_valid: bool,
    module_body: &[Stmt],
    imports: &ImportedDefinitions,
) -> CollectedModule {
    let module_type: ModuleType = module_path.path().into();
    let function_names: HashSet<&str> = function_names.iter().map(String::as_str).collect();
    let doctests = if settings.collect_doctests && module_type == ModuleType::Test {
        collect_doctests(module_body, source_text)
    } else {
        Vec::new()
    };
    let mut collected_module =
        CollectedModule::new(module_path, module_type, module_body, String::new());

    for doctest in doctests {
        if function_names.is_empty() || function_names.contains(doctest.name.as_str()) {
            collected_module.add_doctest(doctest);
        }
    }

    let constants = SequenceConstants::new(module_body);
    let mut bindings = DecoratorBindings::default();
    let mut static_results = StaticResults::new(module_type);
    if !is_valid {
        static_results.mark(NameEvidence::Unknown);
    }
    let classes = module_classes_with_imports(module_body, &imports.classes);
    let unittest = unittest_aliases(module_body);
    // Imported classes read their own module's globals, not this module's constants.
    let imported_constants = SequenceConstants::default();
    let imported_bindings = DecoratorBindings::default();
    let imported_options = ClassMethodOptions {
        settings,
        function_names: &function_names,
        bindings: &imported_bindings,
        constants: &imported_constants,
        imports,
        owners: &imports.class_owners(),
        unittest: &unittest,
        scheduling_only: true,
    };
    collect_imported_test_classes(
        &mut collected_module,
        module_body,
        &classes,
        &imported_options,
        &imports.classes,
    );
    let mut ordinary = HashSet::new();
    for statement in module_body {
        if imports.collect_function(statement, &mut collected_module, &function_names, true) {
            continue;
        }
        collect_local_class(
            &mut ordinary,
            &mut collected_module,
            statement,
            &classes,
            &ClassMethodOptions {
                bindings: &bindings,
                constants: &constants,
                ..imported_options
            },
        );
        static_results.observe(statement, bindings.latest(), settings);
        let expansion = match statement {
            Stmt::FunctionDef(function) => StaticExpansion::new(function, bindings.latest()),
            _ => StaticExpansion::Unknown,
        };
        if let Some(selection) = select_function(
            statement,
            settings,
            &function_names,
            &mut bindings,
            &constants,
        ) && let Stmt::FunctionDef(function) = statement
        {
            let mut function = function.clone();
            if let CollectedFunction::Test(case_count) = selection {
                static_results.add_test(&function, case_count, expansion);
                function.body = Vec::new();
            }
            selection.add_to(&mut collected_module, function);
        }
    }
    // Class decorators and inherited methods can change the results after import.
    if collected_module.test_function_selectors.is_none() {
        collected_module.set_static_results(static_results);
    }

    collected_module
}

/// Collects tests and fixtures from supplied Python source.
///
/// This is the source-first collection boundary used for unsaved editor buffers.
/// Ruff's error recovery preserves any functions it can parse from incomplete source.
/// Returns `None` when `path` lies outside `cwd` or cannot produce a module syntax tree.
pub fn collect_source(
    path: &Utf8PathBuf,
    cwd: &Utf8Path,
    source_text: String,
    settings: &CollectionSettings,
    function_names: &[String],
) -> Option<CollectedModule> {
    let module_path = ModulePath::new(path, cwd)?;
    collect_source_with_module_path(module_path, source_text, settings, function_names)
}

/// Collects Python source whose import name is known independently of its path.
///
/// Framework modules may be installed outside the project root, so their dotted
/// name cannot be derived from the project-relative path.
pub fn collect_source_with_module_name(
    path: &Utf8PathBuf,
    module_name: &str,
    source_text: String,
    settings: &CollectionSettings,
    function_names: &[String],
) -> Option<CollectedModule> {
    collect_source_with_module_path(
        ModulePath::new_with_name(path.clone(), module_name.to_owned()),
        source_text,
        settings,
        function_names,
    )
}

fn collect_source_with_module_path(
    module_path: ModulePath,
    source_text: String,
    settings: &CollectionSettings,
    function_names: &[String],
) -> Option<CollectedModule> {
    let parse_options =
        ParseOptions::from(Mode::Module).with_target_version(settings.python_version);
    let parsed = parse_unchecked(&source_text, parse_options).try_into_module()?;
    Some(collect_source_from_body(
        module_path,
        source_text,
        settings,
        function_names,
        conditions::resolve(parsed.into_suite(), settings.python_version).into_boxed_slice(),
        &ImportedDefinitions::default(),
    ))
}

fn collect_source_from_body(
    module_path: ModulePath,
    source_text: String,
    settings: &CollectionSettings,
    function_names: &[String],
    module_body: Box<[Stmt]>,
    imports: &ImportedDefinitions,
) -> CollectedModule {
    let module_type: ModuleType = module_path.path().into();

    let function_names: HashSet<&str> = function_names.iter().map(String::as_str).collect();
    let mut collected_module =
        CollectedModule::new(module_path, module_type, &module_body, source_text);

    if settings.collect_doctests && module_type == ModuleType::Test {
        for doctest in collect_doctests(&module_body, &collected_module.source_text) {
            if function_names.is_empty() || function_names.contains(doctest.name.as_str()) {
                collected_module.add_doctest(doctest);
            }
        }
    }

    let constants = SequenceConstants::new(&module_body);
    let mut bindings = DecoratorBindings::default();
    let classes = module_classes_with_imports(&module_body, &imports.classes);
    let unittest = unittest_aliases(&module_body);
    // Imported classes read their own module's globals, not this module's constants.
    let imported_constants = SequenceConstants::default();
    let imported_bindings = DecoratorBindings::default();
    let imported_options = ClassMethodOptions {
        settings,
        function_names: &function_names,
        bindings: &imported_bindings,
        constants: &imported_constants,
        imports,
        owners: &imports.class_owners(),
        unittest: &unittest,
        scheduling_only: false,
    };
    collect_imported_test_classes(
        &mut collected_module,
        &module_body,
        &classes,
        &imported_options,
        &imports.classes,
    );
    let mut ordinary = HashSet::new();
    for statement in &module_body {
        if imports.collect_function(statement, &mut collected_module, &function_names, false) {
            continue;
        }
        collect_local_class(
            &mut ordinary,
            &mut collected_module,
            statement,
            &classes,
            &ClassMethodOptions {
                bindings: &bindings,
                constants: &constants,
                ..imported_options
            },
        );
        if let (Some(selection), Stmt::FunctionDef(function)) = (
            select_function(
                statement,
                settings,
                &function_names,
                &mut bindings,
                &constants,
            ),
            statement,
        ) {
            selection.add_to(&mut collected_module, function.clone());
        }
    }
    collected_module.module_body = module_body;
    collected_module
}

fn collect_imported_test_classes(
    module: &mut CollectedModule,
    module_body: &[Stmt],
    classes: &HashMap<&str, &StmtClassDef>,
    options: &ClassMethodOptions<'_>,
    imported_classes: &[(String, StmtClassDef, SourceFile)],
) {
    if !options.settings.collect_imported_tests {
        return;
    }
    let local_classes = module_classes(module_body);
    let mut seen = HashSet::new();
    for (name, class, _) in imported_classes.iter().rev() {
        if local_classes.contains_key(name.as_str()) || !seen.insert(name.as_str()) {
            continue;
        }
        collect_class_methods(module, class, classes, name, options, None);
    }
}

fn module_classes(module_body: &[Stmt]) -> HashMap<&str, &StmtClassDef> {
    module_body
        .iter()
        .filter_map(|statement| match statement {
            Stmt::ClassDef(class) => Some((class.name.as_str(), class)),
            _ => None,
        })
        .collect()
}

fn module_classes_with_imports<'a>(
    module_body: &'a [Stmt],
    imported_classes: &'a [(String, StmtClassDef, SourceFile)],
) -> HashMap<&'a str, &'a StmtClassDef> {
    let mut classes = module_classes(module_body);
    for (name, class, _) in imported_classes {
        classes.entry(name.as_str()).or_insert(class);
    }
    classes
}

/// Project-local definitions reachable through explicit imports. Functions are
/// keyed by their final binding in the importing module.
#[derive(Default)]
struct ImportedDefinitions {
    qualified: QualifiedBases,
    classes: Vec<(String, StmtClassDef, SourceFile)>,
    functions: HashMap<String, (TextSize, StmtFunctionDef, SourceFile)>,
}

fn remove_shadowed<T>(bindings: &mut HashMap<String, T>, statement: &Stmt) {
    if bindings.is_empty() {
        return;
    }
    match statement {
        Stmt::FunctionDef(function) => {
            bindings.remove(function.name.as_str());
        }
        Stmt::ClassDef(class) => {
            bindings.remove(class.name.as_str());
        }
        Stmt::Import(import) => {
            for alias in &import.names {
                let name = alias.asname.as_ref().map_or_else(
                    || alias.name.as_str().split('.').next().unwrap_or_default(),
                    |name| name.as_str(),
                );
                bindings.remove(name);
            }
        }
        Stmt::ImportFrom(import) => {
            for alias in &import.names {
                bindings.remove(alias.asname.as_ref().unwrap_or(&alias.name).as_str());
            }
        }
        Stmt::Assign(assign) => {
            for target in &assign.targets {
                if let Expr::Name(name) = target {
                    bindings.remove(name.id.as_str());
                }
            }
        }
        Stmt::AnnAssign(assign) if assign.value.is_some() => {
            if let Expr::Name(name) = &*assign.target {
                bindings.remove(name.id.as_str());
            }
        }
        _ => {}
    }
}

impl ImportedDefinitions {
    fn class_owners(&self) -> HashMap<*const StmtClassDef, &BaseModule> {
        self.classes
            .iter()
            .filter_map(|(_, class, source)| {
                let module = self.qualified.modules.get(Utf8Path::new(source.name()))?;
                Some((std::ptr::from_ref(class), module))
            })
            .collect()
    }

    /// Emit imports in source order and skip local definitions replaced by a later import.
    fn collect_function(
        &self,
        statement: &Stmt,
        module: &mut CollectedModule,
        names: &HashSet<&str>,
        scheduling: bool,
    ) -> bool {
        if self.functions.is_empty() {
            return false;
        }
        if let Stmt::FunctionDef(function) = statement {
            return self.functions.contains_key(function.name.as_str());
        }
        let Stmt::ImportFrom(import) = statement else {
            return false;
        };
        for alias in &import.names {
            let name = alias.asname.as_ref().unwrap_or(&alias.name).as_str();
            let Some((offset, function, source)) = self.functions.get(name) else {
                continue;
            };
            if *offset != alias.start() || (!names.is_empty() && !names.contains(name)) {
                continue;
            }
            let mut function = function.clone();
            if scheduling {
                function.body.clear();
            }
            let index = module.test_function_defs.len();
            module.add_test_function_def(function, None);
            module.set_test_function_selector(index, name.to_owned());
            module.set_test_function_source(index, source.clone());
        }
        false
    }
}

/// Load explicit test imports and base classes without executing Python.
fn imported_definitions(
    path: &Utf8PathBuf,
    cwd: &Utf8Path,
    body: &[Stmt],
    settings: &CollectionSettings,
) -> ImportedDefinitions {
    let mut base_names = HashSet::new();
    for statement in body {
        let Stmt::ClassDef(class) = statement else {
            continue;
        };
        for base in class.bases() {
            if let Expr::Name(name) = base {
                base_names.insert(name.id.as_str());
            }
        }
    }
    let mut definitions = ImportedDefinitions::default();
    if base_names.is_empty() && !settings.collect_imported_tests {
        definitions
            .qualified
            .load(path, cwd, body, settings.python_version);
        return definitions;
    }
    for statement in body {
        remove_shadowed(&mut definitions.functions, statement);
        let Stmt::ImportFrom(import) = statement else {
            continue;
        };
        let aliases = import
            .names
            .iter()
            .filter(|alias| {
                let name = alias.asname.as_ref().unwrap_or(&alias.name).as_str();
                name != "*"
                    && (base_names.contains(name)
                        || (settings.collect_imported_tests
                            && (settings.matches_class(name)
                                || name.starts_with(settings.test_function_prefix))))
            })
            .collect::<Vec<_>>();
        if aliases.is_empty() {
            continue;
        }
        let mut imported_body = None;
        let mut candidates = Vec::new();
        let mut seen_candidates = HashSet::new();
        let mut root = path.parent();
        while let Some(current) = root {
            if !current.starts_with(cwd) {
                break;
            }
            for candidate in project_import_paths(current, path, import) {
                if seen_candidates.insert(candidate.clone()) {
                    candidates.push(candidate);
                }
            }
            if current == cwd {
                break;
            }
            root = current.parent();
        }
        for candidate in candidates {
            let Ok(imported_source) = read_python_source(&candidate) else {
                continue;
            };
            let options =
                ParseOptions::from(Mode::Module).with_target_version(settings.python_version);
            let Some(imported) = parse_unchecked(&imported_source, options).try_into_module()
            else {
                continue;
            };
            if !imported.has_valid_syntax() {
                continue;
            }
            imported_body = Some((
                conditions::resolve(imported.into_suite(), settings.python_version),
                candidate,
                imported_source,
            ));
            break;
        }
        let Some((imported_body, candidate_path, imported_source)) = imported_body else {
            continue;
        };
        let imported_source_file =
            SourceFileBuilder::new(candidate_path.as_str(), imported_source).finish();
        let mut bindings = None;
        let mut has_class = false;
        for alias in aliases {
            let local_name = alias.asname.as_ref().unwrap_or(&alias.name);
            for statement in imported_body.iter().rev() {
                match statement {
                    Stmt::ClassDef(class) if class.name.as_str() == alias.name.as_str() => {
                        has_class = true;
                        definitions.classes.push((
                            local_name.to_string(),
                            class.clone(),
                            imported_source_file.clone(),
                        ));
                        break;
                    }
                    Stmt::FunctionDef(function)
                        if function.name.as_str() == alias.name.as_str() =>
                    {
                        if settings.collect_imported_tests
                            && local_name
                                .as_str()
                                .starts_with(settings.test_function_prefix)
                            && !is_fixture_function_with_bindings(
                                function,
                                bindings
                                    .get_or_insert_with(|| {
                                        DecoratorBindings::from_statements(&imported_body)
                                    })
                                    .before(function.start()),
                            )
                        {
                            definitions.functions.insert(
                                local_name.to_string(),
                                (
                                    alias.start(),
                                    function.clone(),
                                    imported_source_file.clone(),
                                ),
                            );
                        }
                        break;
                    }
                    _ => {}
                }
            }
        }
        if has_class {
            definitions
                .qualified
                .modules
                .entry(candidate_path.clone())
                .or_insert_with(|| {
                    BaseModule::new(&candidate_path, cwd, imported_body, imported_source_file)
                });
        }
    }
    definitions
        .qualified
        .load(path, cwd, body, settings.python_version);
    definitions
}

/// Include re-exports such as `from tests.unittest import TestCase`.
/// Discovery verifies candidates against the real Python class.
fn unittest_aliases(body: &[Stmt]) -> HashSet<&str> {
    body.iter()
        .filter_map(|stmt| match stmt {
            Stmt::ImportFrom(import) => Some(&import.names),
            _ => None,
        })
        .flatten()
        .filter(|alias| is_case_name(alias.name.as_str()))
        .map(|alias| alias.asname.as_ref().unwrap_or(&alias.name).as_str())
        .collect()
}

fn is_case_name(name: &str) -> bool {
    matches!(name, "TestCase" | "IsolatedAsyncioTestCase")
}

/// Keep module bindings separate from classes exported into the test namespace.
/// A module can be reached through several aliases or through a cycle.
#[derive(Default)]
struct QualifiedBases {
    roots: HashMap<TextSize, Utf8PathBuf>,
    modules: HashMap<Utf8PathBuf, BaseModule>,
}

/// Definitions and bindings in the module where an inherited method was written.
struct BaseModule {
    source: SourceFile,
    classes: HashMap<String, StmtClassDef>,
    unittest: HashSet<String>,
    imports: HashMap<TextSize, Utf8PathBuf>,

    /// Directly imported bases, keyed by use site so later rebinding cannot change them.
    named: HashMap<TextSize, (Utf8PathBuf, String)>,
}

impl QualifiedBases {
    fn load(&mut self, path: &Utf8Path, cwd: &Utf8Path, body: &[Stmt], version: PythonVersion) {
        self.roots = base_modules(path, cwd, body);
        let mut pending: Vec<_> = self
            .roots
            .values()
            .chain(self.modules.values().flat_map(BaseModule::dependencies))
            .cloned()
            .collect();
        while let Some(candidate) = pending.pop() {
            if candidate == path || self.modules.contains_key(&candidate) {
                continue;
            }
            let Ok(source) = read_python_source(&candidate) else {
                continue;
            };
            let options = ParseOptions::from(Mode::Module).with_target_version(version);
            let Some(parsed) = parse_unchecked(&source, options)
                .try_into_module()
                .filter(Parsed::has_valid_syntax)
            else {
                continue;
            };
            let body = parsed.into_suite();
            let source = SourceFileBuilder::new(candidate.as_str(), source).finish();
            let module = BaseModule::new(&candidate, cwd, body, source);
            pending.extend(module.dependencies().cloned());
            self.modules.insert(candidate, module);
        }
    }
}

impl BaseModule {
    fn dependencies(&self) -> impl Iterator<Item = &Utf8PathBuf> {
        self.imports
            .values()
            .chain(self.named.values().map(|(path, _)| path))
    }

    fn new(candidate: &Utf8Path, cwd: &Utf8Path, body: Vec<Stmt>, source: SourceFile) -> Self {
        let imports = base_modules(candidate, cwd, &body);
        let named = named_bases(candidate, cwd, &body);

        let unittest = unittest_aliases(&body)
            .into_iter()
            .map(str::to_owned)
            .collect();
        let classes = body
            .into_iter()
            .filter_map(|stmt| match stmt {
                Stmt::ClassDef(class) => Some((class.name.to_string(), class)),
                _ => None,
            })
            .collect();
        Self {
            source,
            classes,
            unittest,
            imports,
            named,
        }
    }
}

/// Follow direct imports in the defining module, never a same-named class in the caller.
fn named_bases(
    path: &Utf8Path,
    cwd: &Utf8Path,
    body: &[Stmt],
) -> HashMap<TextSize, (Utf8PathBuf, String)> {
    let mut active = HashMap::new();
    let mut bases = HashMap::new();
    for statement in body {
        if let Stmt::ClassDef(class) = statement {
            for base in class.bases() {
                if let Expr::Name(name) = base
                    && let Some((import, original)) = active.get(name.id.as_str()).copied()
                    && let Some(file) = path
                        .ancestors()
                        .skip(1)
                        .take_while(|root| root.starts_with(cwd))
                        .flat_map(|root| project_import_paths(root, path, import))
                        .find(|file| file.is_file())
                {
                    bases.insert(base.start(), (file, String::from(original)));
                }
            }
        }
        remove_shadowed(&mut active, statement);
        if let Stmt::ImportFrom(import) = statement {
            for alias in &import.names {
                let binding = alias.asname.as_ref().unwrap_or(&alias.name);
                active.insert(binding.to_string(), (import, alias.name.as_str()));
            }
        }
    }
    bases
}

/// Resolve only modules used as class bases, without importing Python code.
fn base_modules(path: &Utf8Path, cwd: &Utf8Path, body: &[Stmt]) -> HashMap<TextSize, Utf8PathBuf> {
    let mut names = HashSet::new();
    for stmt in body {
        if let Stmt::ClassDef(class) = stmt {
            for base in class.bases() {
                if let Expr::Attribute(attr) = base
                    && let Expr::Name(name) = attr.value.as_ref()
                {
                    names.insert(name.id.as_str());
                }
            }
        }
    }
    let mut modules = HashMap::new();
    if names.is_empty() {
        return modules;
    }
    let mut active = HashMap::new();
    for stmt in body {
        if let Stmt::ClassDef(class) = stmt {
            for base in class.bases() {
                if let Expr::Attribute(attr) = base
                    && let Expr::Name(name) = attr.value.as_ref()
                    && let Some(file) = active.get(name.id.as_str())
                {
                    modules.insert(base.start(), Utf8PathBuf::clone(file));
                }
            }
        }
        remove_shadowed(&mut active, stmt);
        let (aliases, level, package) = match stmt {
            Stmt::Import(import) => (&import.names, 0, None),
            Stmt::ImportFrom(import) => (&import.names, import.level, import.module.as_ref()),
            _ => continue,
        };
        for alias in aliases {
            let binding = alias.asname.as_ref().unwrap_or(&alias.name).as_str();
            if !names.contains(binding) {
                continue;
            }
            let mut relative = Utf8PathBuf::new();
            if let Some(package) = package {
                relative.extend(package.as_str().split('.'));
            }
            relative.extend(alias.name.as_str().split('.'));
            let Some(parent) = path.parent() else {
                continue;
            };
            let roots = parent.ancestors().take_while(|root| root.starts_with(cwd));
            let mut roots = roots
                .enumerate()
                .filter(|(index, _)| level == 0 || *index + 1 == level as usize);
            if let Some(file) = roots.find_map(|(_, root)| {
                let module = root.join(&relative);
                [module.join("__init__.py"), module.with_extension("py")]
                    .into_iter()
                    .find(|file| file.is_file())
            }) {
                active.insert(binding.to_owned(), file);
            }
        }
    }
    modules
}

struct ClassMethodOptions<'a> {
    unittest: &'a HashSet<&'a str>,
    settings: &'a CollectionSettings<'a>,
    function_names: &'a HashSet<&'a str>,
    bindings: &'a DecoratorBindings,
    constants: &'a SequenceConstants,
    imports: &'a ImportedDefinitions,
    owners: &'a HashMap<*const StmtClassDef, &'a BaseModule>,
    scheduling_only: bool,
}

/// A classmethod returning `type(...)` can publish a subclass under a module
/// binding. Schedule only known inherited methods and verify the result in Python.
fn collect_local_class(
    ordinary: &mut HashSet<*const StmtClassDef>,
    module: &mut CollectedModule,
    statement: &Stmt,
    classes: &HashMap<&str, &StmtClassDef>,
    options: &ClassMethodOptions<'_>,
) {
    if let Stmt::ClassDef(class) = statement {
        // A chain of ordinary helper classes needs no repeated ancestor walks.
        // Keep their definitions available for subclasses that do match.
        if class.bases().iter().all(|base| {
            matches!(base, Expr::Name(name) if !is_case_name(name.id.as_str())
                && !options.unittest.contains(name.id.as_str())
                && classes.get(name.id.as_str()).is_some_and(|base| ordinary.contains(&std::ptr::from_ref(*base))))
        }) {
            ordinary.insert(std::ptr::from_ref(class));
            if !options.settings.matches_class(class.name.as_str()) {
                return;
            }
        }
        collect_class_methods(module, class, classes, class.name.as_str(), options, None);
    } else if let Stmt::Assign(assign) = statement
        && let [Expr::Name(target)] = assign.targets.as_slice()
        && !classes.contains_key(target.id.as_str())
        && let Expr::Call(call) = assign.value.as_ref()
        && let Expr::Attribute(factory) = call.func.as_ref()
        && let Expr::Name(receiver) = factory.value.as_ref()
        && let Some(base) = classes.get(receiver.id.as_str())
    {
        collect_class_methods(
            module,
            base,
            classes,
            target.id.as_str(),
            options,
            Some((receiver.id.as_str(), factory.attr.as_str())),
        );
    }
}

fn is_subclass_factory(method: &StmtFunctionDef) -> bool {
    let Some(Stmt::Return(ret)) = method.body.last() else {
        return false;
    };
    let Some(Expr::Call(call)) = ret.value.as_deref() else {
        return false;
    };
    matches!(call.func.as_ref(), Expr::Name(name) if name.id == "type")
        && call.arguments.args.len() == 3
        && method.decorator_list.iter().any(|decorator| matches!(&decorator.expression, Expr::Name(name) if name.id == "classmethod"))
}

/// Collect pytest and unittest methods, including methods inherited from
/// project-local bases. A child declaration overrides its inherited method.
fn collect_class_methods(
    module: &mut CollectedModule,
    class: &StmtClassDef,
    classes: &HashMap<&str, &StmtClassDef>,
    class_name: &str,
    options: &ClassMethodOptions<'_>,
    factory: Option<(&str, &str)>,
) {
    let (unittest, hierarchy) = class_hierarchy(class, classes, options);

    if (!unittest && (factory.is_some() || !options.settings.matches_class(class_name)))
        || factory.is_none() && class.body.iter().any(|statement| {
            matches!(statement, Stmt::Assign(assign)
                if assign.targets.iter().any(|target| matches!(target, Expr::Name(name) if name.id == "__test__"))
                    && matches!(assign.value.as_ref(), Expr::BooleanLiteral(value) if !value.value))
        })
    {
        return;
    }
    // Class marks can expand the method's case count after import. Scheduling only
    // the method decorator's indices would silently omit the extra combinations.
    let dynamic = !class.decorator_list.is_empty()
        || !class.bases().is_empty()
        || class
            .body
            .iter()
            .any(|statement| matches!(statement, Stmt::Assign(_) | Stmt::AnnAssign(_)));

    // Visit the preferred definition first, then restore base-before-child order.
    let mut methods = Vec::new();
    let mut names = HashSet::new();
    for (owner, source) in hierarchy.into_iter().rev() {
        for statement in owner.body.iter().rev() {
            if let Stmt::FunctionDef(method) = statement
                && names.insert(method.name.as_str())
            {
                methods.push((source, method));
            }
        }
    }
    methods.reverse();
    if let Some((_, name)) = factory
        && !methods
            .iter()
            .any(|(_, method)| method.name.as_str() == name && is_subclass_factory(method))
    {
        return;
    }
    let mut factory_base = factory.map(|(base, _)| base);
    for (source, function) in methods {
        let selector = format!("{class_name}::{}", function.name);
        let prefix = if unittest {
            "test"
        } else {
            options.settings.test_function_prefix
        };
        if !function.name.starts_with(prefix)
            || (!options.function_names.is_empty()
                && !options.function_names.contains(class_name)
                && !options.function_names.contains(selector.as_str()))
        {
            continue;
        }
        if is_fixture_function_with_bindings(function, options.bindings.latest()) {
            continue;
        }
        let selection = CollectedFunction::Test(if dynamic {
            None
        } else {
            count_parametrize_cases_with_bindings(
                function,
                options.bindings.latest(),
                options.constants,
            )
        });
        let mut function = function.clone();
        if options.scheduling_only {
            function.body = Vec::new();
        }
        if let Some(index) = selection.add_to(module, function) {
            module.has_unittest |= unittest;
            module.set_test_function_selector(index, selector);
            if let Some(base) = factory_base.take() {
                module
                    .test_function_selectors
                    .get_or_insert_with(Box::default)
                    .factory_bases
                    .insert(class_name.to_owned(), base.to_owned());
            }
            if let Some(source) = source {
                module.set_test_function_source(index, (*source).clone());
            }
        }
    }
}

/// Resolve each definition once in its declaring module. Postorder gives us
/// the base classes before their children, even for deep inheritance chains.
fn class_hierarchy<'a>(
    class: &'a StmtClassDef,
    classes: &HashMap<&str, &'a StmtClassDef>,
    options: &ClassMethodOptions<'a>,
) -> (bool, Vec<(&'a StmtClassDef, Option<&'a SourceFile>)>) {
    let qualified = &options.imports.qualified;
    let mut unittest = false;
    let mut hierarchy = Vec::new();
    let mut positions = HashMap::new();
    let mut parents = Vec::new();
    let resolve = |current: &'a StmtClassDef, module: Option<&'a BaseModule>| {
        let module = module.or_else(|| options.owners.get(&std::ptr::from_ref(current)).copied());
        let current = module
            .and_then(|owner| owner.classes.get(current.name.as_str()))
            .unwrap_or(current);
        (current, module)
    };
    let mut stack = vec![(resolve(class, None), None::<Vec<*const StmtClassDef>>)];
    while let Some(((current, module), bases)) = stack.pop() {
        let key = std::ptr::from_ref(current);
        if let Some(bases) = bases {
            // A base still being visited is a cycle, not a resolved ancestor.
            parents.push(
                bases
                    .iter()
                    .filter_map(|base| positions.get(base).copied().flatten())
                    .collect::<Vec<usize>>(),
            );
            positions.insert(key, Some(hierarchy.len()));
            hierarchy.push((current, module.map(|owner| &owner.source)));
            continue;
        }
        if positions.contains_key(&key) {
            continue;
        }
        positions.insert(key, None);
        let mut resolved = Vec::new();
        for base in current.bases() {
            let (name, owner) = match base {
                Expr::Name(name) => {
                    unittest |= is_case_name(name.id.as_str())
                        || module.map_or_else(
                            || options.unittest.contains(name.id.as_str()),
                            |module| module.unittest.contains(name.id.as_str()),
                        );
                    if let Some((path, original)) = module.and_then(|m| m.named.get(&base.start()))
                    {
                        let Some(target) = qualified.modules.get(path) else {
                            continue;
                        };
                        (original.as_str(), Some(target))
                    } else {
                        (name.id.as_str(), module)
                    }
                }
                Expr::Attribute(attr) => {
                    unittest |= is_case_name(attr.attr.as_str());
                    let bindings = module.map_or(&qualified.roots, |module| &module.imports);
                    let Some(target) = bindings
                        .get(&base.start())
                        .and_then(|path| qualified.modules.get(path))
                    else {
                        continue;
                    };
                    (attr.attr.as_str(), Some(target))
                }
                _ => continue,
            };
            let parent = match owner {
                Some(owner) => owner.classes.get(name),
                None => classes.get(name).copied(),
            };
            if let Some(parent) = parent {
                resolved.push(resolve(parent, owner));
            }
        }
        let bases = resolved
            .iter()
            .map(|(parent, _)| std::ptr::from_ref(*parent))
            .collect();
        stack.push(((current, module), Some(bases)));
        stack.extend(resolved.into_iter().map(|base| (base, None)));
    }
    if parents.iter().any(|bases| bases.len() > 1) {
        // A conflicting order has no valid Python MRO. Keep only local methods.
        if let Some(order) = reverse_mro(parents) {
            hierarchy = order.into_iter().map(|index| hierarchy[index]).collect();
        } else {
            hierarchy = hierarchy.pop().into_iter().collect();
        }
    }
    (unittest, hierarchy)
}

/// Compute Python's C3 order, stored backwards for base-first collection.
/// Move each list into its last consumer so single inheritance extends a
/// chain without copying its entire prefix.
fn reverse_mro(parents: Vec<Vec<usize>>) -> Option<Vec<usize>> {
    let mut uses = vec![0usize; parents.len()];
    for &base in parents.iter().flatten() {
        uses[base] += 1;
    }
    let mut orders: Vec<Vec<usize>> = Vec::with_capacity(parents.len());
    for (index, mut bases) in parents.into_iter().enumerate() {
        let mut take_order = |base: usize| {
            uses[base] -= 1;
            if uses[base] == 0 {
                std::mem::take(&mut orders[base])
            } else {
                orders[base].clone()
            }
        };
        let mut order = match bases.as_slice() {
            [] => Vec::new(),
            [base] => take_order(*base),
            _ => {
                let mut lists: Vec<_> = bases.iter().copied().map(take_order).collect();
                bases.reverse();
                lists.push(bases);
                merge_mro(lists)?
            }
        };
        order.push(index);
        orders.push(order);
    }
    orders.pop()
}

/// Pick the first head absent from every tail. Counts keep each selection
/// independent of the length of the remaining ancestor lists.
fn merge_mro(mut lists: Vec<Vec<usize>>) -> Option<Vec<usize>> {
    let mut tails = HashMap::new();
    for list in &lists {
        for &base in list.iter().rev().skip(1) {
            *tails.entry(base).or_insert(0usize) += 1;
        }
    }
    let mut result = Vec::new();
    while lists.iter().any(|list| !list.is_empty()) {
        let head = lists
            .iter()
            .filter_map(|list| list.last().copied())
            .find(|base| tails.get(base).copied().unwrap_or_default() == 0)?;
        result.push(head);
        for list in &mut lists {
            if list.last() == Some(&head) {
                list.pop();
                if let Some(next) = list.last() {
                    *tails.get_mut(next)? -= 1;
                }
            }
        }
    }
    result.reverse();
    Some(result)
}

enum CollectedFunction {
    Fixture,
    Test(Option<usize>),
}

impl CollectedFunction {
    fn add_to(self, module: &mut CollectedModule, function: StmtFunctionDef) -> Option<usize> {
        match self {
            Self::Fixture => {
                module.add_fixture_function_def(function);
                None
            }
            Self::Test(count) => {
                module.add_test_function_def(function, count);
                Some(module.test_function_defs.len() - 1)
            }
        }
    }
}

fn select_function(
    statement: &Stmt,
    settings: &CollectionSettings,
    function_names: &HashSet<&str>,
    bindings: &mut DecoratorBindings,
    constants: &SequenceConstants,
) -> Option<CollectedFunction> {
    let selected = if let Stmt::FunctionDef(function) = statement {
        if settings.collect_fixtures
            && is_fixture_function_with_bindings(function, bindings.latest())
        {
            Some(CollectedFunction::Fixture)
        } else if is_test_function_to_collect(
            &function.name,
            function_names,
            settings.test_function_prefix,
        ) {
            Some(CollectedFunction::Test(
                count_parametrize_cases_with_bindings(function, bindings.latest(), constants),
            ))
        } else {
            None
        }
    } else {
        None
    };
    bindings.update(statement);
    selected
}

fn collect_doctests(module_body: &[Stmt], source_text: &str) -> Vec<CollectedDoctest> {
    let mut doctests = Vec::new();
    collect_body_doctest(
        module_body,
        DoctestTarget::Module,
        source_text,
        &mut doctests,
    );

    for statement in module_body {
        collect_object_doctests(statement, "", source_text, &mut doctests);
    }

    doctests
}

fn collect_object_doctests(
    statement: &Stmt,
    parent: &str,
    source_text: &str,
    doctests: &mut Vec<CollectedDoctest>,
) {
    let (name, body, recurse) = match statement {
        Stmt::FunctionDef(function) => (function.name.as_str(), function.body.as_slice(), false),
        Stmt::ClassDef(class) => (class.name.as_str(), class.body.as_slice(), true),
        _ => return,
    };
    let object_name = if parent.is_empty() {
        name.to_string()
    } else {
        format!("{parent}.{name}")
    };
    remove_redefined_doctests(doctests, &object_name);
    collect_body_doctest(
        body,
        DoctestTarget::Object(object_name.clone()),
        source_text,
        doctests,
    );

    if recurse {
        for statement in body {
            collect_object_doctests(statement, &object_name, source_text, doctests);
        }
    }
}

fn remove_redefined_doctests(doctests: &mut Vec<CollectedDoctest>, object_name: &str) {
    doctests.retain(|doctest| match &doctest.target {
        DoctestTarget::Module => true,
        DoctestTarget::Object(existing) => {
            existing != object_name
                && !existing
                    .strip_prefix(object_name)
                    .is_some_and(|suffix| suffix.starts_with('.'))
        }
    });
}

fn collect_body_doctest(
    body: &[Stmt],
    target: DoctestTarget,
    source_text: &str,
    doctests: &mut Vec<CollectedDoctest>,
) {
    let Some(Stmt::Expr(docstring)) = body.first() else {
        return;
    };
    let Expr::StringLiteral(value) = docstring.value.as_ref() else {
        return;
    };
    if !value.value.to_str().lines().any(is_doctest_prompt) {
        return;
    }

    let range = prompt_range(source_text, value.range()).unwrap_or_else(|| value.range());
    let name = match &target {
        DoctestTarget::Module => "doctest:@module".to_string(),
        DoctestTarget::Object(object_name) => format!("doctest:{object_name}"),
    };
    doctests.push(CollectedDoctest {
        target,
        name,
        range,
    });
}

fn is_doctest_prompt(line: &str) -> bool {
    let Some(rest) = line.trim_start().strip_prefix(">>>") else {
        return false;
    };
    let source = rest.trim_start();
    rest.starts_with(char::is_whitespace) && !source.is_empty() && !source.starts_with('#')
}

fn prompt_range(source_text: &str, range: TextRange) -> Option<TextRange> {
    let source = source_text.get(usize::from(range.start())..usize::from(range.end()))?;
    let mut line_offset = 0;
    let mut prompt_offset = None;
    for line in source.split_inclusive('\n') {
        if is_doctest_prompt(line)
            && let Some(prompt) = line.find(">>>")
        {
            prompt_offset = Some(line_offset + prompt);
            break;
        }
        line_offset += line.len();
    }
    let offset = prompt_offset?;
    let offset = TextSize::try_from(offset).ok()?;
    Some(TextRange::at(range.start() + offset, TextSize::new(3)))
}

/// Returns `true` if a function should be collected as a test.
///
/// When `explicit_names` is empty, any function whose name starts with
/// `prefix` is considered a test. When `explicit_names` is provided,
/// only functions whose name appears in the list are collected.
fn is_test_function_to_collect(name: &str, explicit_names: &HashSet<&str>, prefix: &str) -> bool {
    if explicit_names.is_empty() {
        name.starts_with(prefix)
    } else {
        explicit_names.contains(name)
    }
}

#[cfg(test)]
mod tests {
    use indoc::indoc;
    use std::fmt::Write;
    use std::fs;

    use camino::Utf8PathBuf;
    use rstest::rstest;
    use ruff_python_ast::PythonVersion;

    use super::*;

    #[test]
    fn version_guards_select_the_same_definitions_in_both_collection_phases() {
        let (_dir, root, path) = python_file(
            "test_versions.py",
            indoc! {r"
                import six
                import sys as runtime

                if six.PY3:
                    def test_b(active): pass
                    def test_u(): pass
                else:
                    def test_b(inactive): pass
                    def test_u(): pass
                    def test_legacy(): pass

                class TestValidation:
                    if runtime.version_info >= (3, 0):
                        def test_bytes(self): pass
                    if runtime.version_info <= (3, 12):
                        def test_old(self): pass
                    elif runtime.version_info > (3, 12):
                        def test_current(self): pass
                    else:
                        def test_other(self): pass
            "},
        );
        let full = collect_file(&path, &root, &settings(), &[])
            .expect("read")
            .expect("collect");
        let scheduled = collect_file_for_scheduling(&path, &root, &settings(), &[])
            .expect("read")
            .expect("schedule");
        let expected = ["test_b", "test_u", "test_bytes", "test_current"];
        assert_eq!(function_names(&full.test_function_defs), expected);
        assert_eq!(function_names(&scheduled.test_function_defs), expected);
        assert_eq!(
            full.test_function_defs[0].parameters.args[0]
                .parameter
                .name
                .as_str(),
            "active"
        );
    }

    #[test]
    fn unknown_and_shadowed_guards_do_not_select_either_branch() {
        let (_dir, root, path) = python_file(
            "test_unknown.py",
            indoc! {r"
                import six
                import sys
                if False:
                    def test_inactive(): pass
                elif probe():
                    def test_unknown(): pass
                else:
                    def test_fallback(): pass
                class TestExample:
                    sys = custom
                    if sys.version_info >= (3, 0):
                        def test_shadowed(self): pass
                six.PY3 = False
                if six.PY3:
                    def test_modified(): pass
                if sys.version_info >= (3, 0):
                    def test_active(): pass
            "},
        );
        let module = collect_file(&path, &root, &settings(), &[])
            .expect("read")
            .expect("collect");
        assert_eq!(function_names(&module.test_function_defs), ["test_active"]);
    }

    fn settings() -> CollectionSettings<'static> {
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

    #[rstest]
    #[case("def test(benchmark): pass", true)]
    #[case("@pytest.mark.benchmark\ndef test(): pass", true)]
    #[case("def test():\n    benchmark(work)", true)]
    #[case("def test():\n    benchmark = 0.5\n    assert benchmark", false)]
    #[case("def test():\n    assert benchmark\n    benchmark = 0.5", false)]
    #[case("def test(benchmark):\n    benchmark = 0.5", true)]
    #[case(
        "def test():\n    if flag:\n        benchmark = 0.5\n    benchmark(work)",
        true
    )]
    #[case("def test():\n    global benchmark\n    benchmark = 0.5", true)]
    #[case(
        "def test():\n    benchmark = 0.5\ndef other():\n    benchmark(work)",
        true
    )]
    #[case("@mark(benchmark)\ndef test():\n    benchmark = 0.5", true)]
    #[case("def test(value=benchmark):\n    benchmark = 0.5", true)]
    fn local_variables_do_not_count_as_benchmarks(#[case] source: &str, #[case] expected: bool) {
        let module = ruff_python_parser::parse_module(source).expect("valid source");

        assert_eq!(uses_benchmark(&module.into_suite()), expected);
    }

    #[rstest]
    #[case(b"# -*- coding: big5 -*-\ndef test_\xa4\xa4(): pass\n", "test_中")]
    #[case(b"# coding: latin-1\ndef test_\xdf(): pass\n", "test_ß")]
    fn collects_encoded_source_in_both_phases(#[case] source: &[u8], #[case] expected: &str) {
        let (_temp_dir, root, path) = python_file("test_encoded.py", "");
        fs::write(&path, source).expect("write encoded module");
        let full = collect_file(&path, &root, &settings(), &[])
            .expect("collect")
            .expect("module");
        let scheduled = collect_file_for_scheduling(&path, &root, &settings(), &[])
            .expect("schedule")
            .expect("module");
        assert_eq!(function_names(&full.test_function_defs), [expected]);
        assert_eq!(function_names(&scheduled.test_function_defs), [expected]);
    }

    #[test]
    fn collect_file_reports_read_errors() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let cwd = Utf8Path::from_path(temp_dir.path()).expect("temp dir should be UTF-8");
        let path = cwd.join("test_unreadable.py");
        std::fs::create_dir(&path).expect("create directory at Python file path");

        let error = collect_file(&path, cwd, &settings(), &[]).expect_err("read should fail");

        assert!(matches!(
            error,
            CollectionError::ReadSource { path: error_path, .. } if error_path == path
        ));
    }

    #[test]
    fn collect_file_collects_prefixed_tests() {
        let (_temp_dir, root, path) = python_file(
            "test_sample.py",
            indoc! {r"
                def helper(): pass
                def test_first(): pass
                def test_second(): pass
            "},
        );

        let module = collect_file(&path, &root, &settings(), &[])
            .expect("collect file")
            .expect("module should collect");

        assert_eq!(
            function_names(&module.test_function_defs),
            ["test_first", "test_second"]
        );
        assert_eq!(module.fixture_function_defs.as_slice(), []);
    }

    #[test]
    fn collect_file_collects_explicit_function_names() {
        let (_temp_dir, root, path) = python_file(
            "test_sample.py",
            indoc! {r"
                def helper(): pass
                def test_first(): pass
                def test_second(): pass
            "},
        );

        let module = collect_file(&path, &root, &settings(), &["helper".to_string()])
            .expect("collect file")
            .expect("module should collect");

        assert_eq!(function_names(&module.test_function_defs), ["helper"]);
    }

    #[test]
    fn explicit_selection_preserves_source_order_and_ignores_duplicates() {
        let (_temp_dir, root, path) = python_file(
            "test_sample.py",
            indoc! {r"
                def helper(): pass
                def test_excluded(): pass
                def test_last(): pass
            "},
        );
        let names = [
            "test_last".to_string(),
            "helper".to_string(),
            "helper".to_string(),
        ];
        let module = collect_file(&path, &root, &settings(), &names)
            .expect("collect file")
            .expect("module should collect");
        let scheduled = collect_file_for_scheduling(&path, &root, &settings(), &names)
            .expect("collect scheduling metadata")
            .expect("module should collect");

        assert_eq!(
            function_names(&module.test_function_defs),
            ["helper", "test_last"]
        );
        assert_eq!(
            function_names(&scheduled.test_function_defs),
            ["helper", "test_last"]
        );
    }

    #[test]
    fn scheduling_collection_preserves_metadata_and_doctests_without_test_bodies() {
        let (_temp_dir, root, path) = python_file(
            "test_sample.py",
            r#"
import karva

@fixture
def db():
    return 1

@karva.tags.parametrize("a", [1, 2])
@karva.tags.parametrize("b", [3, 4, 5])
async def test_metadata(a: int, b: int) -> None:
    """
    >>> 1 + 1
    2
    """
    assert a + b > 0
"#,
        );
        let settings = CollectionSettings {
            collect_fixtures: true,
            collect_doctests: true,
            ..settings()
        };
        let full = collect_file(&path, &root, &settings, &[])
            .expect("collect full source")
            .expect("module should collect");
        let scheduled = collect_file_for_scheduling(&path, &root, &settings, &[])
            .expect("collect scheduling metadata")
            .expect("module should collect");
        let full_test = &full.test_function_defs[0];
        let scheduled_test = &scheduled.test_function_defs[0];

        assert_eq!(scheduled_test.body.as_slice(), []);
        assert_ne!(full_test.body.as_slice(), []);
        assert_eq!(scheduled_test.name, full_test.name);
        assert_eq!(scheduled_test.range, full_test.range);
        assert_eq!(scheduled_test.is_async, full_test.is_async);
        assert_eq!(scheduled_test.parameters, full_test.parameters);
        assert_eq!(scheduled_test.returns, full_test.returns);
        assert_eq!(scheduled_test.decorator_list, full_test.decorator_list);
        assert_eq!(scheduled.count_parametrize_cases(scheduled_test), Some(6));
        assert_eq!(full.count_parametrize_cases(full_test), Some(6));
        assert_eq!(scheduled.doctests.len(), 1);
        assert_eq!(scheduled.doctests[0].name, "doctest:test_metadata");
        assert_eq!(scheduled.doctests[0].range, full.doctests[0].range);
        assert_eq!(scheduled.fixture_function_defs, full.fixture_function_defs);
    }

    #[rstest]
    #[case::plain("def test_a(tmp_path): pass", NameEvidence::Exact, true)]
    #[case::pytest_mark("@pytest.mark.slow\ndef test_a(): pass", NameEvidence::Exact, true)]
    #[case::karva_tag("@karva.tags.skip\ndef test_a(): pass", NameEvidence::Exact, true)]
    #[case::mark_condition(
        "@pytest.mark.skipif(sys.platform == 'win32', reason='')\ndef test_a(): pass",
        NameEvidence::Exact,
        true
    )]
    #[case::parameters(
        "@pytest.mark.parametrize('x', [1, (2,)])\ndef test_a(x): pass",
        NameEvidence::Exact,
        false
    )]
    #[case::skip_in_body("def test_a(): pytest.skip()", NameEvidence::Exact, true)]
    #[case::nested_generator("def test_a():\n    def inner(): yield", NameEvidence::Exact, true)]
    #[case::helpers(
        "def helper(): globals()\nclass Helper(dict):\n    size: int = 1\ndef test_a(): pass",
        NameEvidence::Exact,
        true
    )]
    #[case::fixture(
        "@pytest.fixture\ndef value(): return 1\ndef test_a(): pass",
        NameEvidence::Exact,
        true
    )]
    #[case::standard_calls(
        "pattern = re.compile('a')\nsizes = [n * 2 for n in range(3)]\ndef test_a(): pass",
        NameEvidence::Exact,
        true
    )]
    #[case::module_import("import numpy as np\ndef test_a(): pass", NameEvidence::Exact, true)]
    #[case::imported_name(
        "from numpy import array\ndef test_a(): pass",
        NameEvidence::MaybeParametrized,
        true
    )]
    #[case::conditional_import(
        "try:\n    from fast import dumps\nexcept ImportError as error:\n    dumps = None\ndef test_a(): pass",
        NameEvidence::MaybeParametrized,
        true
    )]
    #[case::unseen_call(
        "import numpy as np\nvalues = np.zeros(3)\ndef test_a(): pass",
        NameEvidence::MaybeParametrized,
        true
    )]
    #[case::opaque_decorator(
        "import plugin\n@plugin.fixture\ndef value(): pass\ndef test_a(): pass",
        NameEvidence::MaybeParametrized,
        true
    )]
    #[case::harmless_helper(
        "def make(): return 1\nvalue = make()\ndef test_a(): pass",
        NameEvidence::MaybeParametrized,
        true
    )]
    #[case::ids(
        "@pytest.mark.parametrize('x', [1], ids=['one'])\ndef test_a(x): pass",
        NameEvidence::Unknown,
        false
    )]
    #[case::indirect(
        "@pytest.mark.parametrize('x', [1], indirect=True)\ndef test_a(x): pass",
        NameEvidence::Unknown,
        false
    )]
    #[case::param_object(
        "@pytest.mark.parametrize('x', [pytest.param(1, id='one')])\ndef test_a(x): pass",
        NameEvidence::Unknown,
        false
    )]
    #[case::no_cases(
        "@pytest.mark.parametrize('x', [])\ndef test_a(x): pass",
        NameEvidence::Unknown,
        false
    )]
    #[case::dynamic_cases(
        "@pytest.mark.parametrize('x', cases())\ndef test_a(x): pass",
        NameEvidence::Unknown,
        false
    )]
    #[case::class_marks(
        "@pytest.mark.parametrize('x', [1, 2])\nclass TestGroup:\n    def test_a(self, x): pass",
        NameEvidence::Unknown,
        false
    )]
    #[case::unknown_decorator("@decorate\ndef test_a(): pass", NameEvidence::Unknown, false)]
    #[case::module_tags("pytestmark = marks\ndef test_a(): pass", NameEvidence::Unknown, false)]
    #[case::generator("def test_a(): yield", NameEvidence::Unknown, true)]
    #[case::duplicate("def test_a(): pass\ndef test_a(): pass", NameEvidence::Unknown, true)]
    #[case::conditional_test(
        "def test_a(): pass\nif flag:\n    def test_b(): pass",
        NameEvidence::Unknown,
        true
    )]
    #[case::rebound(
        "def test_a(): pass\ntest_a = wrap(test_a)",
        NameEvidence::Unknown,
        true
    )]
    #[case::passed_on("def test_a(): pass\nregister(test_a)", NameEvidence::Unknown, true)]
    #[case::deleted("def test_a(): pass\ndel test_a", NameEvidence::Unknown, true)]
    #[case::imported_over(
        "def test_a(): pass\nfrom other import test_a",
        NameEvidence::Unknown,
        true
    )]
    #[case::imported_test(
        "from other import test_b\ndef test_a(): pass",
        NameEvidence::Unknown,
        true
    )]
    #[case::imported_class(
        "from other import TestBase\ndef test_a(): pass",
        NameEvidence::Unknown,
        true
    )]
    #[case::star_import("def test_a(): pass\nfrom other import *", NameEvidence::Unknown, true)]
    #[case::test_class(
        "class TestThings:\n    def test_b(self): pass\ndef test_a(): pass",
        NameEvidence::Unknown,
        false
    )]
    #[case::unittest_class(
        "import unittest\nclass Things(unittest.TestCase): pass\ndef test_a(): pass",
        NameEvidence::Unknown,
        true
    )]
    #[case::class_with_unseen_base(
        "from other import Base\nclass Things(Base): pass\ndef test_a(): pass",
        NameEvidence::Unknown,
        true
    )]
    #[case::class_with_test_method(
        "class Things:\n    def test_b(self): pass\ndef test_a(): pass",
        NameEvidence::Unknown,
        true
    )]
    #[case::fixture_parameters(
        "@pytest.fixture(params=[1, 2])\ndef value(request): pass\ndef test_a(): pass",
        NameEvidence::Unknown,
        true
    )]
    #[case::generate_hook(
        "def pytest_generate_tests(metafunc): pass\ndef test_a(): pass",
        NameEvidence::Unknown,
        true
    )]
    #[case::namespace_write(
        "globals()['test_b'] = print\ndef test_a(): pass",
        NameEvidence::Unknown,
        true
    )]
    #[case::namespace_helper(
        "def install(): globals()['test_b'] = print\ninstall()\ndef test_a(): pass",
        NameEvidence::Unknown,
        true
    )]
    #[case::module_by_name(
        "import other\nother.install(__name__)\ndef test_a(): pass",
        NameEvidence::MaybeParametrized,
        true
    )]
    #[case::logger_by_name(
        "import logging\nlog = logging.getLogger(__name__)\ndef test_a(): pass",
        NameEvidence::Exact,
        true
    )]
    #[case::module_skip(
        "if flag:\n    pytest.skip(allow_module_level=True)\ndef test_a(): pass",
        NameEvidence::Unknown,
        true
    )]
    #[case::importorskip(
        "np = pytest.importorskip('numpy')\ndef test_a(): pass",
        NameEvidence::Unknown,
        true
    )]
    #[case::renamed_importorskip(
        "from pytest import importorskip as need\nneed('numpy')\ndef test_a(): pass",
        NameEvidence::Unknown,
        true
    )]
    #[case::doctest("'''\n>>> 1\n1\n'''\ndef test_a(): pass", NameEvidence::Unknown, true)]
    #[case::syntax_error("def test_a(): pass\ndef broken(:", NameEvidence::Unknown, true)]
    fn scheduling_collection_records_name_evidence(
        #[case] source: &str,
        #[case] evidence: NameEvidence,
        #[case] exact_name: bool,
    ) {
        let source = format!("{source}\n");
        let source = source.strip_prefix("'''").map_or_else(
            || format!("import karva\nimport pytest\nimport re\nimport sys\n{source}"),
            |docstring| format!("'''{docstring}"),
        );
        let (_temp_dir, root, path) = python_file("test_sample.py", &source);
        let settings = CollectionSettings {
            collect_doctests: true,
            ..settings()
        };

        let module = collect_file_for_scheduling(&path, &root, &settings, &[])
            .expect("collect file")
            .expect("module should collect");

        assert_eq!(module.name_evidence(), evidence);
        assert_eq!(
            module.has_exact_test_name(&module.test_function_defs[0]),
            exact_name
        );
    }

    #[test]
    fn collect_file_collects_fixtures_when_enabled() {
        let (_temp_dir, root, path) = python_file(
            "test_sample.py",
            indoc! {r"
                from karva import fixture
                @fixture
                def db(): pass
                def test_uses_db(): pass
            "},
        );
        let settings = CollectionSettings {
            collect_fixtures: true,
            ..settings()
        };

        let module = collect_file(&path, &root, &settings, &[])
            .expect("collect file")
            .expect("module should collect");

        assert_eq!(function_names(&module.fixture_function_defs), ["db"]);
        assert_eq!(function_names(&module.test_function_defs), ["test_uses_db"]);
    }

    #[test]
    fn collect_file_collects_module_function_class_and_method_doctests() {
        let (_temp_dir, root, path) = python_file(
            "sample.py",
            r#"
"""Module docs.

>>> 1 + 1
2
"""
def function():
    """Function docs.

    >>> 2 + 2
    4
    """
class Thing:
    """Class docs.

    >>> 3 + 3
    6
    """
    def method(self):
        """Method docs.

        >>> 4 + 4
        8
        """
def ordinary():
    """Documentation without an example."""
"#,
        );
        let settings = CollectionSettings {
            collect_doctests: true,
            ..settings()
        };

        let module = collect_file(&path, &root, &settings, &[])
            .expect("collect file")
            .expect("module should collect");

        let names: Vec<_> = module
            .doctests
            .iter()
            .map(|doctest| doctest.name.as_str())
            .collect();
        assert_eq!(
            names,
            [
                "doctest:@module",
                "doctest:function",
                "doctest:Thing",
                "doctest:Thing.method"
            ]
        );
    }

    #[test]
    fn collect_file_ignores_doctests_when_disabled() {
        let (_temp_dir, root, path) = python_file(
            "sample.py",
            r#"
"""
>>> 1 + 1
2
"""
"#,
        );

        let module = collect_file(&path, &root, &settings(), &[])
            .expect("collect file")
            .expect("module should collect");

        assert!(module.doctests.is_empty());
    }

    #[test]
    fn collect_file_filters_doctests_by_selector() {
        let (_temp_dir, root, path) = python_file(
            "sample.py",
            r#"
"""
>>> 1 + 1
2
"""
class Thing:
    """
    >>> 2 + 2
    4
    """
"#,
        );
        let settings = CollectionSettings {
            collect_doctests: true,
            ..settings()
        };

        let module = collect_file(&path, &root, &settings, &["doctest:Thing".to_string()])
            .expect("collect file")
            .expect("module should collect");

        assert_eq!(module.doctests.len(), 1);
        assert_eq!(
            module.doctests[0].target,
            DoctestTarget::Object("Thing".to_string())
        );
    }

    #[test]
    fn doctest_prompt_requires_executable_source() {
        assert!(is_doctest_prompt(">>> value"));
        assert!(is_doctest_prompt("    >>>\tvalue"));
        assert!(!is_doctest_prompt(">>>"));
        assert!(!is_doctest_prompt(">>>   "));
        assert!(!is_doctest_prompt(">>> # comment"));
        assert!(!is_doctest_prompt(">>>value"));

        let source = indoc! {r#"
            """Mention >>> inline.
            >>> value
            """"#};
        let range = TextRange::new(
            TextSize::default(),
            TextSize::try_from(source.len()).expect("source length should fit"),
        );
        let prompt = prompt_range(source, range).expect("find executable prompt");
        assert_eq!(
            usize::from(prompt.start()),
            source.find("\n>>>").expect("find prompt line") + 1
        );
    }

    #[test]
    fn collect_file_uses_the_final_object_binding() {
        let (_temp_dir, root, path) = python_file(
            "sample.py",
            r#"
def documented():
    """
    >>> 1
    1
    """

def documented():
    """
    >>> 2
    2
    """

class Thing:
    def stale(self):
        """
        >>> 3
        3
        """

class Thing:
    """
    >>> 4
    4
    """
"#,
        );
        let settings = CollectionSettings {
            collect_doctests: true,
            ..settings()
        };

        let module = collect_file(&path, &root, &settings, &[])
            .expect("collect file")
            .expect("module should collect");

        let names: Vec<_> = module
            .doctests
            .iter()
            .map(|doctest| doctest.name.as_str())
            .collect();
        assert_eq!(names, ["doctest:documented", "doctest:Thing"]);
    }

    #[test]
    fn collect_file_skips_unreadable_paths_outside_cwd() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let root = Utf8PathBuf::from_path_buf(temp_dir.path().to_path_buf())
            .expect("temp path should be UTF-8");
        let outside_dir = tempfile::tempdir().expect("create outside temp dir");
        let cwd = Utf8PathBuf::from_path_buf(outside_dir.path().to_path_buf())
            .expect("outside temp path should be UTF-8");

        let module =
            collect_file(&root.join("missing.py"), &cwd, &settings(), &[]).expect("collect file");

        assert!(module.is_none());
    }

    #[test]
    fn collect_source_uses_unsaved_text() {
        let (_temp_dir, root, path) = python_file("test_sample.py", "def helper(): pass\n");
        let source_text = "def test_unsaved(): pass\n".to_string();

        let module = collect_source(&path, &root, source_text.clone(), &settings(), &[])
            .expect("module should collect");

        assert_eq!(function_names(&module.test_function_defs), ["test_unsaved"]);
        let range = module.test_function_defs[0].range;
        assert_eq!(
            module
                .source_text
                .get(usize::from(range.start())..usize::from(range.end())),
            Some("def test_unsaved(): pass")
        );
        assert_eq!(module.source_text, source_text);
    }

    #[test]
    fn collect_source_recovers_from_syntax_errors() {
        let (_temp_dir, root, path) = python_file("test_sample.py", "");
        let source_text = indoc! {r"
            broken =
            def test_after_error(): pass
        "}
        .to_string();

        let module = collect_source(&path, &root, source_text, &settings(), &[])
            .expect("module should collect");

        assert_eq!(
            function_names(&module.test_function_defs),
            ["test_after_error"]
        );
    }

    #[test]
    fn collect_source_respects_configured_prefix() {
        let (_temp_dir, root, path) = python_file("test_sample.py", "");
        let source_text = indoc! {r"
            def test_default(): pass
            def spec_custom(): pass
        "}
        .to_string();
        let settings = CollectionSettings {
            test_function_prefix: "spec_",
            ..settings()
        };

        let module = collect_source(&path, &root, source_text, &settings, &[])
            .expect("module should collect");

        assert_eq!(function_names(&module.test_function_defs), ["spec_custom"]);
    }

    #[test]
    fn collect_source_collects_fixtures() {
        let (_temp_dir, root, path) = python_file("test_sample.py", "");
        let source_text = indoc! {r"
            from karva import fixture
            @fixture
            def database(): pass
        "}
        .to_string();
        let settings = CollectionSettings {
            collect_fixtures: true,
            ..settings()
        };

        let module = collect_source(&path, &root, source_text, &settings, &[])
            .expect("module should collect");

        assert_eq!(function_names(&module.fixture_function_defs), ["database"]);
    }

    #[test]
    fn collect_source_resolves_fixture_aliases_and_shadowing() {
        let (_temp_dir, root, path) = python_file("test_sample.py", "");
        let source_text = indoc! {r"
            from karva import fixture as resource

            @resource
            def first(): pass

            resource = custom

            @resource
            def second(): pass

            @other.fixture
            def third(): pass
        "};
        let settings = CollectionSettings {
            collect_fixtures: true,
            ..settings()
        };
        let module = collect_source(&path, &root, source_text.to_owned(), &settings, &[])
            .expect("module should collect");

        assert_eq!(function_names(&module.fixture_function_defs), ["first"]);
    }

    #[test]
    fn collect_source_skips_paths_outside_cwd() {
        let (_temp_dir, _root, path) = python_file("test_sample.py", "");
        let outside_dir = tempfile::tempdir().expect("create outside temp dir");
        let cwd = Utf8PathBuf::from_path_buf(outside_dir.path().to_path_buf())
            .expect("outside temp path should be UTF-8");

        let module = collect_source(
            &path,
            &cwd,
            "def test_sample(): pass\n".to_string(),
            &settings(),
            &[],
        );

        assert!(module.is_none());
    }

    #[rstest]
    fn imported_class_inherits_from_its_own_import(#[values(false, true)] scheduling: bool) {
        let dir = tempfile::tempdir().expect("temporary directory");
        let root = Utf8PathBuf::from_path_buf(dir.path().to_owned()).expect("UTF-8 path");
        fs::write(
            root.join("base.py"),
            b"# coding: latin-1\n# \xe9\nclass Base:\n    def test_inherited(self): pass\n",
        )
        .expect("base");
        fs::write(
            root.join("middle.py"),
            "from base import Base as Parent\nclass TestMiddle(Parent): pass\n",
        )
        .expect("middle");
        let path = root.join("test_child.py");
        fs::write(
            &path,
            "from middle import TestMiddle\nclass Parent:\n    def test_wrong(self): pass\n",
        )
        .expect("child");
        let mut settings = settings();
        settings.collect_imported_tests = true;
        let collect = if scheduling {
            collect_file_for_scheduling
        } else {
            collect_file
        };
        let module = collect(&path, &root, &settings, &[])
            .expect("collect")
            .expect("module");
        assert_eq!(
            function_names(&module.test_function_defs),
            ["test_inherited"]
        );
    }

    #[test]
    fn collect_file_includes_methods_from_an_imported_base_class() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let root = Utf8PathBuf::from_path_buf(temp_dir.path().to_path_buf())
            .expect("temp path should be UTF-8");
        let base = root.join("base.py");
        let test_file = root.join("test_child.py");
        std::fs::write(
            &base,
            indoc! {r"
                class Base:
                    def test_inherited(self): pass
                    def test_overridden(self): pass
            "},
        )
        .expect("write base module");
        std::fs::write(
            &test_file,
            indoc! {r"
                from base import Base

                class TestChild(Base):
                    def test_overridden(self): pass
                    def test_local(self): pass
            "},
        )
        .expect("write test module");

        let module = collect_file(&test_file, &root, &settings(), &[])
            .expect("collect file")
            .expect("module should collect");
        let names = function_names(&module.test_function_defs);
        assert_eq!(names, ["test_inherited", "test_overridden", "test_local"]);
        assert!(
            module
                .test_function_selectors
                .as_ref()
                .and_then(|s| s.source(0))
                .is_some()
        );
        assert!(
            module
                .test_function_selectors
                .as_ref()
                .and_then(|s| s.source(1))
                .is_none()
        );
        for (index, function) in module.test_function_defs.iter().enumerate() {
            assert_eq!(
                module.test_selector(index, function),
                format!("TestChild::{}", names[index])
            );
        }

        let scheduled = collect_file_for_scheduling(&test_file, &root, &settings(), &[])
            .expect("collect scheduling metadata")
            .expect("module should collect");
        assert_eq!(
            function_names(&scheduled.test_function_defs),
            ["test_inherited", "test_overridden", "test_local"]
        );
    }

    #[test]
    fn imported_functions_select_the_final_alias_in_both_collection_phases() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let root = Utf8PathBuf::from_path_buf(temp_dir.path().to_path_buf())
            .expect("temp path should be UTF-8");
        let imported = root.join("helpers.py");
        let test_file = root.join("test_importer.py");
        fs::write(&imported, "def first(): pass\ndef second(): pass\n").expect("write helpers");
        fs::write(
            &test_file,
            indoc! {"
            def test_alias(): pass
            from helpers import first as test_alias, first as test_other
            from helpers import second as test_alias
        "},
        )
        .expect("write importer");
        let settings = CollectionSettings {
            collect_imported_tests: true,
            ..settings()
        };
        let names = ["test_alias".to_owned()];
        let scheduled = collect_file_for_scheduling(&test_file, &root, &settings, &names)
            .expect("schedule")
            .expect("module");
        let full = collect_file(&test_file, &root, &settings, &names)
            .expect("collect")
            .expect("module");
        assert_eq!(function_names(&scheduled.test_function_defs), ["second"]);
        assert_eq!(function_names(&full.test_function_defs), ["second"]);
        assert_eq!(
            scheduled.test_selector(0, &scheduled.test_function_defs[0]),
            "test_alias"
        );
        assert_eq!(
            full.test_selector(0, &full.test_function_defs[0]),
            "test_alias"
        );
        assert_eq!(
            full.test_function_selectors
                .as_ref()
                .and_then(|s| s.source(0))
                .expect("source")
                .name(),
            imported.as_str()
        );
    }

    #[test]
    fn collect_file_collects_explicitly_imported_test_classes_only_when_enabled() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let root = Utf8PathBuf::from_path_buf(temp_dir.path().to_path_buf())
            .expect("temp path should be UTF-8");
        let imported = root.join("test_base.py");
        let test_file = root.join("test_importer.py");
        std::fs::write(
            &imported,
            "class TestImported:\n    def test_case(self): pass\n",
        )
        .expect("write imported test module");
        std::fs::write(
            &test_file,
            "from test_base import TestImported as TestAlias\n",
        )
        .expect("write importing test module");

        let disabled = collect_file(&test_file, &root, &settings(), &[])
            .expect("collect disabled file")
            .expect("module should collect");
        assert_eq!(disabled.test_function_defs.len(), 0);

        let enabled_settings = CollectionSettings {
            collect_imported_tests: true,
            ..settings()
        };
        let enabled = collect_file(&test_file, &root, &enabled_settings, &[])
            .expect("collect enabled file")
            .expect("module should collect");
        assert_eq!(function_names(&enabled.test_function_defs), ["test_case"]);
        assert_eq!(
            enabled.test_selector(0, &enabled.test_function_defs[0]),
            "TestAlias::test_case"
        );
        assert_eq!(
            enabled
                .test_function_selectors
                .as_ref()
                .and_then(|s| s.source(0))
                .expect("imported source")
                .name(),
            imported.as_str()
        );
    }

    #[test]
    fn imported_test_classes_respect_local_shadowing_and_test_exclusion() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let root = Utf8PathBuf::from_path_buf(temp_dir.path().to_path_buf())
            .expect("temp path should be UTF-8");
        let imported = root.join("test_base.py");
        let test_file = root.join("test_importer.py");
        std::fs::write(
            &imported,
            "class TestImported:\n    __test__ = False\n    def test_imported(self): pass\n",
        )
        .expect("write imported test module");
        std::fs::write(
            &test_file,
            "from test_base import TestImported\n\nclass TestImported:\n    def test_local(self): pass\n",
        )
        .expect("write importing test module");

        let settings = CollectionSettings {
            collect_imported_tests: true,
            ..settings()
        };
        let module = collect_file(&test_file, &root, &settings, &[])
            .expect("collect file")
            .expect("module should collect");
        assert_eq!(function_names(&module.test_function_defs), ["test_local"]);
    }

    #[test]
    fn collect_file_resolves_imports_from_a_test_package_root() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let root = Utf8PathBuf::from_path_buf(temp_dir.path().to_path_buf())
            .expect("temp path should be UTF-8");
        let tests = root.join("tests");
        std::fs::create_dir(&tests).expect("create tests directory");
        std::fs::write(tests.join("__init__.py"), "").expect("write package marker");
        std::fs::write(
            tests.join("base.py"),
            "class Base:\n    def test_inherited(self): pass\n",
        )
        .expect("write base module");
        let test_file = tests.join("test_child.py");
        std::fs::write(
            &test_file,
            "from base import Base\nclass TestChild(Base):\n    pass\n",
        )
        .expect("write test module");

        let module = collect_file(&test_file, &root, &settings(), &[])
            .expect("collect file")
            .expect("module should collect");
        assert_eq!(
            function_names(&module.test_function_defs),
            ["test_inherited"]
        );
        assert_eq!(
            module
                .test_function_selectors
                .as_ref()
                .and_then(|s| s.source(0))
                .expect("inherited method source")
                .name(),
            tests.join("base.py").as_str()
        );
    }

    #[rstest]
    fn qualified_unittest_bases(
        #[values("from . import helpers as h", "import helpers as h")] import: &str,
        #[values(false, true)] scheduling: bool,
    ) {
        let (_dir, root, path) = python_file(
            "test_child.py",
            indoc! {r"
            from . import parent
            class Cases(parent.Cases):
                def test_override(self): pass
                def testLocal(self): pass
        "},
        );
        fs::write(
            root.join("helpers.py"),
            indoc! {r"
            from unittest import TestCase as Case
            class Base(Case):
                def test_inherited(self): pass
                def test_override(self): pass
        "},
        )
        .expect("write base");
        fs::write(
            root.join("parent.py"),
            format!("{import}\nclass Cases(h.Base): pass\n"),
        )
        .expect("write parent");

        let collect = if scheduling {
            collect_file_for_scheduling
        } else {
            collect_file
        };
        let module = collect(&path, &root, &settings(), &[])
            .expect("collect")
            .expect("module");
        assert!(module.has_unittest);
        assert_eq!(
            function_names(&module.test_function_defs),
            ["test_inherited", "test_override", "testLocal"]
        );
        let selectors = module
            .test_function_selectors
            .as_ref()
            .expect("method selectors");
        assert_eq!(
            selectors.source(0).expect("inherited source").name(),
            root.join("helpers.py").as_str()
        );
        assert!(selectors.source(1).is_none());
    }

    #[test]
    fn qualified_bases_do_not_export_classes_or_infer_unittest_from_suffixes() {
        let (_dir, root, path) = python_file(
            "test_child.py",
            indoc! {r"
            from . import helpers
            class Cases(helpers.CustomTestCase):
                def test_local(self): pass
        "},
        );
        fs::write(
            root.join("helpers.py"),
            indoc! {r"
            class CustomTestCase:
                def test_inherited(self): pass
            class TestUnrelated:
                def test_other(self): pass
        "},
        )
        .expect("write helpers");
        let settings = CollectionSettings {
            collect_imported_tests: true,
            ..settings()
        };
        let module = collect_file(&path, &root, &settings, &[])
            .expect("collect")
            .expect("module");
        assert_eq!(module.test_function_defs.len(), 0);
        assert!(!module.has_unittest);
    }

    #[test]
    fn cyclic_module_bases_do_not_duplicate_methods() {
        let (_dir, root, path) = python_file(
            "test_child.py",
            "from . import a\nclass TestChild(a.Base): pass\n",
        );
        fs::write(
            root.join("a.py"),
            "from . import b\nclass Base(b.Base):\n    def test_a(self): pass\n",
        )
        .expect("write first module");
        fs::write(
            root.join("b.py"),
            "from . import a\nclass Base(a.Base):\n    def test_b(self): pass\n",
        )
        .expect("write second module");
        let module = collect_file(&path, &root, &settings(), &[])
            .expect("collect")
            .expect("module");
        assert_eq!(
            function_names(&module.test_function_defs),
            ["test_b", "test_a"]
        );
    }

    #[test]
    fn qualified_bases_use_the_binding_at_the_class_statement() {
        let (_dir, root, path) = python_file(
            "test_child.py",
            indoc! {r"
            import helpers as h
            class Before(h.Base): pass
            h = Replacement
            class After(h.Base): pass
            import other as h
            class Last(h.Base): pass
        "},
        );
        fs::write(
            root.join("helpers.py"),
            "import unittest\nclass Base(unittest.TestCase):\n    def test_first(self): pass\n",
        )
        .expect("write helpers");
        fs::write(
            root.join("other.py"),
            "import unittest\nclass Base(unittest.TestCase):\n    def test_last(self): pass\n",
        )
        .expect("write other");
        let module = collect_file(&path, &root, &settings(), &[])
            .expect("collect")
            .expect("module");
        assert_eq!(
            function_names(&module.test_function_defs),
            ["test_first", "test_last"]
        );
    }

    #[test]
    fn direct_import_uses_its_own_module_bindings() {
        let (_dir, root, path) = python_file(
            "test_child.py",
            indoc! {r"
            import wrong as h
            from parent import Parent
            class Cases(Parent): pass
            class TestLocal(h.Base): pass
        "},
        );
        fs::write(
            root.join("parent.py"),
            "import right as h\nclass Parent(h.Base): pass\n",
        )
        .expect("write parent");
        fs::write(
            root.join("right.py"),
            "import unittest\nclass Base(unittest.TestCase):\n    def test_right(self): pass\n",
        )
        .expect("write right");
        fs::write(
            root.join("wrong.py"),
            "class Base:\n    def test_wrong(self): pass\n",
        )
        .expect("write wrong");
        let module = collect_file(&path, &root, &settings(), &[])
            .expect("collect")
            .expect("module");
        assert_eq!(
            function_names(&module.test_function_defs),
            ["test_right", "test_wrong"]
        );
    }

    #[test]
    fn conflicting_precedence_has_no_mro() {
        // A(X, Y) and B(Y, X) cannot both precede their bases consistently.
        assert_eq!(
            reverse_mro(vec![vec![], vec![], vec![0, 1], vec![1, 0], vec![2, 3]]),
            None
        );
    }

    #[test]
    fn c3_prefers_a_later_sibling_over_an_earlier_siblings_ancestor() {
        let (_dir, root, path) = python_file(
            "test_child.py",
            indoc! {r"
            class X: pass
            class Y:
                def test_collision(self, wrong): pass
            class Z: pass
            class A(X, Y): pass
            class B(X, Z):
                def test_collision(self, expected): pass
            class TestChild(A, B): pass
        "},
        );
        let module = collect_file(&path, &root, &settings(), &[])
            .expect("collect")
            .expect("module");
        assert_eq!(
            function_names(&module.test_function_defs),
            ["test_collision"]
        );
        assert_eq!(
            module.test_function_defs[0].parameters.args[1]
                .parameter
                .name
                .as_str(),
            "expected"
        );
    }

    #[test]
    fn diamond_prefers_leftmost_override_and_visits_shared_bases_once() {
        let mut source = String::from(
            "class Base:\n    def test_shared(self): pass\nclass Left0(Base): pass\nclass Right0(Base): pass\n",
        );
        // A recursive traversal without a visited set would follow 2^32 paths.
        for level in 1..=32 {
            let prev = level - 1;
            writeln!(source, "class Left{level}(Left{prev}, Right{prev}): pass\nclass Right{level}(Left{prev}, Right{prev}): pass").expect("write class pair");
        }
        source.push_str("class Left(Left32):\n    def test_collision(self, left): pass\nclass Right(Right32):\n    def test_collision(self, right): pass\nclass TestChild(Left, Right): pass\n");
        let (_dir, root, path) = python_file("test_child.py", &source);
        let module = collect_file(&path, &root, &settings(), &[])
            .expect("collect")
            .expect("module");
        assert_eq!(
            function_names(&module.test_function_defs),
            ["test_shared", "test_collision"]
        );
        assert_eq!(
            module.test_function_defs[1].parameters.args[1]
                .parameter
                .name
                .as_str(),
            "left"
        );
    }

    fn python_file(name: &str, source: &str) -> (tempfile::TempDir, Utf8PathBuf, Utf8PathBuf) {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let root = Utf8PathBuf::from_path_buf(temp_dir.path().to_path_buf())
            .expect("temp path should be UTF-8");
        let path = root.join(name);
        std::fs::write(&path, source).expect("write Python file");

        (temp_dir, root, path)
    }

    fn function_names(functions: &[ruff_python_ast::StmtFunctionDef]) -> Vec<&str> {
        functions
            .iter()
            .map(|function| function.name.as_str())
            .collect()
    }
}
