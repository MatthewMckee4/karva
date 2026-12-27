//! Static checks for pytest features that Karva does not yet support.

use std::cmp::Ordering;
use std::collections::BTreeSet;

use camino::{Utf8Path, Utf8PathBuf};
use ruff_python_ast::visitor::{Visitor, walk_expr};
use ruff_python_ast::{Expr, PythonVersion, Stmt, StmtFunctionDef};
use ruff_python_parser::{Mode, ParseOptions, parse_unchecked};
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
    let lines = LineIndex::new(source);
    let parsed = parse_unchecked(
        source,
        ParseOptions::from(Mode::Module).with_target_version(python_version),
    );
    if let Some(error) = parsed.errors().first() {
        return vec![finding(
            path,
            source,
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
    for statement in module.into_suite() {
        inspect_statement(path, source, &lines, &statement, &mut findings);
    }
    findings.into_iter().collect()
}

fn inspect_statement(
    path: &Utf8Path,
    source: &str,
    lines: &LineIndex,
    statement: &Stmt,
    findings: &mut BTreeSet<CompatibilityFinding>,
) {
    match statement {
        Stmt::ClassDef(class) if class.name.starts_with("Test") && !is_disabled_class(class) => {
            let methods = class.body.iter().filter_map(|member| match member {
                Stmt::FunctionDef(function) if function.name.starts_with("test") => Some(function),
                _ => None,
            });
            for method in methods {
                findings.insert(finding(
                    path,
                    source,
                    "pytest-test-class",
                    method.range(),
                    format!(
                        "Karva does not yet collect `{}` inside test class `{}`.",
                        method.name, class.name
                    ),
                    "Move the test to module scope, or wait for class support.",
                    lines,
                ));
            }
        }
        Stmt::FunctionDef(function)
            if has_parameter(function, "request") && is_test_or_fixture(function) =>
        {
            let mut visitor = RequestVisitor::new(path, source, lines, findings);
            visitor.visit_body(&function.body);
            if !visitor.saw_attribute {
                findings.insert(finding(
                    path,
                    source,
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
                source,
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
                source,
                "pytest-hook",
                function.range(),
                format!("Karva does not run pytest hook `{}`.", function.name),
                "Replace the hook with a supported Karva feature or keep this suite on pytest.",
                lines,
            ));
        }
        _ => {}
    }

    inspect_parametrize(path, source, lines, statement, findings);
}

fn inspect_parametrize(
    path: &Utf8Path,
    source: &str,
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
        if !is_parametrize(&call.func) {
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
        if indirect.is_some_and(indirect_value_is_nonempty) {
            findings.insert(finding(
                path,
                source,
                "pytest-indirect-parametrize",
                call.range(),
                "Indirect pytest parametrization is not supported by Karva.",
                "Use direct parameters or run this suite with pytest.",
                lines,
            ));
        }
    }
}

fn is_parametrize(expression: &Expr) -> bool {
    match expression {
        Expr::Name(name) => name.id == "parametrize",
        Expr::Attribute(attribute) if attribute.attr.id == "parametrize" => {
            matches!(attribute.value.as_ref(), Expr::Name(name) if name.id == "pytest" || name.id == "karva")
                || matches!(attribute.value.as_ref(), Expr::Attribute(namespace) if namespace.attr.id == "mark" || namespace.attr.id == "tags")
        }
        _ => false,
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

fn is_test_or_fixture(function: &StmtFunctionDef) -> bool {
    function.name.starts_with("test")
        || function.decorator_list.iter().any(|decorator| {
            matches!(&decorator.expression, Expr::Name(name) if name.id == "fixture")
                || matches!(&decorator.expression, Expr::Attribute(attribute) if attribute.attr.id == "fixture")
                || matches!(&decorator.expression, Expr::Call(call)
                    if matches!(call.func.as_ref(), Expr::Name(name) if name.id == "fixture")
                        || matches!(call.func.as_ref(), Expr::Attribute(attribute) if attribute.attr.id == "fixture"))
        })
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

struct LineIndex {
    starts: Vec<usize>,
}

impl LineIndex {
    fn new(source: &str) -> Self {
        let mut starts = vec![0];
        starts.extend(
            source
                .bytes()
                .enumerate()
                .filter_map(|(index, byte)| (byte == b'\n').then_some(index + 1)),
        );
        Self { starts }
    }

    fn line(&self, offset: usize) -> usize {
        match self.starts.binary_search_by(|start| {
            if *start <= offset {
                Ordering::Less
            } else {
                Ordering::Greater
            }
        }) {
            Ok(index) => index + 1,
            Err(index) => index,
        }
    }
}

fn finding(
    path: &Utf8Path,
    _source: &str,
    code: &'static str,
    range: TextRange,
    message: impl Into<String>,
    action: impl Into<String>,
    lines: &LineIndex,
) -> CompatibilityFinding {
    CompatibilityFinding {
        code,
        path: path.to_path_buf(),
        line: lines.line(range.start().to_usize()),
        message: message.into(),
        action: action.into(),
    }
}

struct RequestVisitor<'a> {
    path: &'a Utf8Path,
    source: &'a str,
    lines: &'a LineIndex,
    findings: &'a mut BTreeSet<CompatibilityFinding>,
    saw_attribute: bool,
}

impl<'a> RequestVisitor<'a> {
    fn new(
        path: &'a Utf8Path,
        source: &'a str,
        lines: &'a LineIndex,
        findings: &'a mut BTreeSet<CompatibilityFinding>,
    ) -> Self {
        Self {
            path,
            source,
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
                self.source,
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
