//! Static checks for pytest features that Karva does not yet support.

use std::collections::BTreeSet;

use camino::{Utf8Path, Utf8PathBuf};
use karva_python_semantic::{
    DecoratorBindings, KnownBinding, VisibleBindings, is_fixture_function_with_bindings,
};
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
            if let Some(range) = anyio_marker_range(&class.decorator_list, bindings.latest()) {
                findings.insert(anyio_finding(path, range, lines));
            }
            let mut local = bindings.clone();
            for member in &class.body {
                if let Stmt::FunctionDef(method) = member {
                    inspect_statement(path, &local, lines, member, findings);
                    if matches!(method.name.as_str(), "__init__" | "__new__") {
                        findings.insert(finding(
                            path,
                            "pytest-test-class",
                            method.range(),
                            format!(
                                "Karva does not support `{}` inside test class `{}`.",
                                method.name, class.name
                            ),
                            "Use a module-level fixture or run this class with pytest.",
                            lines,
                        ));
                    }
                }
                local.update(member);
            }
        }
        Stmt::FunctionDef(function) => {
            if function.name.starts_with("pytest_")
                && function.name.as_str() != "pytest_generate_tests"
            {
                findings.insert(finding(
                    path,
                    "pytest-hook",
                    function.range(),
                    format!("Karva does not run pytest hook `{}`.", function.name),
                    "Replace the hook with a supported Karva feature or keep this suite on pytest.",
                    lines,
                ));
            }
            if let Some(range) = anyio_marker_range(&function.decorator_list, bindings.latest()) {
                findings.insert(anyio_finding(path, range, lines));
            }
            if has_parameter(function, "request")
                && (function.name.starts_with("test")
                    || is_fixture_function_with_bindings(function, bindings.latest()))
            {
                RequestVisitor {
                    path,
                    lines,
                    findings,
                }
                .visit_body(&function.body);
            }
        }
        Stmt::Assign(assign)
            if assign.targets.iter().any(is_pytestmark)
                && contains_anyio_marker(&assign.value, bindings.latest()) =>
        {
            findings.insert(anyio_finding(path, assign.range(), lines));
        }
        Stmt::Assign(assign) if assign.targets.iter().any(is_pytest_plugins) => {
            findings.insert(finding(
                path,
                "pytest-plugin",
                assign.range(),
                "Karva only loads fixtures from explicitly declared pytest plugins; plugin hooks are not run.",
                "Keep plugin fixtures explicit and replace unsupported plugin hooks or run this suite with pytest.",
                lines,
            ));
        }
        _ => {}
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

fn is_pytestmark(expression: &Expr) -> bool {
    matches!(expression, Expr::Name(name) if name.id == "pytestmark")
}

fn anyio_finding(path: &Utf8Path, range: TextRange, lines: &LineIndex) -> CompatibilityFinding {
    finding(
        path,
        "pytest-anyio",
        range,
        "Karva does not load AnyIO's pytest plugin, so `pytest.mark.anyio` backend parametrization and `anyio_backend*` fixtures are unavailable.",
        "Use Karva's native async support with explicit parameters and fixtures, or keep this test on pytest.",
        lines,
    )
}

fn anyio_marker_range(
    decorators: &[ruff_python_ast::Decorator],
    bindings: VisibleBindings<'_>,
) -> Option<TextRange> {
    decorators
        .iter()
        .find(|decorator| is_anyio_marker(&decorator.expression, bindings))
        .map(Ranged::range)
}

fn contains_anyio_marker(expression: &Expr, bindings: VisibleBindings<'_>) -> bool {
    match expression {
        Expr::List(list) => list
            .elts
            .iter()
            .any(|element| contains_anyio_marker(element, bindings)),
        Expr::Tuple(tuple) => tuple
            .elts
            .iter()
            .any(|element| contains_anyio_marker(element, bindings)),
        _ => is_anyio_marker(expression, bindings),
    }
}

fn is_anyio_marker(expression: &Expr, bindings: VisibleBindings<'_>) -> bool {
    let expression = match expression {
        Expr::Call(call) => call.func.as_ref(),
        expression => expression,
    };
    matches!(
        expression,
        Expr::Attribute(attribute)
            if attribute.attr.as_str() == "anyio"
                && bindings.binding_for(attribute.value.as_ref()) == Some(KnownBinding::PytestMark)
    )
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
}

impl<'a> Visitor<'a> for RequestVisitor<'a> {
    fn visit_expr(&mut self, expression: &'a Expr) {
        if let Expr::Attribute(attribute) = expression
            && let Some(owner) = request_owner(&attribute.value)
            && !supported_attribute(owner, attribute.attr.as_str())
        {
            self.findings.insert(finding(
                self.path,
                "pytest-request-attribute",
                expression.range(),
                format!("Karva does not support `{owner}.{}`.", attribute.attr),
                "Use an explicit Karva fixture or run this suite with pytest.",
                self.lines,
            ));
        }
        walk_expr(self, expression);
    }
}

/// Inspect direct request and node attributes without following user objects
/// such as `request.param` or return values of dynamic fixture lookups.
fn request_owner(value: &Expr) -> Option<&'static str> {
    match value {
        Expr::Name(name) if name.id == "request" => Some("request"),
        Expr::Attribute(attribute)
            if attribute.attr.as_str() == "node"
                && matches!(attribute.value.as_ref(), Expr::Name(name) if name.id == "request") =>
        {
            Some("request.node")
        }
        _ => None,
    }
}

fn supported_attribute(owner: &str, attr: &str) -> bool {
    match owner {
        "request" => matches!(
            attr,
            "param"
                | "scope"
                | "fixturename"
                | "fixturenames"
                | "addfinalizer"
                | "getfixturevalue"
                | "node"
        ),
        "request.node" => matches!(attr, "name" | "nodeid" | "get_closest_marker"),
        _ => false,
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
    def __init__(self):
        pass

@pytest.fixture
def configured(request):
    return request.config

def pytest_collection_modifyitems(items):
    pass
"#,
        );
        assert_eq!(
            codes,
            vec![
                "pytest-hook",
                "pytest-plugin",
                "pytest-request-attribute",
                "pytest-test-class",
            ]
        );
    }

    #[test]
    fn tracks_fixture_aliases_until_shadowed() {
        assert_eq!(
            codes(
                r"
from pytest import fixture as provide
@provide(params=[1])
def dep(request): return request.config

provide = custom.fixture
@provide
def other(request): return request.config
"
            ),
            vec!["pytest-request-attribute"]
        );
    }

    #[test]
    fn accepts_supported_classes_and_request_attributes() {
        assert_eq!(
            codes(
                r#"
import pytest

@pytest.fixture(params=[1])
def dep(request):
    assert request.fixturename in request.fixturenames
    return request.param, request.scope

class TestGroup:
    @pytest.mark.parametrize("dep", [1], indirect=True)
    def test_one(self, dep, request): pass

    @pytest.mark.parametrize("dep, y", [(1, 2)], indirect=["dep"])
    def test_two(self, dep, y): pass
"#
            )
            .len(),
            0
        );
    }

    #[test]
    fn checks_only_unsupported_members_on_requests_and_nodes() {
        let findings = check_pytest_file(
            Utf8Path::new("test_request.py"),
            r#"
import pytest

class TestGroup:
    @classmethod
    def setup_class(cls): pass
    @classmethod
    def teardown_class(cls): pass
    def setup_method(self): pass
    def teardown_method(self): pass
    @pytest.fixture
    def value(self, request):
        request.addfinalizer(lambda: None)
        return request.getfixturevalue(request.param.name)
    def test_one(self, request, value):
        assert request.node.get_closest_marker("slow")
        assert request.node.name in request.node.nodeid
        request.node.add_marker("later")
        assert request.config
"#,
            PythonVersion::PY312,
        );
        assert_eq!(findings.len(), 2);
        assert!(findings[0].message.contains("request.node.add_marker"));
        assert!(findings[1].message.contains("request.config"));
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

def pytest_generate_tests(metafunc):
    if "generated" in metafunc.fixturenames:
        metafunc.parametrize("generated", [1, 2])

def request_handler(request):
    return request.method
"#,
            PythonVersion::PY312,
        );
        assert_eq!(findings.len(), 0);
    }

    #[test]
    fn reports_anyio_plugin_marks_without_importing_source() {
        let findings = check_pytest_file(
            Utf8Path::new("tests/test_anyio.py"),
            r"
import pytest as pt

@pt.mark.anyio
async def test_function():
    pass

class TestGroup:
    @pt.mark.anyio()
    async def test_method(self):
        pass
",
            PythonVersion::PY312,
        );
        assert_eq!(
            findings
                .iter()
                .map(|finding| finding.code)
                .collect::<Vec<_>>(),
            vec!["pytest-anyio", "pytest-anyio"]
        );
        assert!(
            findings
                .iter()
                .all(|finding| finding.message.contains("AnyIO's pytest plugin"))
        );
    }

    #[test]
    fn reports_module_anyio_mark_and_respects_shadowing() {
        let findings = check_pytest_file(
            Utf8Path::new("tests/test_anyio.py"),
            r"
import pytest

pytestmark = pytest.mark.anyio

def test_module_mark():
    pass

pytest = object()
@pytest.mark.anyio
def test_shadowed_mark():
    pass
",
            PythonVersion::PY312,
        );
        assert_eq!(
            findings
                .iter()
                .map(|finding| finding.code)
                .collect::<Vec<_>>(),
            vec!["pytest-anyio"]
        );
    }

    #[test]
    fn recognizes_called_fixture_decorators() {
        let codes = codes(
            r"
import pytest

@pytest.fixture()
def configured(request):
    return request.config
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
    def __init__(self):
        pass
",
            PythonVersion::PY312,
        );
        assert_eq!(findings.len(), 0);
    }
}
