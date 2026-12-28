//! Resolve version guards before scheduling and full collection read the same definitions.

use karva_python_semantic::{DecoratorBindings, KnownBinding, VisibleBindings};
use ruff_python_ast::{CmpOp, Expr, Number, PythonVersion, Stmt, StmtIf};

pub fn resolve(mut body: Vec<Stmt>, version: PythonVersion) -> Vec<Stmt> {
    if body.iter().any(|stmt| {
        matches!(stmt, Stmt::If(_))
            || matches!(stmt, Stmt::ClassDef(class) if class.body.iter().any(Stmt::is_if_stmt))
    }) {
        resolve_scope(&mut body, version, DecoratorBindings::default());
    }
    body
}

/// Splice only proven branches into their enclosing scope. Process inserted
/// statements in order so nested guards see imports and rebindings before them.
fn resolve_scope(body: &mut Vec<Stmt>, version: PythonVersion, mut bindings: DecoratorBindings) {
    let mut index = 0;
    while index < body.len() {
        let statement = &mut body[index];
        if let Stmt::If(guard) = statement
            && let Some(branch) = active_branch(guard, version, bindings.latest())
        {
            body.splice(index..=index, branch);
            continue;
        }
        if let Stmt::ClassDef(class) = statement
            && class.body.iter().any(Stmt::is_if_stmt)
        {
            resolve_scope(&mut class.body, version, bindings.clone());
        }
        bindings.update(statement);
        index += 1;
    }
}

/// An unknown test makes every remaining alternative uncertain, including else.
fn active_branch(
    guard: &mut StmtIf,
    version: PythonVersion,
    bindings: VisibleBindings,
) -> Option<Vec<Stmt>> {
    if evaluate(&guard.test, version, bindings)? {
        return Some(std::mem::take(&mut guard.body));
    }
    for clause in &mut guard.elif_else_clauses {
        if let Some(test) = &clause.test
            && !evaluate(test, version, bindings)?
        {
            continue;
        }
        return Some(std::mem::take(&mut clause.body));
    }
    Some(Vec::new())
}

fn evaluate(test: &Expr, version: PythonVersion, bindings: VisibleBindings) -> Option<bool> {
    match test {
        Expr::BooleanLiteral(value) => Some(value.value),
        Expr::Attribute(attr) if bindings.binding_for(&attr.value) == Some(KnownBinding::Six) => {
            match attr.attr.as_str() {
                "PY3" => Some(version.major == 3),
                "PY2" => Some(version.major == 2),
                _ => None,
            }
        }
        Expr::Compare(compare) => {
            let Expr::Attribute(attr) = compare.left.as_ref() else {
                return None;
            };
            if attr.attr.as_str() != "version_info"
                || bindings.binding_for(&attr.value) != Some(KnownBinding::Sys)
            {
                return None;
            }
            let ([op], [Expr::Tuple(tuple)]) = (&*compare.ops, &*compare.comparators) else {
                return None;
            };
            let [major, minor] = tuple.elts.as_slice() else {
                return None;
            };
            let target = (integer(major)?, integer(minor)?);
            let current = (u64::from(version.major), u64::from(version.minor));
            // sys.version_info has extra fields, so it sorts after an equal pair.
            match op {
                CmpOp::Gt | CmpOp::GtE => Some(current >= target),
                CmpOp::Lt | CmpOp::LtE => Some(current < target),
                CmpOp::Eq => Some(false),
                CmpOp::NotEq => Some(true),
                _ => None,
            }
        }
        _ => None,
    }
}

fn integer(expr: &Expr) -> Option<u64> {
    let Expr::NumberLiteral(number) = expr else {
        return None;
    };
    let Number::Int(value) = &number.value else {
        return None;
    };
    value.as_u64()
}
