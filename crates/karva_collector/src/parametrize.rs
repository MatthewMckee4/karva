use karva_python_semantic::VisibleBindings;
use ruff_python_ast::visitor::{Visitor, walk_expr};
use ruff_python_ast::{Alias, Expr, ExprCall, Stmt, StmtFunctionDef};

use crate::constants::SequenceConstants;

/// Statically counts test cases using the bindings visible at the definition.
///
/// Returns `Some(n)` when there is at least one recognized parametrize call,
/// all other decorators are known marks, and every `argvalues` expression is
/// a literal list or tuple without unpacking, or one of `constants`.
/// Unknown decorators may add runtime parameter dimensions, so they return
/// `None`, as do missing decorators or dynamic values. Callers should treat
/// the function as one opaque scheduling unit in these cases.
pub fn count_parametrize_cases_with_bindings(
    stmt: &StmtFunctionDef,
    bindings: VisibleBindings<'_>,
    constants: &SequenceConstants,
) -> Option<usize> {
    let mut total: usize = 1;
    let mut found = false;

    for decorator in &stmt.decorator_list {
        if bindings.is_non_parametrize_pytest_mark(&decorator.expression) {
            continue;
        }
        let Expr::Call(call) = &decorator.expression else {
            return None;
        };

        if !bindings.is_parametrize(&decorator.expression) {
            return None;
        }

        let argvalues = argvalues_arg(call)?;
        let count = match argvalues {
            Expr::Name(name) => constants.length(&name.id),
            _ => literal_sequence_len(argvalues),
        }?;

        total = total.checked_mul(count)?;
        found = true;
    }

    found.then_some(total)
}

/// Extract `argvalues` when positional unpacking cannot shift its position.
///
/// Accepts both `parametrize("x", [1, 2])` (positional) and
/// `parametrize(argnames="x", argvalues=[1, 2])` (keyword).
#[expect(
    clippy::redundant_pub_crate,
    reason = "constant collection shares these helpers"
)]
pub(super) fn argvalues_arg(call: &ExprCall) -> Option<&Expr> {
    if call
        .arguments
        .args
        .iter()
        .take(2)
        .any(|argument| matches!(argument, Expr::Starred(_)))
    {
        return None;
    }
    if let Some(expr) = call.arguments.args.get(1) {
        return Some(expr);
    }
    call.arguments
        .keywords
        .iter()
        .find(|kw| kw.arg.as_ref().is_some_and(|id| id.as_str() == "argvalues"))
        .map(|kw| &kw.value)
}

/// Whether a parametrize call cannot give any of its cases an explicit ID.
///
/// Only literal values qualify: a name or call could produce a `param` object
/// carrying its own ID.
#[expect(
    clippy::redundant_pub_crate,
    reason = "case naming is shared only by collector modules"
)]
pub(super) fn has_unnamed_cases(call: &ExprCall) -> bool {
    let arguments = &call.arguments;
    let has_only_names_and_values = arguments.args.len() <= 2
        && arguments.keywords.iter().all(|keyword| {
            keyword
                .arg
                .as_ref()
                .is_some_and(|name| matches!(name.as_str(), "argnames" | "argvalues"))
        });
    let cases = match argvalues_arg(call) {
        Some(Expr::List(list)) => &list.elts,
        Some(Expr::Tuple(tuple)) => &tuple.elts,
        _ => return false,
    };
    has_only_names_and_values
        && cases.iter().all(|case| {
            case.is_literal_expr()
                || matches!(
                    case,
                    Expr::Tuple(_)
                        | Expr::List(_)
                        | Expr::Dict(_)
                        | Expr::Set(_)
                        | Expr::UnaryOp(_)
                )
        })
}

/// Returns the element count of a list or tuple literal, or `None` if the
/// expression isn't a literal sequence we can count statically.
#[expect(
    clippy::redundant_pub_crate,
    reason = "constant collection shares these helpers"
)]
pub(super) fn literal_sequence_len(expr: &Expr) -> Option<usize> {
    let elements = match expr {
        Expr::List(list) => &list.elts,
        Expr::Tuple(tuple) => &tuple.elts,
        _ => return None,
    };
    (!elements
        .iter()
        .any(|element| matches!(element, Expr::Starred(_))))
    .then_some(elements.len())
}

/// Detects module mark names whose runtime values can add parameter dimensions.
///
/// References inside control flow, helpers, and imports are included conservatively:
/// source collection cannot know which of these bind marks when Python imports the module.
#[expect(
    clippy::redundant_pub_crate,
    reason = "module mark detection is shared only by collector modules"
)]
pub(super) fn has_module_tags(body: &[Stmt]) -> bool {
    /// Records conservative evidence that Python may bind module marks.
    #[derive(Default)]
    struct ModuleTagsVisitor(bool);

    impl<'a> Visitor<'a> for ModuleTagsVisitor {
        fn visit_expr(&mut self, expression: &'a Expr) {
            if matches!(expression, Expr::Name(name) if is_module_tag_name(&name.id)) {
                self.0 = true;
            } else if !self.0 {
                walk_expr(self, expression);
            }
        }

        fn visit_alias(&mut self, alias: &'a Alias) {
            let name = alias.asname.as_ref().unwrap_or(&alias.name);
            self.0 |= is_module_tag_name(name);
        }
    }

    let mut visitor = ModuleTagsVisitor::default();
    visitor.visit_body(body);
    visitor.0
}

fn is_module_tag_name(name: &str) -> bool {
    matches!(name, "pytestmark" | "karva_tag")
}

#[cfg(test)]
mod tests {
    use indoc::indoc;

    use karva_python_semantic::DecoratorBindings;
    use ruff_python_ast::{Mod, Stmt};
    use ruff_python_parser::{Mode, ParseOptions, parse_unchecked};

    use super::*;

    fn count_parametrize_cases(stmt: &StmtFunctionDef) -> Option<usize> {
        count_parametrize_cases_with_bindings(
            stmt,
            DecoratorBindings::legacy().latest(),
            &SequenceConstants::default(),
        )
    }

    fn parse_function(source: &str) -> StmtFunctionDef {
        let parsed = parse_unchecked(source, ParseOptions::from(Mode::Module))
            .try_into_module()
            .expect("parse")
            .into_syntax();
        let Mod::Module(module) = Mod::Module(parsed) else {
            unreachable!()
        };
        module
            .body
            .into_iter()
            .find_map(|stmt| match stmt {
                Stmt::FunctionDef(f) => Some(f),
                _ => None,
            })
            .expect("function def")
    }

    #[test]
    fn no_decorators_returns_none() {
        let f = parse_function("def test_x(): pass\n");
        assert_eq!(count_parametrize_cases(&f), None);
    }

    #[test]
    fn unrelated_decorator_returns_none() {
        let f = parse_function(indoc! {r"
            @my_decorator
            def test_x(): pass
        "});
        assert_eq!(count_parametrize_cases(&f), None);
    }

    #[test]
    fn unrelated_parametrize_attribute_returns_none() {
        let f = parse_function(indoc! {r"
            @custom.parametrize('x', [1, 2])
            def test_x(x): pass
        "});
        assert_eq!(count_parametrize_cases(&f), None);
    }

    #[test]
    fn pytest_mark_parametrize_list() {
        let f = parse_function(indoc! {r"
            @pytest.mark.parametrize('x', [1, 2, 3])
            def test_x(x): pass
        "});
        assert_eq!(count_parametrize_cases(&f), Some(3));
    }

    #[test]
    fn karva_tags_parametrize_list_of_tuples() {
        let f = parse_function(indoc! {r"
            @karva.tags.parametrize('a, b', [(1, 2), (3, 4)])
            def test_x(a, b): pass
        "});
        assert_eq!(count_parametrize_cases(&f), Some(2));
    }

    #[test]
    fn bare_parametrize_name() {
        let f = parse_function(indoc! {r"
            @parametrize('x', [1, 2])
            def test_x(x): pass
        "});
        assert_eq!(count_parametrize_cases(&f), Some(2));
    }

    #[test]
    fn keyword_argvalues() {
        let f = parse_function(indoc! {r"
            @pytest.mark.parametrize(argnames='x', argvalues=[1, 2, 3, 4])
            def test_x(x): pass
        "});
        assert_eq!(count_parametrize_cases(&f), Some(4));
    }

    #[test]
    fn stacked_decorators_multiply() {
        let f = parse_function(indoc! {r"
            @pytest.mark.parametrize('a', [1, 2, 3])
            @pytest.mark.parametrize('b', [4, 5])
            def test_x(a, b): pass
        "});
        assert_eq!(count_parametrize_cases(&f), Some(6));
    }

    #[test]
    fn tuple_argvalues_counts_outer_elements() {
        let f = parse_function(indoc! {r"
            @parametrize('x', ((1, 2), (3, 4), (5, 6)))
            def test_x(x): pass
        "});
        assert_eq!(count_parametrize_cases(&f), Some(3));
    }

    #[test]
    fn list_comprehension_argvalues_returns_none() {
        let f = parse_function(indoc! {r"
            @parametrize('x', [v for v in values()])
            def test_x(x): pass
        "});
        assert_eq!(count_parametrize_cases(&f), None);
    }

    #[test]
    fn missing_argvalues_returns_none() {
        let f = parse_function(indoc! {r"
            @parametrize('x')
            def test_x(x): pass
        "});
        assert_eq!(count_parametrize_cases(&f), None);
    }

    #[test]
    fn dynamic_decorator_propagates_none() {
        let f = parse_function(indoc! {r"
            @parametrize('a', [1, 2])
            @parametrize('b', dynamic_values())
            def test_x(a, b): pass
        "});
        assert_eq!(count_parametrize_cases(&f), None);
    }
}
