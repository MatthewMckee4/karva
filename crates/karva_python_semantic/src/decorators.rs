//! Static resolution of Karva and pytest decorator bindings.

use std::collections::HashMap;

use ruff_python_ast::{Expr, Stmt, StmtFunctionDef};
use ruff_text_size::{Ranged, TextSize};

/// A known binding introduced by a Python import.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KnownBinding {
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

/// Module-level names that can identify Karva and pytest decorators.
#[derive(Clone, Debug)]
pub struct DecoratorBindings {
    names: HashMap<String, KnownBinding>,
    // Namespace aliases share attribute writes.
    karva_parametrize_rebound: bool,
    pytest_mark_rebound: bool,
}

impl Default for DecoratorBindings {
    fn default() -> Self {
        let mut names = HashMap::new();
        // Keep the historical shorthand accepted by collection. Imports and
        // assignments can explicitly replace these fallback names.
        names.insert("fixture".to_owned(), KnownBinding::Fixture);
        names.insert("parametrize".to_owned(), KnownBinding::Parametrize);
        Self {
            names,
            karva_parametrize_rebound: false,
            pytest_mark_rebound: false,
        }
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

    /// Returns bindings visible immediately before `offset` in a module.
    pub fn before(statements: &[Stmt], offset: TextSize) -> Self {
        let mut bindings = Self::default();
        for statement in statements {
            if statement.range().start() >= offset {
                break;
            }
            bindings.update(statement);
        }
        bindings
    }

    /// Returns the statically known binding for `name`, including an explicit
    /// [`KnownBinding::Unknown`] shadowing a built-in shorthand.
    pub fn get(&self, name: &str) -> Option<KnownBinding> {
        self.names.get(name).copied()
    }

    /// Returns the known binding represented by a possibly qualified expression.
    pub fn binding_for(&self, expression: &Expr) -> Option<KnownBinding> {
        self.namespace_binding(expression)
    }

    /// Applies one module-level statement to the visible-name environment.
    pub fn update(&mut self, statement: &Stmt) {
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
                            ("karva.tags", "parametrize") if self.karva_parametrize_rebound => None,
                            ("pytest.mark", "parametrize") if self.pytest_mark_rebound => None,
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

    /// Returns whether an expression is a known fixture decorator.
    pub fn is_fixture(&self, expression: &Expr) -> bool {
        self.is_decorator(expression, KnownBinding::Fixture)
    }

    /// Returns whether an expression is a known parametrization decorator.
    pub fn is_parametrize(&self, expression: &Expr) -> bool {
        self.is_decorator(expression, KnownBinding::Parametrize)
    }

    /// Recognizes direct pytest marks that cannot add parameter cases.
    pub fn is_non_parametrize_pytest_mark(&self, expression: &Expr) -> bool {
        if self.pytest_mark_rebound {
            return false;
        }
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
            if self.namespace_binding(&attribute.value) == Some(KnownBinding::PytestMark)
                && attribute.attr.as_str() != "parametrize"
                && !attribute.attr.as_str().starts_with('_'))
    }

    /// Returns whether an expression is a known `usefixtures` decorator.
    pub fn is_use_fixtures(&self, expression: &Expr) -> bool {
        self.is_decorator(expression, KnownBinding::UseFixtures)
    }

    fn is_decorator(&self, expression: &Expr, expected: KnownBinding) -> bool {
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
        let Some(binding) = self.namespace_binding(attribute.value.as_ref()) else {
            return false;
        };
        if attribute.attr.as_str() == "parametrize" {
            return expected == KnownBinding::Parametrize
                && match binding {
                    KnownBinding::KarvaTags => !self.karva_parametrize_rebound,
                    KnownBinding::PytestMark => !self.pytest_mark_rebound,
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

    fn set(&mut self, name: &str, binding: KnownBinding) {
        self.names.insert(name.to_owned(), binding);
    }

    fn namespace_binding(&self, expression: &Expr) -> Option<KnownBinding> {
        match expression {
            Expr::Name(name) => self.get(name.id.as_str()),
            Expr::Attribute(attribute) => {
                let namespace = self.namespace_binding(attribute.value.as_ref())?;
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

    fn bind_target(&mut self, target: &Expr) {
        match target {
            Expr::Name(name) => self.set(&name.id, KnownBinding::Unknown),
            Expr::Attribute(attribute) => match self.namespace_binding(&attribute.value) {
                Some(KnownBinding::KarvaTags) if attribute.attr.as_str() == "parametrize" => {
                    self.karva_parametrize_rebound = true;
                }
                Some(KnownBinding::PytestMark) => self.pytest_mark_rebound = true,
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
        for binding in self.names.values_mut() {
            *binding = KnownBinding::Unknown;
        }
    }
}

fn known_module(module: &str) -> Option<KnownBinding> {
    match module {
        "karva" => Some(KnownBinding::Karva),
        "pytest" => Some(KnownBinding::Pytest),
        "karva.tags" => Some(KnownBinding::KarvaTags),
        "pytest.mark" => Some(KnownBinding::PytestMark),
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
    bindings: &DecoratorBindings,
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
        let bindings =
            DecoratorBindings::before(&statements, function(&statements, 1).range.start());
        assert!(is_fixture_function_with_bindings(
            function(&statements, 1),
            &bindings
        ));
        let bindings =
            DecoratorBindings::before(&statements, function(&statements, 2).range.start());
        assert!(!is_fixture_function_with_bindings(
            function(&statements, 2),
            &bindings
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
        let bindings =
            DecoratorBindings::before(&statements, function(&statements, 1).range.start());
        assert!(is_fixture_function_with_bindings(
            function(&statements, 1),
            &bindings
        ));
        let bindings =
            DecoratorBindings::before(&statements, function(&statements, 3).range.start());
        assert!(!is_fixture_function_with_bindings(
            function(&statements, 3),
            &bindings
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
        let bindings =
            DecoratorBindings::before(&statements, function(&statements, 2).range.start());
        assert!(bindings.is_fixture(&function(&statements, 2).decorator_list[0].expression));
        let test = function(&statements, 3);
        let bindings = DecoratorBindings::before(&statements, test.range.start());
        assert!(bindings.is_parametrize(&test.decorator_list[0].expression));
    }

    #[test]
    fn dotted_import_without_alias_binds_the_root_module() {
        let statements = module(indoc! {r"
            import karva.tags

            @karva.tags.parametrize('value', [1])
            def test_example(value): pass
        "});
        let test = function(&statements, 1);
        let bindings = DecoratorBindings::before(&statements, test.range.start());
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
        let after_if = function(&statements, 2);
        let bindings = DecoratorBindings::before(&statements, after_if.range.start());
        assert!(!is_fixture_function_with_bindings(after_if, &bindings));
        let after_try = function(&statements, 4);
        let bindings = DecoratorBindings::before(&statements, after_try.range.start());
        assert!(!is_fixture_function_with_bindings(after_try, &bindings));
        let relative_fixture = function(&statements, 6);
        let bindings = DecoratorBindings::before(&statements, relative_fixture.range.start());
        assert!(!is_fixture_function_with_bindings(
            relative_fixture,
            &bindings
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
        let after_while = function(&statements, 2);
        let bindings = DecoratorBindings::before(&statements, after_while.range.start());
        assert!(!is_fixture_function_with_bindings(after_while, &bindings));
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
        let annotated = function(&statements, 2);
        let bindings = DecoratorBindings::before(&statements, annotated.range.start());
        assert!(is_fixture_function_with_bindings(annotated, &bindings));
        let named = function(&statements, 4);
        let bindings = DecoratorBindings::before(&statements, named.range.start());
        assert!(!is_fixture_function_with_bindings(named, &bindings));
        let wildcard = function(&statements, 6);
        let bindings = DecoratorBindings::before(&statements, wildcard.range.start());
        assert!(!is_fixture_function_with_bindings(wildcard, &bindings));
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
        let after_match = function(&statements, 2);
        let bindings = DecoratorBindings::before(&statements, after_match.range.start());
        assert!(!is_fixture_function_with_bindings(after_match, &bindings));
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
        let karva_test = function(&statements, 2);
        let pytest_test = function(&statements, 3);
        let bindings = DecoratorBindings::before(&statements, karva_test.range.start());
        assert!(bindings.is_use_fixtures(&karva_test.decorator_list[0].expression));
        let bindings = DecoratorBindings::before(&statements, pytest_test.range.start());
        assert!(!bindings.is_use_fixtures(&pytest_test.decorator_list[0].expression));
    }
}
