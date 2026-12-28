//! Static evidence about the names a module's tests report.
//!
//! Controller-side filtering reports skips for tests whose module it never
//! imports. No matching test may be lost that way, so source must establish
//! every test the module can report. Only recognized constructs count: anything
//! that might add or rename a test makes the module [`NameEvidence::Unknown`],
//! and anything that might bind an unseen fixture leaves room for parameters.

use std::collections::HashSet;

use karva_python_semantic::{KnownBinding, VisibleBindings};
use ruff_python_ast::name::Name;
use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{
    Comprehension, Decorator, ExceptHandler, Expr, ExprContext, Parameters, Stmt, StmtClassDef,
    StmtFunctionDef, StmtImport, StmtImportFrom,
};
use ruff_python_stdlib::builtins::is_python_builtin;
use ruff_python_stdlib::sys::is_known_standard_library;
use ruff_text_size::{Ranged, TextSize};

use crate::parametrize::has_unnamed_cases;
use crate::{CollectionSettings, ModuleType};

/// How much source establishes about the test names a module reports, ordered
/// so that the maximum combines a module with the configuration it inherits.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub enum NameEvidence {
    /// Every fixture in reach is visible and leaves names unchanged.
    #[default]
    Exact,

    /// Tests are known, but an unseen fixture could parametrize any of them.
    MaybeParametrized,

    /// Tests may exist or be named in ways that source does not show.
    Unknown,
}

/// How decorators visible at the definition expand one test.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StaticExpansion {
    /// One result, named after the function alone.
    Single,

    /// Parameter cases whose reported names carry no explicit ID.
    UnnamedCases,

    /// Decorators may add, rename, or replace results at runtime.
    Unknown,
}

impl StaticExpansion {
    /// Whether a decorator is a mark or parametrization applied by name.
    fn is_mark(expression: &Expr, bindings: VisibleBindings<'_>) -> bool {
        bindings.is_non_parametrize_pytest_mark(expression)
            || bindings.is_non_parametrize_karva_tag(expression)
            || bindings.is_parametrize(expression)
    }

    pub(super) fn new(function: &StmtFunctionDef, bindings: VisibleBindings<'_>) -> Self {
        let mut expansion = Self::Single;
        for decorator in &function.decorator_list {
            let expression = &decorator.expression;
            if bindings.is_non_parametrize_pytest_mark(expression)
                || bindings.is_non_parametrize_karva_tag(expression)
            {
                continue;
            }
            let Expr::Call(call) = expression else {
                return Self::Unknown;
            };
            if !bindings.is_parametrize(expression) || !has_unnamed_cases(call) {
                return Self::Unknown;
            }
            expansion = Self::UnnamedCases;
        }
        expansion
    }
}

/// Evidence gathered while walking one module's statements in source order.
#[derive(Clone, Debug, Default)]
pub struct StaticResults {
    evidence: NameEvidence,

    /// Whether this is a `conftest.py`, whose own classes are never collected.
    is_configuration: bool,

    /// Module-level functions and classes defined so far.
    definitions: HashSet<Name>,

    /// Names bound to values that cannot be a fixture or lead to one.
    trusted: HashSet<Name>,

    /// Names bound to values from code this module does not show.
    opaque: HashSet<Name>,

    /// Top-level modules trusted by name, unless the project shadows them.
    trusted_modules: HashSet<Name>,

    /// Whether a local helper could write to the module when something calls it.
    has_effectful_helper: bool,

    /// Whether importing the module can call its own helpers.
    uses_helpers: bool,

    /// Start offsets of every test recorded with its expansion.
    tests: HashSet<TextSize>,

    /// Start offsets of tests that report exactly one unparameterized result.
    single: HashSet<TextSize>,
}

impl StaticResults {
    pub(super) fn new(module_type: ModuleType) -> Self {
        Self {
            is_configuration: module_type == ModuleType::Configuration,
            ..Self::default()
        }
    }

    /// Applies the next module-level statement; callers must follow source order.
    pub(super) fn observe(
        &mut self,
        statement: &Stmt,
        bindings: VisibleBindings<'_>,
        settings: &CollectionSettings,
    ) {
        ModuleCode {
            results: self,
            bindings,
            settings,
        }
        .visit_stmt(statement);
    }

    /// Records one collected test whose body is still present.
    pub(super) fn add_test(
        &mut self,
        function: &StmtFunctionDef,
        case_count: Option<usize>,
        expansion: StaticExpansion,
    ) {
        let start = function.range().start();
        self.tests.insert(start);
        match expansion {
            StaticExpansion::Single => {
                self.single.insert(start);
            }
            StaticExpansion::UnnamedCases => {
                if case_count.is_none_or(|count| count == 0) {
                    self.mark(NameEvidence::Unknown);
                }
            }
            StaticExpansion::Unknown => self.mark(NameEvidence::Unknown),
        }
        // Generator tests report a collection error instead of a result.
        if is_generator(&function.body) {
            self.mark(NameEvidence::Unknown);
        }
    }

    pub(super) fn mark(&mut self, evidence: NameEvidence) {
        self.evidence = self.evidence.max(evidence);
    }

    /// Combines two selections of tests from the same source.
    pub(super) fn merge(&mut self, other: Self) {
        self.mark(other.evidence());
        self.tests.extend(other.tests);
        self.single.extend(other.single);
        self.trusted_modules.extend(other.trusted_modules);
    }

    pub(super) const fn evidence(&self) -> NameEvidence {
        if self.has_effectful_helper && self.uses_helpers {
            NameEvidence::Unknown
        } else {
            self.evidence
        }
    }

    pub(super) fn has_test(&self, function: &StmtFunctionDef) -> bool {
        self.tests.contains(&function.range().start())
    }

    pub(super) fn is_single(&self, function: &StmtFunctionDef) -> bool {
        self.single.contains(&function.range().start())
    }

    pub(super) fn trusted_modules(&self) -> impl Iterator<Item = &str> {
        self.trusted_modules.iter().map(Name::as_str)
    }
}

/// Classifies the code Python runs while importing a module.
///
/// Function bodies are not followed, because they run only when called. Using a
/// local function during import counts as calling it.
struct ModuleCode<'a> {
    results: &'a mut StaticResults,
    bindings: VisibleBindings<'a>,
    settings: &'a CollectionSettings<'a>,
}

impl ModuleCode<'_> {
    fn unknown(&mut self) {
        self.results.mark(NameEvidence::Unknown);
    }

    fn may_parametrize(&mut self) {
        self.results.mark(NameEvidence::MaybeParametrized);
    }

    /// Binds a name to something other than a function or class defined here.
    fn bind(&mut self, name: &Name, trusted: bool) {
        if self.is_collected_name(name) {
            self.unknown();
        }
        self.bind_module(name, trusted);
    }

    /// Binds a name to a module object, which is never itself a test.
    fn bind_module(&mut self, name: &Name, trusted: bool) {
        if self.results.definitions.contains(name) {
            self.unknown();
        }
        if trusted {
            self.results.trusted.insert(name.clone());
        } else {
            self.results.opaque.insert(name.clone());
        }
    }

    fn define(&mut self, name: &Name) {
        if self.results.trusted.contains(name)
            || self.results.opaque.contains(name)
            || !self.results.definitions.insert(name.clone())
        {
            self.unknown();
        }
    }

    /// Whether a module-level name could be a test or change which tests exist.
    fn is_collected_name(&self, name: &str) -> bool {
        let is_test = self.is_test_name(name) || self.settings.matches_class(name);
        (is_test && !self.results.is_configuration)
            || name.starts_with("pytest_")
            || matches!(name, "__test__" | "__getattr__")
    }

    /// Whether a top-level module is known to hold no project fixtures.
    fn is_trusted_module(&mut self, module: &str) -> bool {
        let trusted = matches!(module, "karva" | "pytest" | "__future__")
            || is_known_standard_library(self.settings.python_version.minor, module);
        if trusted {
            self.results.trusted_modules.insert(Name::new(module));
        }
        trusted
    }

    fn observe_import(&mut self, import: &StmtImport) {
        for alias in &import.names {
            let root = top_level_module(&alias.name);
            let name = alias
                .asname
                .as_ref()
                .map_or_else(|| Name::new(root), |name| name.id.clone());
            if is_reflective_module(root) {
                self.unknown();
            }
            let trusted = self.is_trusted_module(root);
            self.bind_module(&name, trusted);
        }
    }

    fn observe_import_from(&mut self, import: &StmtImportFrom) {
        let root = import
            .module
            .as_ref()
            .map_or("", |module| top_level_module(module));
        if import.level == 0 && is_reflective_module(root) {
            self.unknown();
        }
        let trusted = import.level == 0 && self.is_trusted_module(root);
        if !trusted {
            self.may_parametrize();
        }
        for alias in &import.names {
            // A star import can bind any name, including a test's.
            if alias.name.as_str() == "*" || is_import_effect(&alias.name) {
                self.unknown();
            }
            let name = alias.asname.as_ref().unwrap_or(&alias.name);
            self.bind(&name.id, trusted);
        }
    }

    fn observe_function(&mut self, function: &StmtFunctionDef, top_level: bool) {
        self.visit_parameters(&function.parameters);
        self.define(&function.name.id);

        let mut fixture = false;
        for decorator in &function.decorator_list {
            if self.bindings.is_fixture(&decorator.expression) {
                fixture = true;
                if !is_unparameterized_fixture(&decorator.expression) {
                    self.unknown();
                }
            } else if let Expr::Call(call) = &decorator.expression
                && StaticExpansion::is_mark(&decorator.expression, self.bindings)
            {
                self.visit_arguments(&call.arguments);
            } else if !StaticExpansion::is_mark(&decorator.expression, self.bindings) {
                self.visit_decorator(decorator);
            }
        }
        if !self.is_test_name(&function.name) {
            self.results.has_effectful_helper |= self.has_effects(&function.body);
        }
        // Tests outside the module's top level are not collected, and hooks
        // could generate more of them.
        if self.is_collected_name(&function.name)
            && !is_reporting_hook(&function.name)
            && (fixture || !top_level || !self.is_test_name(&function.name))
        {
            self.unknown();
        }
    }

    /// Accepts only classes that no runner would collect tests from.
    fn observe_class(&mut self, class: &StmtClassDef) {
        self.define(&class.name.id);
        // An unseen base could supply test methods.
        let extends_test = class.bases().iter().any(|base| {
            mentions_test(base)
                || !root_name(base).is_some_and(|root| {
                    self.is_trusted_name(root) || self.results.definitions.contains(root)
                })
        });
        let has_tests = class.body.iter().any(
            |member| matches!(member, Stmt::FunctionDef(method) if self.is_test_name(&method.name)),
        );
        if !self.results.is_configuration
            && (class.name.contains("Test") || extends_test || has_tests)
        {
            self.unknown();
        }
        for decorator in &class.decorator_list {
            self.visit_decorator(decorator);
        }
        // Python runs a class body on import, but not the methods inside it.
        let (methods, members): (Vec<_>, Vec<_>) = class
            .body
            .iter()
            .partition(|member| matches!(member, Stmt::FunctionDef(_)));
        if self.has_effects(members) {
            self.unknown();
        }
        self.results.has_effectful_helper |= self.has_effects(methods);
    }

    fn has_effects<'a>(&self, body: impl IntoIterator<Item = &'a Stmt>) -> bool {
        let mut effects = NamespaceEffects {
            test_prefix: self.settings.test_function_prefix,
            found: false,
        };
        for statement in body {
            effects.visit_stmt(statement);
        }
        effects.found
    }

    fn is_test_name(&self, name: &str) -> bool {
        name.starts_with(self.settings.test_function_prefix)
    }

    fn is_trusted_name(&self, name: &str) -> bool {
        if self.results.opaque.contains(name) || self.results.definitions.contains(name) {
            return false;
        }
        self.results.trusted.contains(name)
            || matches!(name, "__name__" | "__file__" | "__doc__")
            || is_python_builtin(name, self.settings.python_version.minor, false)
    }
}

impl<'a> Visitor<'a> for ModuleCode<'_> {
    fn visit_stmt(&mut self, statement: &'a Stmt) {
        match statement {
            Stmt::Import(import) => self.observe_import(import),
            Stmt::ImportFrom(import) => self.observe_import_from(import),
            Stmt::FunctionDef(function) => {
                self.observe_function(function, true);
            }
            Stmt::ClassDef(class) => self.observe_class(class),
            Stmt::Assign(_)
            | Stmt::AnnAssign(_)
            | Stmt::AugAssign(_)
            | Stmt::Expr(_)
            | Stmt::If(_)
            | Stmt::While(_)
            | Stmt::For(_)
            | Stmt::With(_)
            | Stmt::Try(_)
            | Stmt::Assert(_)
            | Stmt::Raise(_)
            | Stmt::Pass(_)
            | Stmt::Break(_)
            | Stmt::Continue(_) => walk_stmt(self, statement),
            _ => self.unknown(),
        }
    }

    /// Statements nested in control flow; the entry point is a single statement.
    fn visit_body(&mut self, body: &'a [Stmt]) {
        for statement in body {
            if let Stmt::FunctionDef(function) = statement {
                self.observe_function(function, false);
            } else {
                self.visit_stmt(statement);
            }
        }
    }

    fn visit_annotation(&mut self, _annotation: &'a Expr) {}

    fn visit_expr(&mut self, expression: &'a Expr) {
        match expression {
            Expr::Name(name) if name.ctx.is_load() => {
                if self.is_collected_name(&name.id) || is_namespace_function(&name.id) {
                    // Passing a test to other code can parametrize or replace it.
                    self.unknown();
                } else if self.results.definitions.contains(&name.id) {
                    self.results.uses_helpers = true;
                    self.may_parametrize();
                } else if !self.is_trusted_name(&name.id) || self.bindings.is_fixture(expression) {
                    self.may_parametrize();
                }
                return;
            }
            Expr::Name(name) if name.ctx == ExprContext::Store => {
                self.bind(&name.id, true);
                return;
            }
            Expr::Name(_) | Expr::Await(_) | Expr::Yield(_) | Expr::YieldFrom(_) => self.unknown(),
            Expr::Attribute(attribute) => {
                // Writing to `pytest` or `karva` can change what every mark does.
                let replaces_mark = !attribute.ctx.is_load()
                    && self
                        .bindings
                        .binding_for(&attribute.value)
                        .is_some_and(|binding| binding != KnownBinding::Unknown);
                if is_import_effect(&attribute.attr) || replaces_mark {
                    self.unknown();
                } else if self.bindings.is_fixture(expression) {
                    self.may_parametrize();
                }
            }
            Expr::Lambda(lambda) => {
                if let Some(parameters) = &lambda.parameters {
                    for parameter in parameters {
                        self.results.trusted.insert(parameter.name().id.clone());
                    }
                }
            }
            _ => {}
        }
        // Comprehension targets are read before the visitor reaches them.
        for comprehension in comprehensions(expression) {
            self.visit_expr(&comprehension.target);
        }
        walk_expr(self, expression);
    }

    fn visit_except_handler(&mut self, handler: &'a ExceptHandler) {
        let ExceptHandler::ExceptHandler(clause) = handler;
        if let Some(name) = &clause.name {
            self.bind(&name.id, true);
        }
        if let Some(kind) = &clause.type_ {
            self.visit_expr(kind);
        }
        self.visit_body(&clause.body);
    }

    fn visit_parameters(&mut self, parameters: &'a Parameters) {
        for parameter in parameters.iter_non_variadic_params() {
            if let Some(default) = &parameter.default {
                self.visit_expr(default);
            }
        }
    }

    fn visit_decorator(&mut self, decorator: &'a Decorator) {
        self.visit_expr(&decorator.expression);
    }
}

/// Finds code that could write to its own module or reach the tests in it.
struct NamespaceEffects<'a> {
    test_prefix: &'a str,
    found: bool,
}

impl<'a> Visitor<'a> for NamespaceEffects<'_> {
    fn visit_stmt(&mut self, statement: &'a Stmt) {
        self.found |= matches!(statement, Stmt::Global(_));
        walk_stmt(self, statement);
    }

    fn visit_expr(&mut self, expression: &'a Expr) {
        self.found |= match expression {
            Expr::Name(name) => {
                is_namespace_function(&name.id)
                    || (name.ctx.is_load() && name.id.starts_with(self.test_prefix))
            }
            Expr::Attribute(attribute) => is_import_effect(&attribute.attr),
            _ => false,
        };
        walk_expr(self, expression);
    }
}

/// Recognizes names that replace a whole module's results or expose its namespace.
fn is_import_effect(name: &str) -> bool {
    is_module_skip(name) || is_namespace_attribute(name)
}

fn is_module_skip(name: &str) -> bool {
    matches!(
        name,
        "skip" | "importorskip" | "Skipped" | "SkipError" | "SkipTest"
    )
}

fn is_namespace_function(name: &str) -> bool {
    is_module_skip(name)
        || matches!(
            name,
            "__import__" | "delattr" | "eval" | "exec" | "globals" | "locals" | "setattr" | "vars"
        )
}

fn is_namespace_attribute(name: &str) -> bool {
    matches!(
        name,
        "__dict__" | "__globals__" | "__setattr__" | "_getframe" | "currentframe" | "modules"
    )
}

/// Standard modules whose purpose is to inspect or rewrite live namespaces.
fn is_reflective_module(module: &str) -> bool {
    matches!(module, "builtins" | "ctypes" | "gc" | "runpy")
}

/// Hooks that only affect options and reporting, never the collected tests.
fn is_reporting_hook(name: &str) -> bool {
    matches!(
        name,
        "pytest_addoption"
            | "pytest_report_header"
            | "pytest_sessionfinish"
            | "pytest_terminal_summary"
            | "pytest_unconfigure"
    )
}

/// Whether a known fixture decorator is limited to options that keep one value.
fn is_unparameterized_fixture(decorator: &Expr) -> bool {
    let Expr::Call(call) = decorator else {
        return true;
    };
    call.arguments.args.is_empty()
        && call.arguments.keywords.iter().all(|keyword| {
            keyword.arg.as_ref().is_some_and(|name| {
                matches!(name.as_str(), "auto_use" | "autouse" | "name" | "scope")
            })
        })
}

fn comprehensions(expression: &Expr) -> &[Comprehension] {
    match expression {
        Expr::ListComp(comp) => &comp.generators,
        Expr::SetComp(comp) => &comp.generators,
        Expr::DictComp(comp) => &comp.generators,
        Expr::Generator(comp) => &comp.generators,
        _ => &[],
    }
}

fn root_name(expression: &Expr) -> Option<&Name> {
    match expression {
        Expr::Name(name) => Some(&name.id),
        Expr::Attribute(attribute) => root_name(&attribute.value),
        Expr::Subscript(subscript) => root_name(&subscript.value),
        _ => None,
    }
}

/// Whether a base class name refers to a test case, such as `unittest.TestCase`.
fn mentions_test(base: &Expr) -> bool {
    let name = match base {
        Expr::Name(name) => name.id.as_str(),
        Expr::Attribute(attribute) => attribute.attr.as_str(),
        _ => return false,
    };
    name.contains("Test")
}

fn top_level_module(module: &str) -> &str {
    module.split('.').next().unwrap_or_default()
}

fn is_generator(body: &[Stmt]) -> bool {
    struct YieldVisitor(bool);

    impl<'a> Visitor<'a> for YieldVisitor {
        fn visit_stmt(&mut self, statement: &'a Stmt) {
            if !matches!(statement, Stmt::FunctionDef(_) | Stmt::ClassDef(_)) {
                walk_stmt(self, statement);
            }
        }

        fn visit_expr(&mut self, expression: &'a Expr) {
            self.0 |= matches!(expression, Expr::Yield(_) | Expr::YieldFrom(_));
            if !self.0 {
                walk_expr(self, expression);
            }
        }
    }

    let mut visitor = YieldVisitor(false);
    visitor.visit_body(body);
    visitor.0
}
