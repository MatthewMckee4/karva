//! Static checks for pytest features that Karva does not yet support.

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use camino::{Utf8Path, Utf8PathBuf};
use karva_python_semantic::{DecoratorBindings, is_fixture_function_with_bindings};
use ruff_python_ast::name::Name;
use ruff_python_ast::visitor::{Visitor, walk_expr};
use ruff_python_ast::{Expr, ExprCall, Number, PythonVersion, Stmt, StmtFunctionDef, UnaryOp};
use ruff_python_parser::{Mode, ParseOptions, parse_unchecked};
use ruff_source_file::LineIndex;
use ruff_text_size::{Ranged, TextRange, TextSize};

use crate::constants::module_constants;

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
    declarations: Vec<(Utf8PathBuf, usize, OptionDeclaration)>,
    reads: Vec<(String, CompatibilityFinding)>,
}

impl PytestCompatibility {
    /// Report possible providers without assuming pytest loaded a hook or plugin.
    pub fn findings(mut self, cwd: &Utf8Path) -> BTreeSet<CompatibilityFinding> {
        for (name, mut finding) in self.reads {
            let mut providers = Vec::new();
            let mut local = Vec::new();
            let mut local_provider = None;
            for (path, line, declaration) in &self.declarations {
                let kind = if path.file_name() == Some("conftest.py") {
                    if !path
                        .parent()
                        .is_some_and(|dir| finding.path.starts_with(dir))
                    {
                        continue;
                    }
                    local.push(declaration);
                    "conftest"
                } else {
                    "possible plugin"
                };
                if !declaration.names.contains(&name) {
                    continue;
                }
                let relative = path.strip_prefix(cwd).unwrap_or(path);
                let provider = format!("{kind} `{relative}:{line}`");
                if path.file_name() == Some("conftest.py") {
                    local_provider = Some(provider.clone());
                }
                providers.push(provider);
            }
            if let Some(provider) = local_provider
                && option_defaults(local).contains_key(name.as_str())
            {
                finding.is_guidance = true;
                finding.action = format!(
                    "Karva reads the declared default from {provider}. Set KARVA_PYTEST_OPTIONS to override it."
                );
            } else if !providers.is_empty() {
                finding.action = format!(
                    "Review matching pytest_addoption calls in {}. Set KARVA_PYTEST_OPTIONS for an explicit value. Karva does not run these hooks.",
                    providers.join(", ")
                );
            }
            self.findings.insert(finding);
        }
        self.findings
    }

    /// Only suppress the hook diagnostic when every statement is accounted for.
    fn supported_option_hook(&self, path: &Utf8Path, hook: &StmtFunctionDef) -> bool {
        hook.name.as_str() == "pytest_addoption"
            && path.file_name() == Some("conftest.py")
            && hook.body.iter().all(|stmt| {
                let Stmt::Expr(expr) = stmt else { return false };
                matches!(expr.value.as_ref(), Expr::StringLiteral(_))
                    || self.declarations.iter().any(|(file, _, declaration)| {
                        file == path
                            && declaration.start == expr.value.start()
                            && declaration.default.is_some()
                    })
            })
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

        let strings = OptionStrings::new(module.suite());
        self.declarations.extend(
            collect_declarations(&strings)
                .into_iter()
                .map(|d| (path.to_owned(), lines.line_index(d.start).get(), d)),
        );
        let mut bindings = DecoratorBindings::default();
        for statement in module.suite() {
            inspect_statement(path, &bindings, &lines, statement, false, &strings, self);
            bindings.update(statement);
        }
    }
}

/// A direct parser declaration. Unknown defaults still participate in conflicts.
#[derive(Debug)]
pub struct OptionDeclaration {
    names: BTreeSet<String>,
    default: Option<OptionDefault>,
    start: TextSize,
}

/// Scalar values that require no Python evaluation or type conversion.
#[derive(Debug)]
pub enum OptionDefault {
    None,
    Bool(bool),
    Int(i64),
    Float(f64),
    String(String),
}

/// Resolve all visible aliases together so a collision invalidates the entire declaration.
pub fn option_defaults<'a>(
    declarations: impl IntoIterator<Item = &'a OptionDeclaration>,
) -> BTreeMap<&'a str, &'a OptionDefault> {
    let declarations: Vec<_> = declarations.into_iter().collect();
    let mut seen = BTreeSet::new();
    let mut conflicts = BTreeSet::new();
    for declaration in &declarations {
        for name in &declaration.names {
            if !seen.insert(name) {
                conflicts.insert(name);
            }
        }
    }
    let mut defaults = BTreeMap::new();
    for declaration in declarations {
        if let Some(value) = &declaration.default
            && !declaration
                .names
                .iter()
                .any(|name| conflicts.contains(name))
        {
            for name in &declaration.names {
                defaults.insert(name.as_str(), value);
            }
        }
    }
    defaults
}

fn number_default(number: &Number, negative: bool) -> Option<OptionDefault> {
    match number {
        Number::Int(n) => {
            let n = n.as_i64()?;
            Some(OptionDefault::Int(if negative { -n } else { n }))
        }
        Number::Float(n) => Some(OptionDefault::Float(if negative { -n } else { *n })),
        Number::Complex { .. } => None,
    }
}

fn declared_default(call: &ExprCall) -> Option<OptionDefault> {
    let keyword = |name| call.arguments.find_keyword(name).map(|kw| &kw.value);
    let action = match keyword("action") {
        None => "store",
        Some(expr) => literal(expr)?,
    };
    if !matches!(action, "store" | "store_true" | "store_false") || keyword("required").is_some() {
        return None;
    }
    match keyword("default") {
        Some(Expr::BooleanLiteral(value)) => Some(OptionDefault::Bool(value.value)),
        Some(Expr::NoneLiteral(_)) => Some(OptionDefault::None),
        Some(Expr::NumberLiteral(value)) => number_default(&value.value, false),
        Some(Expr::UnaryOp(op)) if matches!(op.op, UnaryOp::USub | UnaryOp::UAdd) => {
            let Expr::NumberLiteral(value) = op.operand.as_ref() else {
                return None;
            };
            number_default(&value.value, op.op == UnaryOp::USub)
        }
        Some(Expr::StringLiteral(value)) if keyword("type").is_none() => {
            Some(OptionDefault::String(value.value.to_str().to_owned()))
        }
        None if action == "store_true" => Some(OptionDefault::Bool(false)),
        None if action == "store_false" => Some(OptionDefault::Bool(true)),
        _ => None,
    }
}

/// Extract defaults without importing the file or invoking the hook.
pub fn option_declarations(body: &[Stmt]) -> Vec<OptionDeclaration> {
    collect_declarations(&OptionStrings::new(body))
}

/// Only scan for rebindings when an option name actually references a constant.
struct OptionStrings<'a> {
    body: &'a [Stmt],
    constants: OnceCell<HashMap<Name, &'a str>>,
}

impl<'a> OptionStrings<'a> {
    fn new(body: &'a [Stmt]) -> Self {
        Self {
            body,
            constants: OnceCell::new(),
        }
    }

    fn resolve<'b>(&'b self, expr: &'b Expr) -> Option<&'b str> {
        if let Expr::Name(name) = expr {
            self.constants
                .get_or_init(|| module_constants(self.body, literal))
                .get(&name.id)
                .copied()
        } else {
            literal(expr)
        }
    }
}

fn collect_declarations(strings: &OptionStrings<'_>) -> Vec<OptionDeclaration> {
    let mut declarations = Vec::new();

    for stmt in strings.body {
        let Stmt::FunctionDef(hook) = stmt else {
            continue;
        };
        if hook.name.as_str() != "pytest_addoption" || !has_parameter(hook, "parser") {
            continue;
        }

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
            let mut flags = call
                .arguments
                .args
                .iter()
                .filter_map(|arg| strings.resolve(arg));
            let mut names = flags.clone().map(str::to_owned).collect::<BTreeSet<_>>();
            let static_arguments = flags.clone().count() == call.arguments.args.len()
                && call.arguments.keywords.iter().all(|kw| kw.arg.is_some());
            // pytest uses the first long flag, falling back to the first short flag.
            let destination = if let Some(dest) = call.arguments.find_keyword("dest") {
                strings.resolve(&dest.value).map(str::to_owned)
            } else if static_arguments {
                flags
                    .clone()
                    .find(|flag| flag.starts_with("--"))
                    .or_else(|| flags.next())
                    .map(|flag| flag.trim_start_matches('-').replace('-', "_"))
            } else {
                None
            };
            let default = if destination.is_some()
                && !hook.is_async
                && hook.decorator_list.is_empty()
                && static_arguments
                && !names.is_empty()
                && names
                    .iter()
                    .all(|flag| flag.starts_with('-') && !flag.trim_start_matches('-').is_empty())
            {
                declared_default(call)
            } else {
                None
            };
            names.extend(destination);
            declarations.push(OptionDeclaration {
                names,
                default,
                start: call.start(),
            });
        }
    }
    declarations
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
    strings: &OptionStrings<'_>,
    report: &mut PytestCompatibility,
) {
    match statement {
        Stmt::ClassDef(class) if class.name.starts_with("Test") && !is_disabled_class(class) => {
            let mut local = bindings.clone();
            for member in &class.body {
                if let Stmt::FunctionDef(method) = member {
                    inspect_statement(path, &local, lines, member, true, strings, report);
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
            } else if function.name.starts_with("pytest_")
                && !fixture
                && (in_class || !report.supported_option_hook(path, function))
            {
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
            if (has_parameter(function, "request") || has_parameter(function, "pytestconfig"))
                && (function.name.starts_with("test") || fixture)
            {
                RequestVisitor {
                    strings,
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

struct RequestVisitor<'a, 'module> {
    strings: &'a OptionStrings<'module>,
    path: &'a Utf8Path,
    lines: &'a LineIndex,
    report: &'a mut PytestCompatibility,
}

impl<'a> Visitor<'a> for RequestVisitor<'a, '_> {
    fn visit_expr(&mut self, expression: &'a Expr) {
        if let Expr::Call(call) = expression
            && let Expr::Attribute(method) = call.func.as_ref()
            && method.attr.as_str() == "getoption"
            && let Some(owner) = match method.value.as_ref() {
                Expr::Attribute(config)
                    if config.attr.as_str() == "config"
                        && request_owner(&config.value) == Some("request") =>
                {
                    Some("request.config")
                }
                Expr::Name(name) if name.id == "pytestconfig" => Some("pytestconfig"),
                _ => None,
            }
            && let Some(name) = call
                .arguments
                .find_argument_value("name", 0)
                .and_then(|expr| self.strings.resolve(expr))
        {
            let read = finding(
                self.path,
                "pytest-option",
                call.range(),
                format!("`{owner}.getoption` reads `{name}` from pytest configuration."),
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
    use rstest::rstest;
    use ruff_python_parser::parse_module;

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
        let mut reads: Vec<_> = report
            .findings(Utf8Path::new(""))
            .into_iter()
            .filter(|f| f.code == "pytest-option")
            .collect();
        reads.sort_by_key(|read| read.line);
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
    fn reports_only_unambiguous_local_defaults_as_guidance() {
        let mut findings = check_pytest_file(
            Utf8Path::new("conftest.py"),
            r#"
IMAGES: str = "--images"
def pytest_addoption(parser):
    parser.addoption("-I", IMAGES, action="store_true")
    parser.addoption("--first", dest="shared", default=1)
    parser.addoption("--second", dest="shared", default=2)

def test_images(pytestconfig):
    pytestconfig.getoption(IMAGES)
    pytestconfig.getoption("--first")
    pytestconfig.getoption("unknown")
"#,
            PythonVersion::PY312,
        );
        findings.sort_by_key(|finding| finding.line);
        assert_eq!(findings.len(), 3);
        assert!(findings[0].is_guidance);
        assert!(findings[0].message.contains("pytestconfig.getoption"));
        assert!(!findings[1].is_guidance);
        assert!(findings[1].action.contains("KARVA_PYTEST_OPTIONS"));
        assert!(!findings[2].is_guidance);
    }

    #[rstest]
    fn rejects_rebound_option_constants(
        #[values(
            "FLAG = '--other'",
            "if enabled: FLAG = '--other'",
            "del FLAG",
            "import FLAG.submodule",
            "from flags import *",
            "globals()[key] = '--other'",
            "def change():\n    global FLAG\n    FLAG = '--other'"
        )]
        rebinding: &str,
    ) {
        let source = format!(
            "FLAG = '--flag'\ndef pytest_addoption(parser):\n    parser.addoption(FLAG, action='store_true')\n{rebinding}\n"
        );
        let body = parse_module(&source).expect("valid source").into_suite();
        assert!(option_defaults(&option_declarations(&body)).is_empty());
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
