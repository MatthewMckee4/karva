use insta_cmd::assert_cmd_snapshot;

use crate::common::TestContext;

#[test]
fn pytest_check_reads_source_without_importing_or_rewriting_it() {
    let context = TestContext::with_file(
        "test_safe.py",
        "raise RuntimeError('must not import')\n\nclass TestGroup:\n    def test_ok(self, request): assert request.scope\n",
    );
    let original = context.read_file("test_safe.py");
    assert_cmd_snapshot!(context.karva_command_in(context.root()).args(["check", "--pytest"]), @"
    success: true
    exit_code: 0
    ----- stdout -----
    pytest compatibility check passed

    ----- stderr -----
    ");
    assert_eq!(context.read_file("test_safe.py"), original);
}

#[test]
fn pytest_check_reports_blockers_once_for_overlapping_paths() {
    let context = TestContext::with_file(
        "test_mixed.py",
        r#"
import pytest as pt

@pt.fixture(params=[1])
def dep(request):
    return request.config

class TestGroup:
    @pt.mark.parametrize("x", [2], indirect=True)
    def test_one(self, x): pass
"#,
    );
    assert_cmd_snapshot!(context.karva_command_in(context.root()).args(["check","--pytest",".","test_mixed.py"]), @"
    success: false
    exit_code: 1
    ----- stdout -----
    test_mixed.py:6: warning[pytest-request-attribute]: Karva does not support `request.config`.
      help: Use an explicit Karva fixture or run this suite with pytest.
    1 pytest compatibility finding(s)

    ----- stderr -----
    ");
}

#[test]
fn pytest_check_continues_after_non_utf8_source() {
    let context = TestContext::with_file("test_more.py", "pytest_plugins = ['example']\n");
    std::fs::write(
        context.root().join("test_other.py"),
        b"# coding: latin-1\n# \xff\n",
    )
    .expect("write latin-1 source");
    assert_cmd_snapshot!(context.karva_command_in(context.root()).args(["check","--pytest"]), @"
    success: false
    exit_code: 1
    ----- stdout -----
    test_other.py:1: warning[pytest-compatibility-encoding]: Karva could not inspect this non-UTF-8 file.
      help: Review the file manually or convert it to UTF-8.
    test_more.py:1: warning[pytest-plugin]: Karva only reads `pytest_plugins` in conftest.py.
      help: For fixtures, move the declaration to conftest.py or pass `--fixture-provider MODULE` to `uv run karva test`. Plugin hooks are unsupported.
    2 pytest compatibility finding(s)

    ----- stderr -----
    ");
}

#[test]
fn pytest_check_distinguishes_plugin_guidance_from_unsupported_hooks() {
    let context = TestContext::with_file(
        "conftest.py",
        "pytest_plugins: tuple[str, ...] = ('tests.fixtures',)\nraise RuntimeError('must not import')\n",
    );
    assert_cmd_snapshot!(context.karva_command_in(context.root()).args(["check", "--pytest"]), @"
    success: true
    exit_code: 0
    ----- stdout -----
    conftest.py:1: note[pytest-plugin]: Karva loads fixtures from `pytest_plugins` in conftest.py.
      help: Check whether the suite also needs plugin hooks. Karva does not run them.
    pytest compatibility check passed

    ----- stderr -----
    ");
    context.write_file(
        "test_cases.py",
        "def pytest_generate_tests(metafunc):\n    metafunc.config.getoption('backend')\n",
    );
    assert_cmd_snapshot!(context.karva_command_in(context.root()).args(["check", "--pytest"]), @"
    success: false
    exit_code: 1
    ----- stdout -----
    test_cases.py:2: warning[pytest-hook]: Karva does not provide `metafunc.config` in `pytest_generate_tests`.
      help: Generate cases without pytest configuration or run this suite with pytest.
    conftest.py:1: note[pytest-plugin]: Karva loads fixtures from `pytest_plugins` in conftest.py.
      help: Check whether the suite also needs plugin hooks. Karva does not run them.
    1 pytest compatibility finding(s)

    ----- stderr -----
    ");
}
