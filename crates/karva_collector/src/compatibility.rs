//! Static checks for pytest features that Karva does not yet support.

use std::collections::{BTreeMap, BTreeSet};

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

    /// Guidance is informational and does not fail the check.
    pub is_guidance: bool,

    /// File containing the finding.
    pub path: Utf8PathBuf,

    /// One-based source line.
    pub line: usize,

    /// Human-readable explanation.
    pub message: String,

    /// Suggested next step.
    pub action: String,
}

/// Collects static findings and literal option references across a suite.
/// Resolve after scanning so the order of test files and conftests is irrelevant.
#[derive(Default)]
pub struct PytestCompatibility {
    findings: BTreeSet<CompatibilityFinding>,
    declarations: BTreeMap<String, BTreeSet<(Utf8PathBuf, usize)>>,
    reads: Vec<(String, CompatibilityFinding)>,
}

impl PytestCompatibility {
    /// Report possible providers without assuming pytest loaded a hook or plugin.
    pub fn findings(mut self, cwd: &Utf8Path) -> BTreeSet<CompatibilityFinding> {
        for (name, mut finding) in self.reads {
            let mut providers = Vec::new();
            for (path, line) in self.declarations.get(&name).into_iter().flatten() {
                let kind = if path.file_name() == Some("conftest.py") {
                    if !path
                        .parent()
                        .is_some_and(|dir| finding.path.starts_with(dir))
                    {
                        continue;
                    }
                    "conftest"
                } else {
                    "possible plugin"
                };
                let relative = path.strip_prefix(cwd).unwrap_or(path);
                providers.push(format!("{kind} `{relative}:{line}`"));
            }
            if !providers.is_empty() {
                finding.action = format!(
                    "Review matching pytest_addoption calls in {}. Karva does not run these hooks.",
                    providers.join(", ")
                );
            }
            self.findings.insert(finding);
        }
        self.findings
    }

    fn record_hook(&mut self, path: &Utf8Path, lines: &LineIndex, hook: &StmtFunctionDef) {
        for statement in &hook.body {
            let Stmt::Expr(stmt) = statement else {
                continue;
            };
            let Expr::Call(call) = stmt.value.as_ref() else {
                continue;
            };
            let Expr::Attribute(method) = call.func.as_ref() else {
                continue;
            };
            if method.attr.as_str() != "addoption"
                || !matches!(method.value.as_ref(), Expr::Name(owner) if owner.id == "parser")
            {
                continue;
            }
            let location = (path.to_path_buf(), lines.line_index(call.start()).get());
            let mut flags = call.arguments.args.iter().filter_map(literal);
            for flag in flags.clone() {
                self.declarations
                    .entry(flag.to_owned())
                    .or_default()
                    .insert(location.clone());
            }
            // pytest uses the first long flag, falling back to the first short flag.
            let destination = if let Some(dest) = call.arguments.find_keyword("dest") {
                literal(&dest.value).map(str::to_owned)
            } else if call.arguments.args.iter().all(|arg| literal(arg).is_some())
                && call.arguments.keywords.iter().all(|kw| kw.arg.is_some())
            {
                flags
                    .clone()
                    .find(|flag| flag.starts_with("--"))
                    .or_else(|| flags.next())
                    .map(|flag| flag.trim_start_matches('-').replace('-', "_"))
            } else {
                None
            };
            if let Some(dest) = destination {
                self.declarations.entry(dest).or_default().insert(location);
            }
        }
    }

    /// Inspect a Python source file without importing or executing it.
    pub fn check_file(&mut self, path: &Utf8Path, source: &str, python_version: PythonVersion) {
        let lines = LineIndex::from_source_text(source);
        let parsed = parse_unchecked(
            source,
            ParseOptions::from(Mode::Module).with_target_version(python_version),
        );
        if let Some(error) = parsed.errors().first() {
            self.findings.insert(finding(
                path,
                "pytest-compatibility-syntax",
                error.range(),
                format!("Karva could not parse this file: {error}"),
                "Fix the syntax error or run the file with pytest to investigate it.",
                &lines,
            ));
            return;
        }
        let Some(module) = parsed.try_into_module() else {
            return;
        };

        let mut bindings = DecoratorBindings::default();
        for statement in module.suite() {
            if let Stmt::FunctionDef(hook) = statement
                && hook.name.as_str() == "pytest_addoption"
                && has_parameter(hook, "parser")
            {
                self.record_hook(path, &lines, hook);
            }
            inspect_statement(path, &bindings, &lines, statement, false, self);
            bindings.update(statement);
        }
    }
}

fn literal(expr: &Expr) -> Option<&str> {
    match expr {
        Expr::StringLiteral(value) => Some(value.value.to_str()),
        _ => None,
    }
}

fn inspect_statement(
    path: &Utf8Path,
    bindings: &DecoratorBindings,
    lines: &LineIndex,
    statement: &Stmt,
    in_class: bool,
    report: &mut PytestCompatibility,
) {
    match statement {
        Stmt::ClassDef(class) if class.name.starts_with("Test") && !is_disabled_class(class) => {
            let mut local = bindings.clone();
            for member in &class.body {
                if let Stmt::FunctionDef(method) = member {
                    inspect_statement(path, &local, lines, member, true, report);
                    if matches!(method.name.as_str(), "__init__" | "__new__") {
                        report.findings.insert(finding(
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
            let fixture = is_fixture_function_with_bindings(function, bindings.latest());
            if function.name.as_str() == "pytest_generate_tests" && !in_class && !function.is_async
            {
                if has_parameter(function, "metafunc") {
                    MetafuncVisitor {
                        path,
                        lines,
                        findings: &mut report.findings,
                    }
                    .visit_body(&function.body);
                }
            } else if function.name.starts_with("pytest_") && !fixture {
                let (message, action) = if function.name.as_str() == "pytest_generate_tests" {
                    (
                        "Karva only runs synchronous module-level `pytest_generate_tests` hooks."
                            .into(),
                        "Define a synchronous hook in a test module or conftest.py.",
                    )
                } else {
                    (
                        format!("Karva does not run pytest hook `{}`.", function.name),
                        "Replace the hook with a supported Karva feature or keep this suite on pytest.",
                    )
                };
                report.findings.insert(finding(
                    path,
                    "pytest-hook",
                    function.range(),
                    message,
                    action,
                    lines,
                ));
            }
            if has_parameter(function, "request") && (function.name.starts_with("test") || fixture)
            {
                RequestVisitor {
                    path,
                    lines,
                    report,
                }
                .visit_body(&function.body);
            }
        }
        Stmt::Assign(assign) if assign.targets.iter().any(is_pytest_plugins) => {
            report
                .findings
                .insert(plugin_finding(path, lines, assign.range()));
        }
        Stmt::AnnAssign(assign) if assign.value.is_some() && is_pytest_plugins(&assign.target) => {
            report
                .findings
                .insert(plugin_finding(path, lines, assign.range()));
        }
        _ => {}
    }
}

fn plugin_finding(path: &Utf8Path, lines: &LineIndex, range: TextRange) -> CompatibilityFinding {
    if path.file_name() == Some("conftest.py") {
        let mut note = finding(
            path,
            "pytest-plugin",
            range,
            "Karva loads fixtures from `pytest_plugins` in conftest.py.",
            "Check whether the suite also needs plugin hooks. Karva does not run them.",
            lines,
        );
        note.is_guidance = true;
        note
    } else {
        finding(
            path,
            "pytest-plugin",
            range,
            "Karva only reads `pytest_plugins` in conftest.py.",
            "For fixtures, move the declaration to conftest.py or pass `--fixture-provider MODULE` to `uv run karva test`. Plugin hooks are unsupported.",
            lines,
        )
    }
}

struct MetafuncVisitor<'a> {
    path: &'a Utf8Path,
    lines: &'a LineIndex,
    findings: &'a mut BTreeSet<CompatibilityFinding>,
}

impl<'a> Visitor<'a> for MetafuncVisitor<'a> {
    fn visit_expr(&mut self, expression: &'a Expr) {
        if let Expr::Attribute(attribute) = expression
            && attribute.attr.as_str() == "config"
            && matches!(attribute.value.as_ref(), Expr::Name(name) if name.id == "metafunc")
        {
            self.findings.insert(finding(
                self.path,
                "pytest-hook",
                expression.range(),
                "Karva does not provide `metafunc.config` in `pytest_generate_tests`.",
                "Generate cases without pytest configuration or run this suite with pytest.",
                self.lines,
            ));
        }
        walk_expr(self, expression);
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
        is_guidance: false,
        path: path.to_path_buf(),
        line: lines.line_index(range.start()).get(),
        message: message.into(),
        action: action.into(),
    }
}

struct RequestVisitor<'a> {
    path: &'a Utf8Path,
    lines: &'a LineIndex,
    report: &'a mut PytestCompatibility,
}

impl<'a> Visitor<'a> for RequestVisitor<'a> {
    fn visit_expr(&mut self, expression: &'a Expr) {
        if let Expr::Call(call) = expression
            && let Expr::Attribute(method) = call.func.as_ref()
            && method.attr.as_str() == "getoption"
            && let Expr::Attribute(config) = method.value.as_ref()
            && config.attr.as_str() == "config"
            && request_owner(&config.value) == Some("request")
            && let Some(name) = call
                .arguments
                .find_argument_value("name", 0)
                .and_then(literal)
        {
            let read = finding(
                self.path,
                "pytest-option",
                call.range(),
                format!("`request.config.getoption` reads `{name}` from pytest configuration."),
                "No matching declaration found in the scanned files. Check pytest plugins and other conftests.",
                self.lines,
            );
            self.report.reads.push((name.to_owned(), read));
            self.visit_arguments(&call.arguments);
            return;
        }
        if let Expr::Attribute(attribute) = expression
            && let Some(owner) = request_owner(&attribute.value)
            && !supported_attribute(owner, attribute.attr.as_str())
        {
            self.report.findings.insert(finding(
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
                | "cls"
                | "fixturename"
                | "fixturenames"
                | "addfinalizer"
                | "getfixturevalue"
                | "node"
        ),
        "request.node" => matches!(
            attr,
            "name" | "nodeid" | "iter_markers" | "get_closest_marker"
        ),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check_pytest_file(
        path: &Utf8Path,
        source: &str,
        version: PythonVersion,
    ) -> Vec<CompatibilityFinding> {
        let mut report = PytestCompatibility::default();
        report.check_file(path, source, version);
        report.findings(Utf8Path::new("")).into_iter().collect()
    }

    #[test]
    fn matches_flags_and_destinations_across_scanned_files() {
        let mut report = PytestCompatibility::default();
        report.check_file(
            Utf8Path::new("tests/sub/test_api.py"),
            r#"
import pytest

@pytest.fixture
def client(request):
    request.config.getoption("update_mypy")
    request.config.getoption(name="--update-mypy")
    request.config.getoption("mode")
    request.config.getoption("--http-record")
    request.config.getoption("record_mode")
"#,
            PythonVersion::PY312,
        );
        report.check_file(
            Utf8Path::new("tests/conftest.py"),
            "def pytest_addoption(parser):\n    parser.addoption('--update-mypy', action='store_true')",
            PythonVersion::PY312,
        );
        report.check_file(
            Utf8Path::new("other/conftest.py"),
            "def pytest_addoption(parser):\n    parser.addoption('--http-record')",
            PythonVersion::PY312,
        );
        report.check_file(
            Utf8Path::new("plugin.py"),
            "def pytest_addoption(parser):\n    parser.addoption('-R', '--record-mode', dest='mode')",
            PythonVersion::PY312,
        );
        let reads: Vec<_> = report
            .findings(Utf8Path::new(""))
            .into_iter()
            .filter(|f| f.code == "pytest-option")
            .collect();
        assert_eq!(reads.len(), 5);
        assert_eq!(reads[0].line, 6);
        assert!(reads[0].message.contains("update_mypy"));
        assert!(reads[0].action.contains("conftest `tests/conftest.py:2`"));
        assert_eq!(reads[0].action, reads[1].action);
        assert!(reads[2].action.contains("possible plugin `plugin.py:2`"));
        assert!(reads[3].action.contains("No matching declaration"));
        assert_eq!(reads[3].action, reads[4].action);
    }

    #[test]
    fn does_not_infer_a_destination_from_dynamic_keywords() {
        let findings = check_pytest_file(
            Utf8Path::new("conftest.py"),
            r#"
def pytest_addoption(parser):
    parser.addoption("--test-images", **settings)

def test_images(request):
    request.config.getoption("test_images")
    request.config.getoption("--test-images")
"#,
            PythonVersion::PY312,
        );
        let mut reads = findings.iter().filter(|f| f.code == "pytest-option");
        assert!(
            reads
                .next()
                .is_some_and(|f| f.action.contains("No matching declaration"))
        );
        assert!(
            reads
                .next()
                .is_some_and(|f| f.action.contains("conftest.py:3"))
        );
    }

    #[test]
    fn option_reads_preserve_dynamic_and_nested_diagnostics() {
        assert_eq!(
            codes("def test_api(request): request.config.getoption(flag)"),
            ["pytest-request-attribute"]
        );
        assert_eq!(
            codes("def test_api(request): request.config.getoption('--mode', request.session)"),
            ["pytest-option", "pytest-request-attribute"]
        );
        assert_eq!(
            codes("def test_api(request): request.param.getoption('--mode')").len(),
            0
        );
    }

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
    fn accepts_pytest_prefixed_fixtures_and_local_generation() {
        assert_eq!(
            codes(
                r"
import pytest as pt

@pt.fixture
def pytest_data(): return 1

def pytest_generate_tests(metafunc):
    metafunc.parametrize('case', [1, 2])
"
            )
            .len(),
            0
        );
    }

    #[test]
    fn reports_async_and_class_generation_hooks() {
        assert_eq!(
            codes(
                r"
async def pytest_generate_tests(metafunc): pass

class TestCases:
    def pytest_generate_tests(self, metafunc): pass
"
            ),
            vec!["pytest-hook", "pytest-hook"]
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
    assert request.cls is None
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
        assert list(request.node.iter_markers("slow"))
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
    fn accepts_anyio_marks_without_importing_source() {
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
        assert_eq!(findings.len(), 0);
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
