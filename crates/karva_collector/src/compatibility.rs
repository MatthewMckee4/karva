//! Static checks for pytest features that Karva does not yet support.

use std::collections::BTreeSet;

use camino::{Utf8Path, Utf8PathBuf};
use karva_python_semantic::{DecoratorBindings, is_fixture_function_with_bindings};
use ruff_python_ast::visitor::{Visitor, walk_expr};
use ruff_python_ast::{Expr, PythonVersion, Stmt, StmtFunctionDef};
use ruff_python_parser::{Mode, ParseOptions, parse_unchecked};
use ruff_source_file::LineIndex;
use ruff_text_size::{Ranged, TextRange};

/// One source-level compatibility finding.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct CompatibilityFinding {
    /// Stable machine-readable diagnostic code.
    pub code: &'static str,

    /// File containing the finding.
    pub path: Utf8PathBuf,

    /// One-based source line.
    pub line: usize,

    /// Human-readable explanation.
    pub message: String,

    /// Suggested next step.
    pub action: String,
}

/// Inspect a Python source file without importing or executing it.
pub fn check_pytest_file(
    path: &Utf8Path,
    source: &str,
    python_version: PythonVersion,
) -> Vec<CompatibilityFinding> {
    let lines = LineIndex::from_source_text(source);
    let parsed = parse_unchecked(
        source,
        ParseOptions::from(Mode::Module).with_target_version(python_version),
    );
    if let Some(error) = parsed.errors().first() {
        return vec![finding(
            path,
            "pytest-compatibility-syntax",
            error.range(),
            format!("Karva could not parse this file: {error}"),
            "Fix the syntax error or run the file with pytest to investigate it.",
            &lines,
        )];
    }
    let Some(module) = parsed.try_into_module() else {
        return Vec::new();
    };

    let mut findings = BTreeSet::new();
    let mut bindings = DecoratorBindings::default();
    for statement in module.suite() {
        inspect_statement(path, &bindings, &lines, statement, &mut findings);
        bindings.update(statement);
    }
    findings.into_iter().collect()
}

fn inspect_statement(
    path: &Utf8Path,
    bindings: &DecoratorBindings,
    lines: &LineIndex,
    statement: &Stmt,
    findings: &mut BTreeSet<CompatibilityFinding>,
) {
    match statement {
        Stmt::ClassDef(class) if class.name.starts_with("Test") && !is_disabled_class(class) => {
            let mut local = bindings.clone();
            for member in &class.body {
                if let Stmt::FunctionDef(method) = member {
                    inspect_statement(path, &local, lines, member, findings);
                    if method.name.starts_with("test") {
                        findings.insert(finding(
                            path,
                            "pytest-test-class",
                            method.range(),
                            format!(
                                "Karva does not yet collect `{}` inside test class `{}`.",
                                method.name, class.name
                            ),
                            "Move this method to a module-level function or run it with pytest.",
                            lines,
                        ));
                    }
                }
                local.update(member);
            }
        }
        Stmt::FunctionDef(function)
            if has_parameter(function, "request")
                && (function.name.starts_with("test")
                    || is_fixture_function_with_bindings(function, bindings.latest())) =>
        {
            let mut visitor = RequestVisitor::new(path, lines, findings);
            visitor.visit_body(&function.body);
            if !visitor.saw_attribute {
                findings.insert(finding(
                    path,
                    "pytest-request-fixture",
                    function.range(),
                    format!(
                        "`{}` requests pytest's unsupported `request` fixture.",
                        function.name
                    ),
                    "Use explicit fixture dependencies or run this suite with pytest.",
                    lines,
                ));
            }
        }
        Stmt::Assign(assign) if assign.targets.iter().any(is_pytest_plugins) => {
            findings.insert(finding(
                path,
                "pytest-plugin",
                assign.range(),
                "This file declares pytest plugins, which Karva does not load.",
                "Check whether the plugin feature has a Karva equivalent.",
                lines,
            ));
        }
        Stmt::FunctionDef(function) if function.name.starts_with("pytest_") => {
            findings.insert(finding(
                path,
                "pytest-hook",
                function.range(),
                format!("Karva does not run pytest hook `{}`.", function.name),
                "Replace the hook with a supported Karva feature or keep this suite on pytest.",
                lines,
            ));
        }
        _ => {}
    }

    inspect_parametrize(path, bindings, lines, statement, findings);
}

fn inspect_parametrize(
    path: &Utf8Path,
    bindings: &DecoratorBindings,
    lines: &LineIndex,
    statement: &Stmt,
    findings: &mut BTreeSet<CompatibilityFinding>,
) {
    let Stmt::FunctionDef(function) = statement else {
        return;
    };
    for decorator in &function.decorator_list {
        let Expr::Call(call) = &decorator.expression else {
            continue;
        };
        if !bindings.latest().is_parametrize(&decorator.expression) {
            continue;
        }
        let indirect = call
            .arguments
            .keywords
            .iter()
            .find_map(|keyword| {
                (keyword.arg.as_ref().is_some_and(|name| name == "indirect"))
                    .then_some(&keyword.value)
            })
            .or_else(|| call.arguments.args.get(2));
        if let Some(value) = indirect
            && indirect_value_is_nonempty(value)
        {
            let message = match value {
                Expr::BooleanLiteral(_) | Expr::List(_) | Expr::Tuple(_) => {
                    "Indirect pytest parametrization is not supported by Karva."
                }
                _ => {
                    "Karva cannot determine whether this indirect argument enables fixture parameters."
                }
            };
            findings.insert(finding(
                path,
                "pytest-indirect-parametrize",
                call.range(),
                message,
                "Use direct parameters or run this suite with pytest.",
                lines,
            ));
        }
    }
}

fn indirect_value_is_nonempty(value: &Expr) -> bool {
    match value {
        Expr::BooleanLiteral(value) => value.value,
        Expr::List(list) => !list.elts.is_empty(),
        Expr::Tuple(tuple) => !tuple.elts.is_empty(),
        _ => true,
    }
}

fn has_parameter(function: &StmtFunctionDef, name: &str) -> bool {
    function
        .parameters
        .iter_non_variadic_params()
        .any(|parameter| parameter.name() == name)
}

fn is_pytest_plugins(expression: &Expr) -> bool {
    matches!(expression, Expr::Name(name) if name.id == "pytest_plugins")
}

fn is_disabled_class(class: &ruff_python_ast::StmtClassDef) -> bool {
    class.body.iter().any(|statement| {
        let Stmt::Assign(assign) = statement else {
            return false;
        };
        assign
            .targets
            .iter()
            .any(|target| matches!(target, Expr::Name(name) if name.id == "__test__"))
            && matches!(assign.value.as_ref(), Expr::BooleanLiteral(value) if !value.value)
    })
}

fn finding(
    path: &Utf8Path,
    code: &'static str,
    range: TextRange,
    message: impl Into<String>,
    action: impl Into<String>,
    lines: &LineIndex,
) -> CompatibilityFinding {
    CompatibilityFinding {
        code,
        path: path.to_path_buf(),
        line: lines.line_index(range.start()).get(),
        message: message.into(),
        action: action.into(),
    }
}

struct RequestVisitor<'a> {
    path: &'a Utf8Path,
    lines: &'a LineIndex,
    findings: &'a mut BTreeSet<CompatibilityFinding>,
    saw_attribute: bool,
}

impl<'a> RequestVisitor<'a> {
    fn new(
        path: &'a Utf8Path,
        lines: &'a LineIndex,
        findings: &'a mut BTreeSet<CompatibilityFinding>,
    ) -> Self {
        Self {
            path,
            lines,
            findings,
            saw_attribute: false,
        }
    }
}

impl<'a> Visitor<'a> for RequestVisitor<'a> {
    fn visit_expr(&mut self, expression: &'a Expr) {
        if let Expr::Attribute(attribute) = expression
            && matches!(attribute.value.as_ref(), Expr::Name(name) if name.id == "request")
        {
            self.saw_attribute = true;
            self.findings.insert(finding(
                self.path,
                "pytest-request-attribute",
                expression.range(),
                format!(
                    "`request.{}` requires pytest's unsupported request API.",
                    attribute.attr
                ),
                "Use an explicit Karva fixture or run this suite with pytest.",
                self.lines,
            ));
        }
        walk_expr(self, expression);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codes(source: &str) -> Vec<&'static str> {
        check_pytest_file(
            Utf8Path::new("tests/test_compat.py"),
            source,
            PythonVersion::PY312,
        )
        .into_iter()
        .map(|finding| finding.code)
        .collect()
    }

    #[test]
    fn reports_common_unsupported_pytest_features_without_importing_source() {
        let codes = codes(
            r#"
import pytest

pytest_plugins = ["third_party_plugin"]

class TestGroup:
    def test_method(self):
        pass

@pytest.fixture
def configured(request):
    return request.param

@pytest.mark.parametrize("value", [1], indirect=True)
def test_indirect(value):
    pass

def pytest_generate_tests(metafunc):
    pass
"#,
        );
        assert_eq!(
            codes,
            vec![
                "pytest-hook",
                "pytest-indirect-parametrize",
                "pytest-plugin",
                "pytest-request-attribute",
                "pytest-test-class",
            ]
        );
    }

    #[test]
    fn tracks_fixture_and_mark_aliases_until_shadowed() {
        assert_eq!(
            codes(
                r#"
from pytest import fixture as provide, mark as m
@provide(params=[1])
def dep(request): return request.param

class TestNested:
    @m.parametrize("x", [2], indirect=True)
    def test_one(self, x): pass

m = custom.mark
@m.parametrize("z", [3], indirect=True)
def test_other(z): pass
"#
            ),
            vec![
                "pytest-indirect-parametrize",
                "pytest-request-attribute",
                "pytest-test-class"
            ]
        );
    }

    #[test]
    fn accepts_direct_parametrization_and_unrelated_request_names() {
        let findings = check_pytest_file(
            Utf8Path::new("tests/test_clean.py"),
            r#"
import pytest

@pytest.mark.parametrize("value", [1, 2])
def test_direct(value):
    pass

@pytest.mark.parametrize("value", [1], indirect=[])
def test_empty_indirect(value):
    pass

def request_handler(request):
    return request.method
"#,
            PythonVersion::PY312,
        );
        assert_eq!(findings.len(), 0);
    }

    #[test]
    fn recognizes_called_fixture_decorators() {
        let codes = codes(
            r"
import pytest

@pytest.fixture()
def configured(request):
    return request.param
",
        );
        assert_eq!(codes, vec!["pytest-request-attribute"]);
    }

    #[test]
    fn reports_invalid_syntax_as_a_finding() {
        let findings = check_pytest_file(
            Utf8Path::new("tests/test_invalid.py"),
            "def test_broken(:\n",
            PythonVersion::PY312,
        );
        assert_eq!(findings[0].code, "pytest-compatibility-syntax");
        assert_eq!(findings[0].line, 1);
    }

    #[test]
    fn does_not_report_disabled_test_classes() {
        let findings = check_pytest_file(
            Utf8Path::new("tests/test_disabled.py"),
            r"
class TestHelper:
    __test__ = False
    def test_method(self):
        pass
",
            PythonVersion::PY312,
        );
        assert_eq!(findings.len(), 0);
    }
}
