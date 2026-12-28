//! Static resolution of Karva and pytest decorator bindings.

use std::collections::HashMap;

use ruff_python_ast::{Expr, Stmt, StmtFunctionDef};
use ruff_text_size::{Ranged, TextSize};

/// A known binding introduced by a Python import.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KnownBinding {
    /// The `sys` module.
    Sys,

    /// The `six` compatibility module.
    Six,

    /// The `karva` module.
    Karva,

    /// The `pytest` module.
    Pytest,

    /// The `karva.tags` namespace.
    KarvaTags,

    /// The `pytest.mark` namespace.
    PytestMark,

    /// The `typing` module.
    Typing,

    /// The `collections` module.
    Collections,

    /// The `collections.abc` module.
    CollectionsAbc,

    /// The `Iterator` type from `typing` or `collections.abc`.
    Iterator,

    /// The `Generator` type from `typing` or `collections.abc`.
    Generator,

    /// The `AsyncIterator` type from `typing` or `collections.abc`.
    AsyncIterator,

    /// The `AsyncGenerator` type from `typing` or `collections.abc`.
    AsyncGenerator,

    /// The `fixture` decorator.
    Fixture,

    /// The `parametrize` decorator.
    Parametrize,

    /// The `use_fixtures` or `usefixtures` decorator.
    UseFixtures,

    /// A binding that shadows a known name but has no statically known value.
    Unknown,
}

/// History of the module-level names that can identify Karva and pytest decorators.
///
/// Statements are applied once, in source order. [`Self::before`] then answers for
/// any position without replaying the module.
#[derive(Clone, Debug)]
pub struct DecoratorBindings {
    names: HashMap<String, BindingHistory>,

    /// Start of the statement being applied, or `None` for predefined names.
    position: Option<TextSize>,

    /// Start of the first statement that writes `karva.tags.parametrize`.
    /// Namespace aliases share attribute writes.
    karva_parametrize_rebound: Option<TextSize>,

    /// Start of the first statement that writes an attribute of `pytest.mark`.
    pytest_mark_rebound: Option<TextSize>,
}

/// Values taken by one name, in source order.
#[derive(Clone, Debug)]
struct BindingHistory {
    latest: BindingChange,

    /// Superseded values; empty, and so unallocated, for names bound only once.
    earlier: Vec<BindingChange>,
}

#[derive(Clone, Copy, Debug)]
struct BindingChange {
    /// Start of the binding statement, or `None` for predefined names.
    position: Option<TextSize>,
    binding: KnownBinding,
}

impl BindingHistory {
    const fn new(change: BindingChange) -> Self {
        Self {
            latest: change,
            earlier: Vec::new(),
        }
    }

    fn record(&mut self, change: BindingChange) {
        if self.latest.binding != change.binding {
            self.earlier.push(self.latest);
            self.latest = change;
        }
    }
}

/// Decorator bindings visible at one position in a module.
#[derive(Clone, Copy, Debug)]
pub struct VisibleBindings<'a> {
    bindings: &'a DecoratorBindings,

    /// Statements starting here or later are not visible; `None` hides nothing.
    limit: Option<TextSize>,
}

impl Default for DecoratorBindings {
    fn default() -> Self {
        let mut bindings = Self {
            names: HashMap::new(),
            position: None,
            karva_parametrize_rebound: None,
            pytest_mark_rebound: None,
        };
        // Keep the historical shorthand accepted by collection. Imports and
        // assignments can explicitly replace these fallback names.
        bindings.set("fixture", KnownBinding::Fixture);
        bindings.set("parametrize", KnownBinding::Parametrize);
        bindings
    }
}

impl DecoratorBindings {
    /// Returns permissive bindings used by the legacy syntax-only collector.
    ///
    /// Editor analysis starts with [`Default::default`] so an unimported
    /// module-shaped decorator is not mistaken for a real imported binding.
    pub fn legacy() -> Self {
        let mut bindings = Self::default();
        bindings.set("karva", KnownBinding::Karva);
        bindings.set("pytest", KnownBinding::Pytest);
        bindings
    }

    /// Returns bindings after evaluating the supplied module statements in order.
    pub fn from_statements(statements: &[Stmt]) -> Self {
        let mut bindings = Self::default();
        for statement in statements {
            bindings.update(statement);
        }
        bindings
    }

    /// Returns the bindings visible to a statement starting at `offset`.
    pub const fn before(&self, offset: TextSize) -> VisibleBindings<'_> {
        VisibleBindings {
            bindings: self,
            limit: Some(offset),
        }
    }

    /// Returns the bindings left by every statement applied so far.
    pub const fn latest(&self) -> VisibleBindings<'_> {
        VisibleBindings {
            bindings: self,
            limit: None,
        }
    }

    /// Applies the next module-level statement; callers must follow source order.
    pub fn update(&mut self, statement: &Stmt) {
        self.position = Some(statement.range().start());
        match statement {
            Stmt::Import(import) => {
                for alias in &import.names {
                    let name = alias.asname.as_ref().map_or_else(
                        || alias.name.as_str().split('.').next().unwrap_or_default(),
                        ruff_python_ast::Identifier::as_str,
                    );
                    let binding = alias.asname.as_ref().map_or_else(
                        || known_module(alias.name.as_str().split('.').next().unwrap_or_default()),
                        |_| known_module(alias.name.as_str()),
                    );
                    self.set(name, binding.unwrap_or(KnownBinding::Unknown));
                }
            }
            Stmt::ImportFrom(import) => {
                let module = import
                    .module
                    .as_ref()
                    .map(ruff_python_ast::Identifier::as_str);
                for alias in &import.names {
                    if alias.name.as_str() == "*" {
                        self.invalidate_known_bindings();
                        continue;
                    }
                    let name = alias
                        .asname
                        .as_ref()
                        .map_or(alias.name.as_str(), ruff_python_ast::Identifier::as_str);
                    let binding = (import.level == 0)
                        .then_some(module)
                        .flatten()
                        .and_then(|module| match (module, alias.name.as_str()) {
                            ("karva.tags", "parametrize")
                                if self.karva_parametrize_rebound.is_some() =>
                            {
                                None
                            }
                            ("pytest.mark", "parametrize")
                                if self.pytest_mark_rebound.is_some() =>
                            {
                                None
                            }
                            _ => known_from_import(module, alias.name.as_str()),
                        })
                        .unwrap_or(KnownBinding::Unknown);
                    self.set(name, binding);
                }
            }
            Stmt::Assign(assign) => {
                for target in &assign.targets {
                    self.bind_target(target);
                }
            }
            Stmt::AnnAssign(assign) if assign.value.is_some() => self.bind_target(&assign.target),
            Stmt::AugAssign(assign) => self.bind_target(&assign.target),
            Stmt::Delete(delete) => {
                for target in &delete.targets {
                    self.bind_target(target);
                }
            }
            Stmt::For(statement) => {
                self.bind_target(&statement.target);
                self.invalidate_statements(&statement.body);
                self.invalidate_statements(&statement.orelse);
            }
            Stmt::With(statement) => {
                for item in &statement.items {
                    if let Some(target) = &item.optional_vars {
                        self.bind_target(target);
                    }
                }
                self.invalidate_statements(&statement.body);
            }
            Stmt::While(statement) => {
                self.invalidate_statements(&statement.body);
                self.invalidate_statements(&statement.orelse);
            }
            Stmt::If(statement) => {
                self.invalidate_statements(&statement.body);
                for clause in &statement.elif_else_clauses {
                    self.invalidate_statements(&clause.body);
                }
            }
            Stmt::Try(statement) => {
                self.invalidate_statements(&statement.body);
                for handler in &statement.handlers {
                    self.invalidate_handler(handler);
                }
                self.invalidate_statements(&statement.orelse);
                self.invalidate_statements(&statement.finalbody);
            }
            Stmt::Match(statement) => {
                self.invalidate_known_bindings();
                for case in &statement.cases {
                    self.invalidate_statements(&case.body);
                }
            }
            Stmt::FunctionDef(function) => self.set(&function.name, KnownBinding::Unknown),
            Stmt::ClassDef(class) => self.set(&class.name, KnownBinding::Unknown),
            Stmt::Expr(statement) => {
                if let Expr::Named(named) = statement.value.as_ref() {
                    self.bind_target(&named.target);
                }
            }
            _ => {}
        }
    }

    fn set(&mut self, name: &str, binding: KnownBinding) {
        let change = BindingChange {
            position: self.position,
            binding,
        };
        if let Some(history) = self.names.get_mut(name) {
            history.record(change);
        } else {
            self.names
                .insert(name.to_owned(), BindingHistory::new(change));
        }
    }

    fn bind_target(&mut self, target: &Expr) {
        match target {
            Expr::Name(name) => self.set(&name.id, KnownBinding::Unknown),
            Expr::Attribute(attribute) => match self.latest().binding_for(&attribute.value) {
                Some(module @ (KnownBinding::Sys | KnownBinding::Six)) => {
                    for history in self.names.values_mut() {
                        if history.latest.binding == module {
                            history.record(BindingChange {
                                position: self.position,
                                binding: KnownBinding::Unknown,
                            });
                        }
                    }
                }
                Some(KnownBinding::KarvaTags) if attribute.attr.as_str() == "parametrize" => {
                    self.karva_parametrize_rebound =
                        self.karva_parametrize_rebound.or(self.position);
                }
                Some(KnownBinding::PytestMark) => {
                    self.pytest_mark_rebound = self.pytest_mark_rebound.or(self.position);
                }
                _ => {}
            },
            Expr::List(list) => {
                for element in &list.elts {
                    self.bind_target(element);
                }
            }
            Expr::Tuple(tuple) => {
                for element in &tuple.elts {
                    self.bind_target(element);
                }
            }
            Expr::Starred(starred) => self.bind_target(starred.value.as_ref()),
            _ => {}
        }
    }

    fn invalidate_statements(&mut self, statements: &[Stmt]) {
        for statement in statements {
            self.invalidate_statement(statement);
        }
    }

    fn invalidate_statement(&mut self, statement: &Stmt) {
        match statement {
            Stmt::Import(import) => {
                for alias in &import.names {
                    let name = alias.asname.as_ref().map_or_else(
                        || alias.name.as_str().split('.').next().unwrap_or_default(),
                        ruff_python_ast::Identifier::as_str,
                    );
                    self.set(name, KnownBinding::Unknown);
                }
            }
            Stmt::ImportFrom(import) => {
                for alias in &import.names {
                    if alias.name.as_str() == "*" {
                        self.invalidate_known_bindings();
                        continue;
                    }
                    let name = alias
                        .asname
                        .as_ref()
                        .map_or(alias.name.as_str(), ruff_python_ast::Identifier::as_str);
                    self.set(name, KnownBinding::Unknown);
                }
            }
            Stmt::Assign(assign) => {
                for target in &assign.targets {
                    self.bind_target(target);
                }
            }
            Stmt::AnnAssign(assign) if assign.value.is_some() => self.bind_target(&assign.target),
            Stmt::AugAssign(assign) => self.bind_target(&assign.target),
            Stmt::Delete(delete) => {
                for target in &delete.targets {
                    self.bind_target(target);
                }
            }
            Stmt::For(statement) => {
                self.bind_target(&statement.target);
                self.invalidate_statements(&statement.body);
                self.invalidate_statements(&statement.orelse);
            }
            Stmt::While(statement) => {
                self.invalidate_statements(&statement.body);
                self.invalidate_statements(&statement.orelse);
            }
            Stmt::If(statement) => {
                self.invalidate_statements(&statement.body);
                for clause in &statement.elif_else_clauses {
                    self.invalidate_statements(&clause.body);
                }
            }
            Stmt::With(statement) => {
                for item in &statement.items {
                    if let Some(target) = &item.optional_vars {
                        self.bind_target(target);
                    }
                }
                self.invalidate_statements(&statement.body);
            }
            Stmt::Try(statement) => {
                self.invalidate_statements(&statement.body);
                for handler in &statement.handlers {
                    self.invalidate_handler(handler);
                }
                self.invalidate_statements(&statement.orelse);
                self.invalidate_statements(&statement.finalbody);
            }
            Stmt::Match(statement) => {
                self.invalidate_known_bindings();
                for case in &statement.cases {
                    self.invalidate_statements(&case.body);
                }
            }
            Stmt::FunctionDef(function) => self.set(&function.name, KnownBinding::Unknown),
            Stmt::ClassDef(class) => self.set(&class.name, KnownBinding::Unknown),
            Stmt::Expr(statement) => {
                if let Expr::Named(named) = statement.value.as_ref() {
                    self.bind_target(&named.target);
                }
            }
            _ => {}
        }
    }

    fn invalidate_handler(&mut self, handler: &ruff_python_ast::ExceptHandler) {
        let ruff_python_ast::ExceptHandler::ExceptHandler(handler) = handler;
        if let Some(name) = &handler.name {
            self.set(name, KnownBinding::Unknown);
        }
        self.invalidate_statements(&handler.body);
    }

    fn invalidate_known_bindings(&mut self) {
        let change = BindingChange {
            position: self.position,
            binding: KnownBinding::Unknown,
        };
        for history in self.names.values_mut() {
            history.record(change);
        }
    }
}

impl VisibleBindings<'_> {
    /// Returns the statically known binding for `name`, including an explicit
    /// [`KnownBinding::Unknown`] shadowing a built-in shorthand.
    pub fn get(self, name: &str) -> Option<KnownBinding> {
        let history = self.bindings.names.get(name)?;
        if self.sees(history.latest.position) {
            return Some(history.latest.binding);
        }
        let visible = history
            .earlier
            .partition_point(|change| self.sees(change.position));
        history.earlier[..visible]
            .last()
            .map(|change| change.binding)
    }

    /// Returns the known binding represented by a possibly qualified expression.
    pub fn binding_for(self, expression: &Expr) -> Option<KnownBinding> {
        match expression {
            Expr::Name(name) => self.get(name.id.as_str()),
            Expr::Attribute(attribute) => {
                let namespace = self.binding_for(attribute.value.as_ref())?;
                match (namespace, attribute.attr.as_str()) {
                    (KnownBinding::Karva, "tags") => Some(KnownBinding::KarvaTags),
                    (KnownBinding::Pytest, "mark") => Some(KnownBinding::PytestMark),
                    (KnownBinding::Collections, "abc") => Some(KnownBinding::CollectionsAbc),
                    (KnownBinding::Typing, "Iterator") => Some(KnownBinding::Iterator),
                    (KnownBinding::Typing, "Generator") => Some(KnownBinding::Generator),
                    (KnownBinding::Typing, "AsyncIterator") => Some(KnownBinding::AsyncIterator),
                    (KnownBinding::Typing, "AsyncGenerator") => Some(KnownBinding::AsyncGenerator),
                    (KnownBinding::CollectionsAbc, "Iterator") => Some(KnownBinding::Iterator),
                    (KnownBinding::CollectionsAbc, "Generator") => Some(KnownBinding::Generator),
                    (KnownBinding::CollectionsAbc, "AsyncIterator") => {
                        Some(KnownBinding::AsyncIterator)
                    }
                    (KnownBinding::CollectionsAbc, "AsyncGenerator") => {
                        Some(KnownBinding::AsyncGenerator)
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// Returns whether an expression is a known fixture decorator.
    pub fn is_fixture(self, expression: &Expr) -> bool {
        self.is_decorator(expression, KnownBinding::Fixture)
    }

    /// Returns whether an expression is a known parametrization decorator.
    pub fn is_parametrize(self, expression: &Expr) -> bool {
        self.is_decorator(expression, KnownBinding::Parametrize)
    }

    /// Recognizes direct pytest marks that cannot add parameter cases.
    pub fn is_non_parametrize_pytest_mark(self, expression: &Expr) -> bool {
        !self.rebound(self.bindings.pytest_mark_rebound)
            && self.is_plain_mark(expression, KnownBinding::PytestMark)
    }

    /// Recognizes direct `karva.tags` attributes that cannot add parameter cases.
    pub fn is_non_parametrize_karva_tag(self, expression: &Expr) -> bool {
        self.is_plain_mark(expression, KnownBinding::KarvaTags)
    }

    fn is_plain_mark(self, expression: &Expr, namespace: KnownBinding) -> bool {
        let mark = if let Expr::Call(call) = expression {
            // A mark called with one callable and no keywords returns that callable.
            let args = &call.arguments.args;
            let explicit_keyword = call.arguments.keywords.iter().any(|kw| kw.arg.is_some());
            if !explicit_keyword
                && (args.len() == 1 || args.iter().any(|arg| matches!(arg, Expr::Starred(_))))
            {
                return false;
            }
            call.func.as_ref()
        } else {
            expression
        };
        matches!(mark, Expr::Attribute(attribute)
            if self.binding_for(&attribute.value) == Some(namespace)
                && attribute.attr.as_str() != "parametrize"
                && !attribute.attr.as_str().starts_with('_'))
    }

    /// Returns whether an expression is a known `usefixtures` decorator.
    pub fn is_use_fixtures(self, expression: &Expr) -> bool {
        self.is_decorator(expression, KnownBinding::UseFixtures)
    }

    fn is_decorator(self, expression: &Expr, expected: KnownBinding) -> bool {
        let expression = match expression {
            Expr::Call(call) => call.func.as_ref(),
            expression => expression,
        };
        if let Expr::Name(name) = expression {
            return self.get(name.id.as_str()) == Some(expected);
        }
        let Expr::Attribute(attribute) = expression else {
            return false;
        };
        let Some(binding) = self.binding_for(attribute.value.as_ref()) else {
            return false;
        };
        if attribute.attr.as_str() == "parametrize" {
            return expected == KnownBinding::Parametrize
                && match binding {
                    KnownBinding::KarvaTags => {
                        !self.rebound(self.bindings.karva_parametrize_rebound)
                    }
                    KnownBinding::PytestMark => !self.rebound(self.bindings.pytest_mark_rebound),
                    _ => false,
                };
        }
        matches!(
            (binding, attribute.attr.as_str(), expected),
            (
                KnownBinding::Karva | KnownBinding::Pytest,
                "fixture",
                KnownBinding::Fixture
            ) | (
                KnownBinding::KarvaTags,
                "use_fixtures",
                KnownBinding::UseFixtures
            ) | (
                KnownBinding::PytestMark,
                "usefixtures",
                KnownBinding::UseFixtures
            )
        )
    }

    /// Predefined names have no position and are visible everywhere.
    fn sees(self, position: Option<TextSize>) -> bool {
        self.limit.is_none_or(|limit| position < Some(limit))
    }

    /// Whether a namespace write recorded at `position` happened and is visible.
    fn rebound(self, position: Option<TextSize>) -> bool {
        position.is_some() && self.sees(position)
    }
}

fn known_module(module: &str) -> Option<KnownBinding> {
    match module {
        "karva" => Some(KnownBinding::Karva),
        "pytest" => Some(KnownBinding::Pytest),
        "karva.tags" => Some(KnownBinding::KarvaTags),
        "pytest.mark" => Some(KnownBinding::PytestMark),
        "sys" => Some(KnownBinding::Sys),
        "six" => Some(KnownBinding::Six),
        "typing" => Some(KnownBinding::Typing),
        "collections" => Some(KnownBinding::Collections),
        "collections.abc" => Some(KnownBinding::CollectionsAbc),
        _ => None,
    }
}

fn known_from_import(module: &str, name: &str) -> Option<KnownBinding> {
    match (module, name) {
        ("karva" | "karva._karva" | "pytest", "fixture") => Some(KnownBinding::Fixture),
        ("karva.tags" | "pytest.mark", "parametrize") => Some(KnownBinding::Parametrize),
        ("karva.tags", "use_fixtures") | ("pytest.mark", "usefixtures") => {
            Some(KnownBinding::UseFixtures)
        }
        ("karva", "tags") => Some(KnownBinding::KarvaTags),
        ("pytest", "mark") => Some(KnownBinding::PytestMark),
        ("typing" | "collections.abc", "Iterator") => Some(KnownBinding::Iterator),
        ("typing" | "collections.abc", "Generator") => Some(KnownBinding::Generator),
        ("typing" | "collections.abc", "AsyncIterator") => Some(KnownBinding::AsyncIterator),
        ("typing" | "collections.abc", "AsyncGenerator") => Some(KnownBinding::AsyncGenerator),
        _ => None,
    }
}

/// Returns whether a function has a known fixture decorator under `bindings`.
pub fn is_fixture_function_with_bindings(
    function: &StmtFunctionDef,
    bindings: VisibleBindings<'_>,
) -> bool {
    function
        .decorator_list
        .iter()
        .any(|decorator| bindings.is_fixture(&decorator.expression))
}

#[cfg(test)]
mod tests {
    use indoc::indoc;

    use ruff_python_ast::{Stmt, StmtFunctionDef};
    use ruff_python_parser::{Mode, ParseOptions, parse_unchecked};

    use super::*;

    fn module(source: &str) -> Vec<Stmt> {
        parse_unchecked(source, ParseOptions::from(Mode::Module))
            .try_into_module()
            .expect("source should parse")
            .into_suite()
    }

    fn function(statements: &[Stmt], index: usize) -> &StmtFunctionDef {
        let Stmt::FunctionDef(function) = &statements[index] else {
            panic!("expected function definition")
        };
        function
    }

    #[test]
    fn resolves_fixture_aliases_and_rejects_unrelated_attributes() {
        let statements = module(indoc! {r"
            from karva import fixture as resource

            @resource
            def first(): pass

            @other.fixture
            def second(): pass
        "});
        let history = DecoratorBindings::from_statements(&statements);
        let bindings = history.before(function(&statements, 1).range.start());
        assert!(is_fixture_function_with_bindings(
            function(&statements, 1),
            bindings
        ));
        let bindings = history.before(function(&statements, 2).range.start());
        assert!(!is_fixture_function_with_bindings(
            function(&statements, 2),
            bindings
        ));
    }

    #[test]
    fn rebinding_shadows_imported_fixture() {
        let statements = module(indoc! {r"
            from karva import fixture as resource

            @resource
            def first(): pass

            resource = custom

            @resource
            def second(): pass
        "});
        let history = DecoratorBindings::from_statements(&statements);
        let bindings = history.before(function(&statements, 1).range.start());
        assert!(is_fixture_function_with_bindings(
            function(&statements, 1),
            bindings
        ));
        let bindings = history.before(function(&statements, 3).range.start());
        assert!(!is_fixture_function_with_bindings(
            function(&statements, 3),
            bindings
        ));
    }

    #[test]
    fn resolves_pytest_namespace_aliases() {
        let statements = module(indoc! {r"
            import pytest as pt
            from pytest.mark import parametrize as cases

            @pt.fixture
            def first(): pass

            @cases('value', [1])
            def test_example(value): pass
        "});
        let history = DecoratorBindings::from_statements(&statements);
        let bindings = history.before(function(&statements, 2).range.start());
        assert!(bindings.is_fixture(&function(&statements, 2).decorator_list[0].expression));
        let test = function(&statements, 3);
        let bindings = history.before(test.range.start());
        assert!(bindings.is_parametrize(&test.decorator_list[0].expression));
    }

    #[test]
    fn dotted_import_without_alias_binds_the_root_module() {
        let statements = module(indoc! {r"
            import karva.tags

            @karva.tags.parametrize('value', [1])
            def test_example(value): pass
        "});
        let history = DecoratorBindings::from_statements(&statements);
        let test = function(&statements, 1);
        let bindings = history.before(test.range.start());
        assert!(bindings.is_parametrize(&test.decorator_list[0].expression));
    }

    #[test]
    fn control_flow_rebinding_is_unknown_and_relative_imports_are_unrelated() {
        let statements = module(indoc! {r"
            from karva import fixture as resource

            if condition:
                resource = custom

            @resource
            def after_if(): pass

            try:
                resource = custom
            except Exception:
                pass

            @resource
            def after_try(): pass

            from .karva import fixture as relative
            @relative
            def relative_fixture(): pass
        "});
        let history = DecoratorBindings::from_statements(&statements);
        let after_if = function(&statements, 2);
        let bindings = history.before(after_if.range.start());
        assert!(!is_fixture_function_with_bindings(after_if, bindings));
        let after_try = function(&statements, 4);
        let bindings = history.before(after_try.range.start());
        assert!(!is_fixture_function_with_bindings(after_try, bindings));
        let relative_fixture = function(&statements, 6);
        let bindings = history.before(relative_fixture.range.start());
        assert!(!is_fixture_function_with_bindings(
            relative_fixture,
            bindings
        ));
    }

    #[test]
    fn while_else_rebinding_shadows_known_fixture() {
        let statements = module(indoc! {r"
            from karva import fixture

            while condition:
                pass
            else:
                fixture = custom

            @fixture
            def after_while(): pass
        "});
        let history = DecoratorBindings::from_statements(&statements);
        let after_while = function(&statements, 2);
        let bindings = history.before(after_while.range.start());
        assert!(!is_fixture_function_with_bindings(after_while, bindings));
    }

    #[test]
    fn wildcard_and_named_rebindings_shadow_fixture_but_annotations_do_not() {
        let statements = module(indoc! {r"
            from karva import fixture

            fixture: object
            @fixture
            def annotated(): pass

            (fixture := custom)
            @fixture
            def named(): pass

            from custom import *
            @fixture
            def wildcard(): pass
        "});
        let history = DecoratorBindings::from_statements(&statements);
        let annotated = function(&statements, 2);
        let bindings = history.before(annotated.range.start());
        assert!(is_fixture_function_with_bindings(annotated, bindings));
        let named = function(&statements, 4);
        let bindings = history.before(named.range.start());
        assert!(!is_fixture_function_with_bindings(named, bindings));
        let wildcard = function(&statements, 6);
        let bindings = history.before(wildcard.range.start());
        assert!(!is_fixture_function_with_bindings(wildcard, bindings));
    }

    #[test]
    fn match_captures_shadow_known_names() {
        let statements = module(indoc! {r"
            from karva import fixture

            match value:
                case fixture: pass

            @fixture
            def after_match(): pass
        "});
        let history = DecoratorBindings::from_statements(&statements);
        let after_match = function(&statements, 2);
        let bindings = history.before(after_match.range.start());
        assert!(!is_fixture_function_with_bindings(after_match, bindings));
    }

    #[test]
    fn framework_namespaces_do_not_cross_match() {
        let statements = module(indoc! {r"
            import karva
            import pytest

            @karva.tags.use_fixtures('db')
            def karva_test(): pass

            @pytest.mark.use_fixtures('db')
            def pytest_test(): pass
        "});
        let history = DecoratorBindings::from_statements(&statements);
        let karva_test = function(&statements, 2);
        let pytest_test = function(&statements, 3);
        let bindings = history.before(karva_test.range.start());
        assert!(bindings.is_use_fixtures(&karva_test.decorator_list[0].expression));
        let bindings = history.before(pytest_test.range.start());
        assert!(!bindings.is_use_fixtures(&pytest_test.decorator_list[0].expression));
    }

    /// Replays the visible statements for every offset and compares all answers.
    #[test]
    fn single_pass_matches_replaying_the_module_at_every_offset() {
        let source = indoc! {r"
            @fixture
            def predefined(): pass

            import karva, pytest as pt
            import karva.tags as kt
            from karva import fixture as resource, tags
            from pytest import mark
            from pytest.mark import parametrize as cases
            from typing import Generator

            @resource
            def fixture():
                import pytest
                resource = pytest.fixture

            class Test:
                @pt.fixture
                def cases(self): pass

            if flag:
                import pytest
            elif other:
                kt = custom
            try:
                from karva import fixture
            except ImportError as error:
                pt = None
            finally:
                karva: object = custom
            import karva, pytest, pytest as pt
            from karva import fixture as resource

            karva.tags.parametrize = tags.parametrize = custom
            from karva.tags import parametrize, use_fixtures
            with manager() as (resource, [first, *rest]):
                from pytest import fixture
            mark = pt.mark
            from pytest import mark
            mark.custom = value
            from pytest.mark import parametrize, usefixtures
            for tags in values: pass
            while flag:
                from custom import *
            else:
                pt = custom
            from karva import fixture, tags
            match value:
                case fixture: pass
            from karva import fixture; fixture = fixture; from pytest import fixture
            del fixture, pt
            from pytest import *
            import pytest as pt
            (pt := custom)
            late += 1

            @late
            def last(): pass
        "};
        let statements = module(source);
        let end = TextSize::of(source).to_u32() + 1;

        assert_matches_replay(source, &statements, (0..=end).map(TextSize::from));
    }

    /// Editors analyze half-typed code, so cut generated modules at arbitrary characters.
    #[test]
    fn single_pass_matches_replaying_generated_half_typed_modules() {
        const FRAGMENTS: &[&str] = &[
            "import karva, pytest as pt",
            "from karva import fixture, tags",
            "from pytest import mark, fixture as café",
            "from pytest.mark import parametrize, usefixtures",
            "from karva.tags import parametrize, use_fixtures",
            "from custom import *",
            "from pytest import (fixture,",
            "fixture = café = custom",
            "import karva.tags as kt; kt.parametrize = custom",
            "import pytest as pt; pt.mark.custom = 'é😀'",
            "mark = (tags, [pt",
            "del fixture, tags",
            "if flag:\n    import pytest as pt\nelse:\n    kt = 1",
            "try:\n    from karva import tags\nexcept Error as mark:\n  café = 1",
            "while flag: pass\nelse:\n    pt = custom",
            "with manager() as (karva, *kt):\n    from custom import *",
            "match value:\n    case fixture: pass",
            "@pt.fixture(name='é\ndef fixture(",
            "@\n@mark.parametrize('a', [\ndef tags(a): pass",
            "    def café(): pass",
            "'''é",
            "class mark:\n    @",
            ";",
        ];

        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        let mut next = |bound: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            usize::try_from(state >> 33).expect("31 bits fit in usize") % bound
        };

        for _ in 0..100 {
            let newline = ["\n", "\r\n"][next(2)];
            let mut source = (0..16)
                .map(|_| FRAGMENTS[next(FRAGMENTS.len())].replace('\n', newline) + newline)
                .collect::<String>();
            let cut = source.floor_char_boundary(next(source.len()));
            let line_end = source[cut..]
                .find(newline)
                .map_or(source.len(), |length| cut + length);
            source.replace_range(cut..line_end, "");
            let statements = module(&source);
            let offsets = statements
                .iter()
                .flat_map(|statement| [statement.start(), statement.end()]);

            assert_matches_replay(&source, &statements, offsets);
        }
    }

    /// Compares one pass with replaying only the statements that start before each offset.
    fn assert_matches_replay(
        source: &str,
        statements: &[Stmt],
        offsets: impl IntoIterator<Item = TextSize>,
    ) {
        let expressions = [
            "fixture",
            "café",
            "resource()",
            "pt.fixture",
            "karva.fixture",
            "cases('value', [1])",
            "parametrize('value', [1])",
            "karva.tags.parametrize('value', [1])",
            "tags.parametrize('value', [1])",
            "kt.use_fixtures('db')",
            "use_fixtures('db')",
            "usefixtures('db')",
            "pt.mark.parametrize('value', [1])",
            "pt.mark.usefixtures('db')",
            "mark.usefixtures('db')",
            "mark.slow",
            "Generator",
        ]
        .map(|expression| {
            let Some(Stmt::Expr(statement)) = module(expression).pop() else {
                panic!("expected an expression statement")
            };
            *statement.value
        });
        let single_pass = DecoratorBindings::from_statements(statements);

        for offset in offsets {
            let visible = statements
                .iter()
                .filter(|statement| statement.start() < offset)
                .cloned()
                .collect::<Vec<_>>();
            let replayed = DecoratorBindings::from_statements(&visible);
            let (actual, expected) = (single_pass.before(offset), replayed.latest());

            for name in single_pass.names.keys() {
                assert_eq!(
                    actual.get(name),
                    expected.get(name),
                    "{name} at {offset:?} in:\n{source}"
                );
            }
            for expression in &expressions {
                let answers = |bindings: VisibleBindings<'_>| {
                    (
                        bindings.binding_for(expression),
                        bindings.is_fixture(expression),
                        bindings.is_parametrize(expression),
                        bindings.is_use_fixtures(expression),
                        bindings.is_non_parametrize_pytest_mark(expression),
                    )
                };
                assert_eq!(
                    answers(actual),
                    answers(expected),
                    "{expression:?} at {offset:?} in:\n{source}"
                );
            }
        }
    }
}
