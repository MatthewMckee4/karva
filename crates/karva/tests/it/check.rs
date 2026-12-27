use insta_cmd::assert_cmd_snapshot;

use crate::common::TestContext;

#[test]
fn pytest_check_reads_source_without_importing_or_rewriting_it() {
    let context = TestContext::with_file(
        "test_safe.py",
        "raise RuntimeError('must not import')\n\ndef test_ok(): pass\n",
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
    return request.param

class TestGroup:
    @pt.mark.parametrize("x", [2], indirect=flag)
    def test_one(self, x): pass
"#,
    );
    assert_cmd_snapshot!(context.karva_command_in(context.root()).args(["check","--pytest",".","test_mixed.py"]), @"
    success: false
    exit_code: 1
    ----- stdout -----
    test_mixed.py:9: warning[pytest-indirect-parametrize]: Karva cannot determine whether this indirect argument enables fixture parameters.
      help: Use direct parameters or run this suite with pytest.
    test_mixed.py:6: warning[pytest-request-attribute]: `request.param` requires pytest's unsupported request API.
      help: Use an explicit Karva fixture or run this suite with pytest.
    test_mixed.py:9: warning[pytest-test-class]: Karva does not yet collect `test_one` inside test class `TestGroup`.
      help: Move this method to a module-level function or run it with pytest.
    3 pytest compatibility finding(s)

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
    test_more.py:1: warning[pytest-plugin]: This file declares pytest plugins, which Karva does not load.
      help: Check whether the plugin feature has a Karva equivalent.
    2 pytest compatibility finding(s)

    ----- stderr -----
    ");
}
