//! Static evidence that a module's tests report a known set of results.
//!
//! Controller-side filtering reports skips for tests whose module it never
//! imports. That is only sound when source alone establishes how many results
//! each test reports and what they are called, so anything unfamiliar counts as
//! evidence against the module.

use std::collections::HashSet;

use karva_python_semantic::VisibleBindings;
use ruff_python_ast::name::Name;
use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{Alias, Expr, Stmt, StmtFunctionDef};
use ruff_text_size::{Ranged, TextSize};

use crate::parametrize::has_unnamed_cases;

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
    /// Names of the tests collected so far.
    tests: HashSet<Name>,

    /// Start offsets of tests that report exactly one unparameterized result.
    single: HashSet<TextSize>,

    /// Whether importing the module could change the results its tests report.
    unpredictable: bool,
}

impl StaticResults {
    /// Looks for a module-level skip or a later rebinding of a collected test.
    ///
    /// Call this for every statement, before [`Self::add_test`] records the
    /// test that the statement itself defines.
    pub(super) fn observe(&mut self, statement: &Stmt) {
        let mut visitor = ImportEffects {
            tests: &self.tests,
            found: false,
        };
        visitor.visit_stmt(statement);
        self.unpredictable |= visitor.found;
    }

    /// Records one collected test whose body is still present.
    pub(super) fn add_test(
        &mut self,
        function: &StmtFunctionDef,
        case_count: Option<usize>,
        expansion: StaticExpansion,
    ) {
        self.tests.insert(function.name.id.clone());
        match expansion {
            StaticExpansion::Single => {
                self.single.insert(function.range().start());
            }
            StaticExpansion::UnnamedCases => {
                self.unpredictable |= case_count.is_none_or(|count| count == 0);
            }
            StaticExpansion::Unknown => self.unpredictable = true,
        }
        // Generator tests report a collection error instead of a result.
        self.unpredictable |= is_generator(&function.body);
    }

    pub(super) fn merge(&mut self, other: Self) {
        self.tests.extend(other.tests);
        self.single.extend(other.single);
        self.unpredictable |= other.unpredictable;
    }

    pub(super) fn is_single(&self, function: &StmtFunctionDef) -> bool {
        self.single.contains(&function.range().start())
    }

    pub(super) fn is_unpredictable(&self) -> bool {
        self.unpredictable
    }
}

/// Finds import-time effects on collected tests, outside function bodies.
struct ImportEffects<'a> {
    tests: &'a HashSet<Name>,
    found: bool,
}

impl<'a> Visitor<'a> for ImportEffects<'_> {
    fn visit_stmt(&mut self, statement: &'a Stmt) {
        match statement {
            Stmt::FunctionDef(function) => self.found |= self.tests.contains(&function.name.id),
            Stmt::ClassDef(class) => self.found |= self.tests.contains(&class.name.id),
            _ => walk_stmt(self, statement),
        }
    }

    fn visit_expr(&mut self, expression: &'a Expr) {
        self.found |= match expression {
            Expr::Name(name) => {
                is_skip_name(&name.id) || (!name.ctx.is_load() && self.tests.contains(&name.id))
            }
            Expr::Attribute(attribute) => is_skip_name(&attribute.attr),
            _ => false,
        };
        walk_expr(self, expression);
    }

    fn visit_alias(&mut self, alias: &'a Alias) {
        self.found |= if let Some(name) = &alias.asname {
            is_skip_name(&alias.name) || self.tests.contains(&name.id)
        } else if alias.name.as_str() == "*" {
            !self.tests.is_empty()
        } else {
            alias
                .name
                .split('.')
                .next()
                .is_some_and(|name| self.tests.contains(name))
        };
    }
}

/// Recognizes APIs that replace a whole module's results with one skip.
fn is_skip_name(name: &str) -> bool {
    matches!(
        name,
        "skip" | "importorskip" | "Skipped" | "SkipError" | "SkipTest"
    )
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
