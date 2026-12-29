//! Conservative analysis of module-level constants used during static collection.

use std::collections::HashMap;

use karva_python_semantic::{DecoratorBindings, VisibleBindings};
use ruff_python_ast::name::Name;
use ruff_python_ast::visitor::{
    Visitor, walk_alias, walk_except_handler, walk_expr, walk_parameter, walk_pattern, walk_stmt,
};
use ruff_python_ast::{
    Alias, Decorator, ExceptHandler, Expr, ExprContext, Parameter, Pattern, Stmt,
};

use crate::parametrize::{argvalues_arg, literal_sequence_len};

/// Lengths of module constants that `parametrize` can count without importing.
///
/// A constant qualifies only when a top-level statement assigns it a literal
/// list or tuple, nothing else in the file binds the name, and no code could
/// reach the object to resize it. Lists may be read only as the `argvalues` of
/// a recognized `parametrize`; tuples cannot be resized, so any read is safe.
/// Files that inspect namespaces dynamically or use star imports qualify nothing.
#[derive(Default)]
pub struct SequenceConstants(HashMap<Name, usize>);

impl SequenceConstants {
    pub(super) fn new(module_body: &[Stmt]) -> Self {
        Self(module_constants(module_body, literal_sequence_len))
    }

    /// Returns the length of a qualifying constant.
    pub(super) fn length(&self, name: &str) -> Option<usize> {
        self.0.get(name).copied()
    }
}

/// Collect only single-assignment literals that survive the whole module scan.
pub(super) fn module_constants<'a, T>(
    module_body: &'a [Stmt],
    extract: impl Fn(&'a Expr) -> Option<T>,
) -> HashMap<Name, T> {
    let mut candidates = HashMap::new();
    for statement in module_body {
        let Some((name, value)) = simple_assignment(statement) else {
            continue;
        };
        if let Some(constant) = extract(value) {
            candidates.insert(
                name.clone(),
                Candidate {
                    constant,
                    resizable: value.is_list_expr(),
                    bindings: 0,
                },
            );
        }
    }
    if candidates.is_empty() {
        return HashMap::new();
    }

    let mut bindings = DecoratorBindings::default();
    let mut dynamic = false;
    for statement in module_body {
        let mut uses = ConstantUses {
            candidates: &mut candidates,
            bindings: bindings.latest(),
            dynamic: false,
        };
        uses.visit_stmt(statement);
        dynamic |= uses.dynamic;
        if dynamic {
            return HashMap::new();
        }
        bindings.update(statement);
    }

    candidates
        .into_iter()
        .filter(|(_, candidate)| candidate.bindings == 1)
        .map(|(name, candidate)| (name, candidate.constant))
        .collect()
}

/// Returns the name and value of `NAME = value` or `NAME: annotation = value`.
fn simple_assignment(statement: &Stmt) -> Option<(&Name, &Expr)> {
    let (target, value) = match statement {
        Stmt::Assign(assign) => {
            let [target] = assign.targets.as_slice() else {
                return None;
            };
            (target, assign.value.as_ref())
        }
        Stmt::AnnAssign(assign) => (assign.target.as_ref(), assign.value.as_deref()?),
        _ => return None,
    };
    let Expr::Name(name) = target else {
        return None;
    };
    Some((&name.id, value))
}

struct Candidate<T> {
    constant: T,

    /// Whether code holding a reference could change the length.
    resizable: bool,

    /// Places that bind the name; only its own assignment is allowed.
    bindings: usize,
}

/// Removes candidates the visited code could rebind or resize.
struct ConstantUses<'a, T> {
    candidates: &'a mut HashMap<Name, Candidate<T>>,
    bindings: VisibleBindings<'a>,

    /// Whether code can reach module names without spelling them.
    dynamic: bool,
}

impl<T> ConstantUses<'_, T> {
    fn bind(&mut self, name: &str) {
        if let Some(candidate) = self.candidates.get_mut(name) {
            candidate.bindings += 1;
        }
    }

    fn read(&mut self, name: &str) {
        if self
            .candidates
            .get(name)
            .is_some_and(|candidate| candidate.resizable)
        {
            self.candidates.remove(name);
        }
    }
}

impl<'a, T> Visitor<'a> for ConstantUses<'_, T> {
    fn visit_stmt(&mut self, statement: &'a Stmt) {
        match statement {
            Stmt::FunctionDef(function) => self.bind(&function.name),
            Stmt::ClassDef(class) => self.bind(&class.name),
            _ => {}
        }
        walk_stmt(self, statement);
    }

    fn visit_decorator(&mut self, decorator: &'a Decorator) {
        if self.bindings.is_parametrize(&decorator.expression)
            && let Expr::Call(call) = &decorator.expression
            && let Some(argvalues @ Expr::Name(_)) = argvalues_arg(call)
        {
            for argument in &call.arguments.args {
                if !std::ptr::eq(argument, argvalues) {
                    self.visit_expr(argument);
                }
            }
            for keyword in &call.arguments.keywords {
                if !std::ptr::eq(&raw const keyword.value, argvalues) {
                    self.visit_expr(&keyword.value);
                }
            }
        } else {
            self.visit_expr(&decorator.expression);
        }
    }

    fn visit_expr(&mut self, expression: &'a Expr) {
        match expression {
            Expr::Name(name) => {
                self.dynamic |= matches!(
                    name.id.as_str(),
                    "globals" | "locals" | "vars" | "exec" | "eval"
                );
                if name.ctx == ExprContext::Load {
                    self.read(&name.id);
                } else {
                    self.bind(&name.id);
                }
            }
            Expr::Attribute(attribute) => {
                self.dynamic |= matches!(
                    attribute.attr.as_str(),
                    "__dict__" | "__globals__" | "f_globals" | "f_locals" | "exec" | "eval"
                );
                // Another reference to this module could reach the constant.
                self.candidates.remove(attribute.attr.as_str());
            }
            Expr::StringLiteral(literal) => {
                // `setattr(module, "NAME", ...)` and similar spell the name as text.
                self.candidates.remove(literal.value.to_str());
            }
            _ => {}
        }
        walk_expr(self, expression);
    }

    fn visit_parameter(&mut self, parameter: &'a Parameter) {
        self.bind(&parameter.name);
        walk_parameter(self, parameter);
    }

    fn visit_except_handler(&mut self, handler: &'a ExceptHandler) {
        let ExceptHandler::ExceptHandler(except) = handler;
        if let Some(name) = &except.name {
            self.bind(name);
        }
        walk_except_handler(self, handler);
    }

    fn visit_pattern(&mut self, pattern: &'a Pattern) {
        let name = match pattern {
            Pattern::MatchAs(pattern) => pattern.name.as_ref(),
            Pattern::MatchStar(pattern) => pattern.name.as_ref(),
            Pattern::MatchMapping(pattern) => pattern.rest.as_ref(),
            _ => None,
        };
        if let Some(name) = name {
            self.bind(name);
        }
        walk_pattern(self, pattern);
    }

    fn visit_alias(&mut self, alias: &'a Alias) {
        if alias.name.as_str() == "*" {
            self.dynamic = true;
        }
        // An unaliased dotted import binds its first component.
        let name = alias.asname.as_ref().map_or_else(
            || {
                alias
                    .name
                    .split_once('.')
                    .map_or(alias.name.as_str(), |(root, _)| root)
            },
            |name| name.as_str(),
        );
        self.bind(name);
        walk_alias(self, alias);
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;
    use ruff_python_parser::parse_module;

    use super::SequenceConstants;

    fn length(source: &str) -> Option<usize> {
        let module = parse_module(source).expect("valid source").into_suite();
        SequenceConstants::new(&module).length("VALUES")
    }

    const TEST: &str = "\n@pytest.mark.parametrize('x', VALUES)\ndef test_x(x): pass\n";

    #[rstest]
    #[case("VALUES = [1, 2, 3]")]
    #[case("VALUES = (1, 2, 3)")]
    #[case("VALUES: list[int] = [1, 2, 3]")]
    #[case("VALUES = [make(), 2, 3]")]
    #[case("VALUES = (1, 2, 3)\ndef helper(): return len(VALUES)")]
    #[case("OTHER = [1]\nVALUES = [1, 2, 3]\nOTHER.append(2)")]
    fn counts_constants_nothing_else_can_resize(#[case] source: &str) {
        assert_eq!(length(&format!("import pytest\n{source}{TEST}")), Some(3));
    }

    #[rstest]
    #[case("VALUES = [1, *more]")]
    #[case("VALUES = make()")]
    #[case("if flag:\n    VALUES = [1, 2, 3]")]
    #[case("VALUES = ALIAS = [1, 2, 3]")]
    #[case("VALUES = [1, 2, 3]\nVALUES = [1]")]
    #[case("VALUES = [1, 2, 3]\nVALUES += [4]")]
    #[case("VALUES = [1, 2, 3]\nVALUES.append(4)")]
    #[case("VALUES = [1, 2, 3]\nVALUES[:] = []")]
    #[case("VALUES = [1, 2, 3]\ndel VALUES[0]")]
    #[case("VALUES = [1, 2, 3]\nextend(VALUES)")]
    #[case("VALUES = [1, 2, 3]\nALIAS = VALUES")]
    #[case("VALUES = [1, 2, 3]\nif flag: VALUES = [1]")]
    #[case("VALUES = [1, 2, 3]\nfor VALUES in rows: pass")]
    #[case("VALUES = [1, 2, 3]\ndef change():\n    global VALUES\n    VALUES = [1]\nchange()")]
    #[case("VALUES = [1, 2, 3]\ndef VALUES(): pass")]
    #[case("VALUES = [1, 2, 3]\nclass VALUES: pass")]
    #[case("VALUES = [1, 2, 3]\nfrom other import VALUES")]
    #[case("VALUES = [1, 2, 3]\nfrom other import more as VALUES")]
    #[case("VALUES = [1, 2, 3]\nfrom other import *")]
    #[case("VALUES = [1, 2, 3]\nglobals()['VALUES'.strip()] = [1]")]
    #[case("VALUES = [1, 2, 3]\nexec(code)")]
    #[case("VALUES = [1, 2, 3]\nsetattr(this, 'VALUES', [1])")]
    #[case("VALUES = [1, 2, 3]\nthis.VALUES.append(4)")]
    #[case("VALUES = [1, 2, 3]\nthis.__dict__.update(other)")]
    #[case("VALUES = [1, 2, 3]\ntry: pass\nexcept Exception as VALUES: pass")]
    #[case("VALUES = [1, 2, 3]\nmatch row:\n    case [VALUES]: pass")]
    #[case("VALUES = [1, 2, 3]\n(VALUES := [1])")]
    #[case("VALUES = [1, 2, 3]\n@register(VALUES)\ndef helper(): pass")]
    #[case("VALUES = [1, 2, 3]\n@custom.parametrize('x', VALUES)\ndef helper(): pass")]
    #[case(
        "VALUES = [1, 2, 3]\n@pytest.mark.parametrize('x', [VALUES.append(4)])\ndef helper(x): pass"
    )]
    fn ignores_names_that_could_change(#[case] source: &str) {
        assert_eq!(length(&format!("import pytest\n{source}{TEST}")), None);
    }
}
