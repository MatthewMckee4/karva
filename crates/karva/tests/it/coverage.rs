use std::fs;

use indoc::indoc;
use insta_cmd::assert_cmd_snapshot;
use rstest::rstest;

use crate::common::TestContext;

#[rstest]
fn test_cov_child_processes(
    #[values("subprocess", "spawn", "exit", "exec", "failure")] method: &str,
    #[values(false, true)] branch: bool,
) {
    check_child_coverage(method, branch);
}

#[cfg(unix)]
#[rstest]
fn test_cov_unix_children(
    #[values("fork", "fork-setup", "term")] method: &str,
    #[values(false, true)] branch: bool,
) {
    check_child_coverage(method, branch);
}

fn check_child_coverage(method: &str, branch: bool) {
    let context = TestContext::with_files([
        (
            "karva.toml",
            "[profile.default.coverage]\ncontext = \"CI\"\n",
        ),
        (
            "target.py",
            "def run(flag):\n    if flag:\n        return 1\n    return 0\n",
        ),
        ("replacement.py", "from target import run\nrun(False)\n"),
        (
            "child.py",
            indoc! {r#"
            import os
            import signal
            import sys
            from target import run

            def child(flag, method):
                run(flag)
                if method == "exit":
                    os._exit(0)
                if method == "failure":
                    sys.exit(7)
                if method == "term":
                    os.kill(os.getpid(), signal.SIGTERM)
                if method == "exec":
                    os.execv(sys.executable, [sys.executable, "replacement.py"])

            if __name__ == "__main__":
                child(sys.argv[1] == "True", sys.argv[2])
        "#},
        ),
        (
            "test_child.py",
            &format!(
                r#"
import multiprocessing
import subprocess
import sys
import warnings
import karva
from child import child

@karva.fixture
def launch_during_setup():
    if {method:?} == "fork-setup":
        run_children("fork")

def test_children(launch_during_setup):
    if {method:?} != "fork-setup":
        run_children({method:?})

def run_children(method):
    if method in ("spawn", "fork"):
        warnings.filterwarnings("ignore", message="This process .* is multi-threaded", category=DeprecationWarning)
        ctx = multiprocessing.get_context(method)
        first = ctx.Process(target=child, args=(True, method))
        second = ctx.Process(target=child, args=(False, method))
        first.start()
        second.start()
        first.join()
        second.join()
        assert first.exitcode == second.exitcode == 0
        if method == "spawn" and sys.platform != "win32":
            # CPython's resource tracker inherits stderr and can outlive
            # both children. Join it before the worker drains its pipes.
            from multiprocessing import resource_tracker
            resource_tracker._resource_tracker._stop()
    else:
        first = subprocess.Popen([sys.executable, "child.py", "True", method], stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        second = subprocess.Popen([sys.executable, "child.py", "True" if method == "exec" else "False", method], stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        # On Windows exec starts a replacement process; pipe EOF waits for it too.
        assert first.communicate() == (b"", b"")
        assert second.communicate() == (b"", b"")
        expected = 7 if method == "failure" else (-15 if method == "term" else 0)
        assert first.returncode == second.returncode == expected
"#
            ),
        ),
    ]);
    let mut command = context.command_no_parallel();
    command.args([
        "--cov=target.py",
        "--cov-report=json:result.json",
        "--cov-context=test",
        "--status-level=none",
    ]);
    if branch {
        command.arg("--cov-branch");
    }
    assert_cmd_snapshot!(command, @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
    let report: serde_json::Value =
        serde_json::from_str(&context.read_file("result.json")).expect("coverage report");
    let file = &report["files"]["target.py"];
    assert_eq!(report["files"].as_object().expect("source files").len(), 1);
    assert_eq!(file["executed_lines"], serde_json::json!([1, 2, 3, 4]));
    assert_eq!(file["contexts"]["3"], serde_json::json!(["CI"]));
    assert_eq!(file["contexts"]["4"], serde_json::json!(["CI"]));
    if branch {
        assert_eq!(file["missing_branches"], serde_json::json!([]));
    }
}

#[test]
fn test_child_coverage_disabled_without_cov() {
    let context = TestContext::with_file(
        "test_child.py",
        indoc! {r#"
        import subprocess
        import sys

        def test_disabled():
            subprocess.run([sys.executable, "-c", "import os; assert 'KARVA_COVERAGE_BOOTSTRAP' not in os.environ"], check=True)
    "#},
    );
    assert_cmd_snapshot!(context.command_no_parallel().arg("--status-level=none"), @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_cov_children_preserve_startup_and_source_roots_after_chdir() {
    let context = TestContext::with_files([
        ("target.py", "value = 42\n"),
        ("nested/.keep", ""),
        (
            "startup/sitecustomize.py",
            "import os\nos.environ['APP_SITE_PID'] = str(os.getpid())\n",
        ),
        (
            "test_child.py",
            indoc! {r#"
            import subprocess
            import sys

            def test_startup():
                subprocess.run([sys.executable, "-c", "import os, runpy, sys; assert os.environ['APP_SITE_PID'] == str(os.getpid()); assert 'coverage' not in sys.modules; assert 'pytest_cov' not in sys.modules; runpy.run_path('../target.py')"], cwd="nested", check=True)
        "#},
        ),
    ]);
    assert_cmd_snapshot!(context.command_no_parallel()
        .env("PYTHONPATH", context.root().join("startup"))
        .args(["--cov=target.py", "--cov-fail-under=100", "--status-level=none", "--cov-report=json:result.json"]), @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_no_cov_no_coverage_table() {
    let context = TestContext::with_file(
        "test_simple.py",
        r"
def test_one():
    assert 1 + 1 == 2
",
    );

    assert_cmd_snapshot!(
        context.command_no_parallel()
            .arg("--status-level=none")
            .arg("test_simple.py"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    "
    );
}

#[rstest::rstest]
fn test_cov_annotation_only_local_declaration(#[values(false, true)] branch: bool) {
    let context = TestContext::with_files([
        (
            "example.py",
            indoc! {r#"
                def make_value():
                    value: str
                    value = "hello"
                    return value
            "#},
        ),
        (
            "tests/test_example.py",
            indoc! {r#"
                from example import make_value

                def test_value():
                    assert make_value() == "hello"
            "#},
        ),
    ]);

    let mut command = context.command_no_parallel();
    command
        .arg("--cov=example.py")
        .arg("--cov-report=term-missing")
        .arg("--cov-report=json:karva.json")
        .arg("--cov-fail-under=100")
        .arg("--status-level=none")
        .arg("tests");
    if branch {
        command.arg("--cov-branch");
    }

    let mut settings = insta::Settings::clone_current();
    settings.set_snapshot_suffix(if branch { "branch" } else { "line" });
    let _guard = settings.bind_to_scope();
    if branch {
        assert_cmd_snapshot!(command, @"
        success: true
        exit_code: 0
        ----- stdout -----
        ────────────
             Summary [TIME] 1 test run: 1 passed, 0 skipped

        Name         Stmts   Miss   Branch   BrPart   Cover   Missing
        [LONG-LINE]
        example.py       3      0        0        0    100%
        [LONG-LINE]
        TOTAL            3      0        0        0    100%

        ----- stderr -----
        ");
    } else {
        assert_cmd_snapshot!(command, @"
        success: true
        exit_code: 0
        ----- stdout -----
        ────────────
             Summary [TIME] 1 test run: 1 passed, 0 skipped

        Name         Stmts   Miss   Cover   Missing
        [LONG-LINE]
        example.py       3      0    100%
        [LONG-LINE]
        TOTAL            3      0    100%

        ----- stderr -----
        ");
    }
    insta::assert_snapshot!(context.read_file("karva.json"));
}

#[test]
fn test_cov_control_flow() {
    let context = TestContext::with_file(
        "test_control.py",
        r"
def both_branches(x):
    if x > 0:
        return 'pos'
    return 'neg'

def with_loop(n):
    total = 0
    for i in range(n):
        total += i
    return total

def with_try():
    try:
        return 'ok'
    except Exception:
        return 'err'

def test_pos():
    assert both_branches(1) == 'pos'
    assert with_loop(2) == 1
    assert with_try() == 'ok'
",
    );

    assert_cmd_snapshot!(
        context.command_no_parallel()
            .arg("--cov")
            .arg("--status-level=none")
            .arg("test_control.py"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    Name              Stmts   Miss   Cover
    [LONG-LINE]
    test_control.py      18      3     83%
    [LONG-LINE]
    TOTAL                18      3     83%

    ----- stderr -----
    "
    );
}

#[test]
fn test_cov_branch_reports_partial_branch() {
    let context = TestContext::with_file(
        "test_branch.py",
        r"
def choose(flag):
    if flag:
        return 'yes'
    return 'no'

def test_yes():
    assert choose(True) == 'yes'
",
    );

    assert_cmd_snapshot!(
        context.command_no_parallel()
            .arg("--cov")
            .arg("--cov-branch")
            .arg("--cov-report=term-missing")
            .arg("--status-level=none")
            .arg("test_branch.py"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    Name             Stmts   Miss   Branch   BrPart   Cover   Missing
    [LONG-LINE]
    test_branch.py       6      1        2        1     75%   5, 3->5
    [LONG-LINE]
    TOTAL                6      1        2        1     75%

    ----- stderr -----
    "
    );
}

#[test]
fn test_cov_honors_builtin_and_configured_partial_branches() {
    let context = TestContext::with_files([
        (
            "pyproject.toml",
            r#"
[tool.karva.profile.default.coverage]
sources = [""]
branch = true
partial-branches = ["if custom_flag:"]
"#,
        ),
        (
            "test_partial_branches.py",
            r"
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    if unavailable:
        value = 1

def placeholder():
    ...

def pragma_choice(flag):
    if flag:  # pragma: no branch
        return 1
    return 0

def configured_choice(custom_flag):
    if custom_flag:
        return 1
    return 0

def test_true_choices():
    assert pragma_choice(True) == 1
    assert configured_choice(True) == 1
",
        ),
    ]);

    assert_cmd_snapshot!(
        context.command_no_parallel()
            .arg("--cov-report=term-missing")
            .arg("--status-level=none")
            .arg("test_partial_branches.py"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    Name                       Stmts   Miss   Branch   BrPart   Cover   Missing
    [LONG-LINE]
    test_partial_branches.py      13      2        4        0     88%   14, 19
    [LONG-LINE]
    TOTAL                         13      2        4        0     88%

    ----- stderr -----
    "
    );
}

#[test]
fn test_cov_branch_json_reports_branch_arcs() {
    let context = TestContext::with_file(
        "test_branch_json.py",
        r"
def choose(flag):
    if flag:
        return 'yes'
    return 'no'

def test_yes():
    assert choose(True) == 'yes'
",
    );

    assert_cmd_snapshot!(
        context.command_no_parallel()
            .arg("--cov")
            .arg("--cov-branch")
            .arg("--cov-report=json")
            .arg("--status-level=none")
            .arg("test_branch_json.py"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    "
    );

    let json = context.read_file("coverage.json");
    insta::assert_snapshot!(json, @r#"
    {
      "meta": {
        "format": 2,
        "version": "karva"
      },
      "files": {
        "test_branch_json.py": {
          "executed_lines": [
            2,
            3,
            4,
            7,
            8
          ],
          "summary": {
            "covered_lines": 5,
            "num_statements": 6,
            "percent_covered": 75.0,
            "missing_lines": [
              5
            ],
            "excluded_lines": [],
            "num_branches": 2,
            "num_partial_branches": 1,
            "covered_branches": 1,
            "missing_branches": 1,
            "percent_branches_covered": 50.0
          },
          "missing_lines": [
            5
          ],
          "excluded_lines": [],
          "executed_branches": [
            [
              3,
              4
            ]
          ],
          "missing_branches": [
            [
              3,
              5
            ]
          ]
        }
      },
      "totals": {
        "covered_lines": 5,
        "num_statements": 6,
        "percent_covered": 75.0,
        "num_branches": 2,
        "num_partial_branches": 1,
        "covered_branches": 1,
        "missing_branches": 1,
        "percent_branches_covered": 50.0
      }
    }
    "#);
}

#[test]
fn test_cov_branch_can_be_enabled_from_config() {
    let context = TestContext::with_files([
        (
            "karva.toml",
            r#"
[profile.default.coverage]
sources = [""]
branch = true
"#,
        ),
        (
            "test_branch_config.py",
            r"
def choose(flag):
    if flag:
        return 'yes'
    return 'no'

def test_yes():
    assert choose(True) == 'yes'
",
        ),
    ]);

    assert_cmd_snapshot!(
        context.command_no_parallel()
            .arg("--cov-report=term-missing")
            .arg("--status-level=none")
            .arg("test_branch_config.py"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    Name                    Stmts   Miss   Branch   BrPart   Cover   Missing
    [LONG-LINE]
    test_branch_config.py       6      1        2        1     75%   5, 3->5
    [LONG-LINE]
    TOTAL                       6      1        2        1     75%

    ----- stderr -----
    "
    );
}

#[test]
fn test_cov_honors_coverage_py_exclusion_patterns() {
    let context = TestContext::with_files([
        (
            "pyproject.toml",
            r#"
[tool.karva.profile.default.coverage]
sources = [""]
branch = true

[tool.coverage.report]
exclude_lines = ["if TYPE_CHECKING:", "@overload"]
"#,
        ),
        (
            "test_excluded.py",
            r"
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    import unavailable_at_runtime

def covered():
    return 1

def test_covered():
    assert covered() == 1
",
        ),
    ]);

    assert_cmd_snapshot!(
        context.command_no_parallel()
            .arg("--cov-report=term-missing")
            .arg("--cov-fail-under=100")
            .arg("--status-level=none")
            .arg("test_excluded.py"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    Name               Stmts   Miss   Branch   BrPart   Cover   Missing
    [LONG-LINE]
    test_excluded.py       5      0        0        0    100%
    [LONG-LINE]
    TOTAL                  5      0        0        0    100%

    ----- stderr -----
    "
    );

    assert_cmd_snapshot!(context.coverage("report").arg("--show-missing"), @"
    success: true
    exit_code: 0
    ----- stdout -----

    Name               Stmts   Miss   Branch   BrPart   Cover   Missing
    [LONG-LINE]
    test_excluded.py       5      0        0        0    100%
    [LONG-LINE]
    TOTAL                  5      0        0        0    100%

    ----- stderr -----
    ");
}

#[test]
fn test_cov_rejects_invalid_exclusion_pattern() {
    let context = TestContext::with_files([
        (
            "pyproject.toml",
            r#"
[tool.karva.profile.default.coverage]
sources = [""]

[tool.coverage.report]
exclude_lines = ["("]
"#,
        ),
        (
            "test_example.py",
            indoc! {r"
                def test_example():
                    assert True
            "},
        ),
    ]);

    assert_cmd_snapshot!(
        context.command_no_parallel().arg("test_example.py"),
        @r#"
    success: false
    exit_code: 2
    ----- stdout -----

    ----- stderr -----
    karva failed
      Cause: <temp_dir>/pyproject.toml is not a valid `pyproject.toml`
      Cause: TOML parse error at line 6, column 17
      |
    6 | exclude_lines = ["("]
      |                 ^^^^^
    invalid coverage exclusion pattern `(`: regex parse error:
        (
        ^
    error: unclosed group
    "#
    );
}

#[test]
fn test_cov_saves_on_test_failure() {
    let context = TestContext::with_file(
        "test_failing.py",
        r"
def helper():
    return 1

def test_pass():
    assert helper() == 1

def test_fail():
    assert helper() == 999
",
    );

    assert_cmd_snapshot!(
        context.command_no_parallel()
            .arg("--cov")
            .arg("--status-level=none")
            .arg("--final-status-level=none")
            .arg("test_failing.py"),
        @"
    success: false
    exit_code: 1
    ----- stdout -----

    Name              Stmts   Miss   Cover
    [LONG-LINE]
    test_failing.py       6      0    100%
    [LONG-LINE]
    TOTAL                 6      0    100%

    ----- stderr -----
    "
    );
}

#[test]
fn test_no_cov_on_fail_skips_reports_but_saves_native_data() {
    let context = TestContext::with_file(
        "test_failing.py",
        r"
def helper():
    return 1

def test_fail():
    assert helper() == 999
",
    );

    assert_cmd_snapshot!(
        context.command_no_parallel()
            .arg("--cov")
            .arg("--cov-report=xml")
            .arg("--no-cov-on-fail")
            .arg("--status-level=none")
            .arg("--final-status-level=none")
            .arg("test_failing.py"),
        @"
    success: false
    exit_code: 1
    ----- stdout -----

    ----- stderr -----
    "
    );

    assert!(context.root().join(".karva/coverage/data.json").is_file());
    assert!(!context.root().join("coverage.xml").exists());
}

#[test]
fn test_cov_multiple_sources() {
    let context = TestContext::with_files([
        ("pkg_a/__init__.py", ""),
        (
            "pkg_a/code.py",
            indoc! {r"
                def a():
                    return 1
            "},
        ),
        ("pkg_b/__init__.py", ""),
        (
            "pkg_b/code.py",
            indoc! {r"
                def b():
                    return 2
            "},
        ),
        ("pkg_c/__init__.py", ""),
        (
            "pkg_c/code.py",
            indoc! {r"
                def c():
                    return 3
            "},
        ),
        (
            "test_multi.py",
            r"
from pkg_a.code import a
from pkg_b.code import b
from pkg_c.code import c

def test_all():
    assert a() + b() + c() == 6
",
        ),
    ]);

    assert_cmd_snapshot!(
        context.command_no_parallel()
            .arg("--cov=pkg_a")
            .arg("--cov=pkg_b")
            .arg("--status-level=none")
            .arg("test_multi.py"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    Name            Stmts   Miss   Cover
    [LONG-LINE]
    pkg_a/code.py       2      0    100%
    pkg_b/code.py       2      0    100%
    [LONG-LINE]
    TOTAL               4      0    100%

    ----- stderr -----
    "
    );
}

#[test]
fn test_cov_resolves_importable_sources() {
    let context = TestContext::with_files([
        ("external_one/example_module.py", "value = 1\n"),
        (
            "external_one/example_package/__init__.py",
            "from .used import value\n",
        ),
        ("external_one/example_package/used.py", "value = 2\n"),
        ("external_one/example_package/unused.py", "value = 3\n"),
        ("external_one/namespace_pkg/one.py", "one = 1\n"),
        ("external_two/namespace_pkg/two.py", "two = 2\n"),
        (
            "test_importable.py",
            r"
from example_module import value as module_value
from example_package import value as package_value
from namespace_pkg.one import one
from namespace_pkg.two import two

def test_values():
    assert module_value + package_value + one + two == 6
",
        ),
    ]);
    let python_path = std::env::join_paths([
        context.root().join("external_one"),
        context.root().join("external_two"),
    ])
    .expect("valid Python path");

    assert_cmd_snapshot!(
        context.command_no_parallel()
            .env("PYTHONPATH", python_path)
            .arg("--cov=example_module")
            .arg("--cov=example_package")
            .arg("--cov=namespace_pkg")
            .arg("--cov-report=term-missing")
            .arg("--status-level=none")
            .arg("test_importable.py"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    Name                                       Stmts   Miss   Cover   Missing
    [LONG-LINE]
    external_one/example_module.py                 1      0    100%
    external_one/example_package/__init__.py       1      0    100%
    external_one/example_package/unused.py         1      1      0%   1
    external_one/example_package/used.py           1      0    100%
    external_one/namespace_pkg/one.py              1      0    100%
    external_two/namespace_pkg/two.py              1      0    100%
    [LONG-LINE]
    TOTAL                                          6      1     83%

    ----- stderr -----
    "
    );
}

#[test]
fn test_cov_reports_unresolved_importable_source() {
    let context = TestContext::with_file(
        "test_example.py",
        indoc! {r"
            def test_example():
                assert True
        "},
    );

    assert_cmd_snapshot!(
        context.command_no_parallel()
            .arg("--cov=does_not_exist")
            .arg("--status-level=none")
            .arg("test_example.py"),
        @"
    success: false
    exit_code: 1
    ----- stdout -----

    diagnostics:

    error[failed-to-start-coverage]: Failed to start coverage measurement: coverage source `does_not_exist` was not found as path `<temp_dir>/does_not_exist` or as an importable module

    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    "
    );
}

#[test]
fn test_cov_basic() {
    let context = TestContext::with_file(
        "test_covered.py",
        r"
def add(a, b):
    return a + b

def test_add():
    assert add(1, 2) == 3
",
    );

    assert_cmd_snapshot!(
        context.command_no_parallel()
            .arg("--cov")
            .arg("--status-level=none")
            .arg("test_covered.py"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    Name              Stmts   Miss   Cover
    [LONG-LINE]
    test_covered.py       4      0    100%
    [LONG-LINE]
    TOTAL                 4      0    100%

    ----- stderr -----
    "
    );
}

#[test]
fn test_cov_tracks_timed_test_thread() {
    let context = TestContext::with_file(
        "test_timed.py",
        r"
def covered():
    return 1

def test_covered():
    assert covered() == 1
",
    );

    assert_cmd_snapshot!(
        context
            .command_no_parallel()
            .arg("--cov")
            .arg("--timeout=60")
            .arg("--status-level=none")
            .arg("test_timed.py"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    Name            Stmts   Miss   Cover
    [LONG-LINE]
    test_timed.py       4      0    100%
    [LONG-LINE]
    TOTAL               4      0    100%

    ----- stderr -----
    "
    );
}

#[test]
fn test_cov_partial() {
    let context = TestContext::with_file(
        "test_partial.py",
        r"
def covered():
    return 1

def uncovered():
    return 2

def test_only_covered():
    assert covered() == 1
",
    );

    assert_cmd_snapshot!(
        context.command_no_parallel()
            .arg("--cov")
            .arg("--status-level=none")
            .arg("test_partial.py"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    Name              Stmts   Miss   Cover
    [LONG-LINE]
    test_partial.py       6      1     83%
    [LONG-LINE]
    TOTAL                 6      1     83%

    ----- stderr -----
    "
    );
}

#[test]
fn test_cov_renders_multiple_reports_from_one_run() {
    let context = TestContext::with_file(
        "test_partial.py",
        r"
def covered():
    return 1

def uncovered():
    return 2

def test_only_covered():
    assert covered() == 1
",
    );

    assert_cmd_snapshot!(
        context.command_no_parallel()
            .arg("--cov")
            .arg("--cov-report=term-missing")
            .arg("--cov-report=html:build/htmlcov")
            .arg("--cov-report=xml:build/coverage.xml")
            .arg("--cov-report=json:build/coverage.json")
            .arg("--cov-report=lcov:build/coverage.lcov")
            .arg("--status-level=none")
            .arg("test_partial.py"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    Name              Stmts   Miss   Cover   Missing
    [LONG-LINE]
    test_partial.py       6      1     83%   6
    [LONG-LINE]
    TOTAL                 6      1     83%

    ----- stderr -----
    "
    );

    assert!(context.root().join(".karva/coverage/data.json").is_file());
    assert!(context.root().join("build/htmlcov/index.html").is_file());
    assert!(
        context
            .read_file("build/coverage.xml")
            .contains(r#"lines-valid="6" lines-covered="5""#)
    );
    assert!(
        context
            .read_file("build/coverage.json")
            .contains(r#""covered_lines": 5"#)
    );
    assert!(
        context
            .read_file("build/coverage.lcov")
            .contains("LF:6\nLH:5")
    );
}

#[test]
fn test_cov_report_failure_does_not_block_other_reports() {
    let context = TestContext::with_files([
        (
            "test_covered.py",
            indoc! {r"
                def test_pass():
                    assert True
            "},
        ),
        ("blocked", "not a directory"),
    ]);

    assert_cmd_snapshot!(
        context.command_no_parallel()
            .arg("--cov")
            .arg("--cov-report=xml:blocked/coverage.xml")
            .arg("--cov-report=json:build/coverage.json")
            .arg("--status-level=none")
            .arg("test_covered.py"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ERROR Coverage xml report failed: failed to create coverage output directory <temp_dir>/blocked: failed to create directory `<temp_dir>/blocked`: [FILE EXISTS]
    "
    );

    assert!(context.root().join(".karva/coverage/data.json").is_file());
    assert!(context.root().join("build/coverage.json").is_file());
}

#[test]
fn test_cov_report_term_missing() {
    let context = TestContext::with_file(
        "test_missing.py",
        r"
def covered():
    return 1

def uncovered_a():
    return 2

def uncovered_b():
    x = 3
    y = 4
    return x + y

def test_only_covered():
    assert covered() == 1
",
    );

    assert_cmd_snapshot!(
        context.command_no_parallel()
            .arg("--cov")
            .arg("--cov-report=term-missing")
            .arg("--status-level=none")
            .arg("test_missing.py"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    Name              Stmts   Miss   Cover   Missing
    [LONG-LINE]
    test_missing.py      10      4     60%   6, 9-11
    [LONG-LINE]
    TOTAL                10      4     60%

    ----- stderr -----
    "
    );
}

#[test]
fn test_cov_report_term_default_no_missing_column() {
    let context = TestContext::with_file(
        "test_partial.py",
        r"
def covered():
    return 1

def uncovered():
    return 2

def test_only_covered():
    assert covered() == 1
",
    );

    assert_cmd_snapshot!(
        context.command_no_parallel()
            .arg("--cov")
            .arg("--cov-report=term")
            .arg("--status-level=none")
            .arg("test_partial.py"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    Name              Stmts   Miss   Cover
    [LONG-LINE]
    test_partial.py       6      1     83%
    [LONG-LINE]
    TOTAL                 6      1     83%

    ----- stderr -----
    "
    );
}

#[test]
fn test_cov_report_xml_writes_default_file() {
    let context = TestContext::with_file(
        "test_partial.py",
        r"
def covered():
    return 1

def uncovered():
    return 2

def test_only_covered():
    assert covered() == 1
",
    );

    assert_cmd_snapshot!(
        context
            .command_no_parallel()
            .arg("--cov")
            .arg("--cov-report=xml")
            .arg("--status-level=none")
            .arg("test_partial.py"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    "
    );

    insta::assert_snapshot!(context.read_file("coverage.xml"), @r#"
    <?xml version="1.0" ?>
    <coverage version="1.0" timestamp="[TIMESTAMP]" lines-valid="6" lines-covered="5" line-rate="0.8333" branches-covered="0" branches-valid="0" branch-rate="0.0000" complexity="0.0">
      <sources>
        <source>.</source>
      </sources>
      <packages>
        <package name="." line-rate="0.8333" branch-rate="0.0000" complexity="0.0">
          <classes>
            <class name="test_partial.py" filename="test_partial.py" line-rate="0.8333" branch-rate="0.0000" complexity="0.0">
              <methods/>
              <lines>
                <line number="2" hits="1" branch="false"/>
                <line number="3" hits="1" branch="false"/>
                <line number="5" hits="1" branch="false"/>
                <line number="6" hits="0" branch="false"/>
                <line number="8" hits="1" branch="false"/>
                <line number="9" hits="1" branch="false"/>
              </lines>
            </class>
          </classes>
        </package>
      </packages>
    </coverage>
    "#);
}

#[test]
fn test_cov_report_xml_with_custom_path_from_config() {
    let context = TestContext::with_files([
        (
            "karva.toml",
            r#"
[profile.default.coverage]
sources = [""]
report = "xml"
report-path = "build/coverage.xml"
"#,
        ),
        (
            "test_partial.py",
            r"
def covered():
    return 1

def uncovered():
    return 2

def test_only_covered():
    assert covered() == 1
",
        ),
    ]);

    assert_cmd_snapshot!(
        context
            .command_no_parallel()
            .arg("--status-level=none")
            .arg("test_partial.py"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    "
    );

    insta::assert_snapshot!(context.read_file("build/coverage.xml"), @r#"
    <?xml version="1.0" ?>
    <coverage version="1.0" timestamp="[TIMESTAMP]" lines-valid="6" lines-covered="5" line-rate="0.8333" branches-covered="0" branches-valid="0" branch-rate="0.0000" complexity="0.0">
      <sources>
        <source>.</source>
      </sources>
      <packages>
        <package name="." line-rate="0.8333" branch-rate="0.0000" complexity="0.0">
          <classes>
            <class name="test_partial.py" filename="test_partial.py" line-rate="0.8333" branch-rate="0.0000" complexity="0.0">
              <methods/>
              <lines>
                <line number="2" hits="1" branch="false"/>
                <line number="3" hits="1" branch="false"/>
                <line number="5" hits="1" branch="false"/>
                <line number="6" hits="0" branch="false"/>
                <line number="8" hits="1" branch="false"/>
                <line number="9" hits="1" branch="false"/>
              </lines>
            </class>
          </classes>
        </package>
      </packages>
    </coverage>
    "#);
}

#[test]
fn test_cov_report_json_writes_default_file() {
    let context = TestContext::with_file(
        "test_partial.py",
        r"
def covered():
    return 1

def uncovered():
    return 2

def test_only_covered():
    assert covered() == 1
",
    );

    assert_cmd_snapshot!(
        context
            .command_no_parallel()
            .arg("--cov")
            .arg("--cov-report=json")
            .arg("--status-level=none")
            .arg("test_partial.py"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    "
    );

    let json = context.read_file("coverage.json");
    insta::assert_snapshot!(json, @r#"
    {
      "meta": {
        "format": 2,
        "version": "karva"
      },
      "files": {
        "test_partial.py": {
          "executed_lines": [
            2,
            3,
            5,
            8,
            9
          ],
          "summary": {
            "covered_lines": 5,
            "num_statements": 6,
            "percent_covered": 83.33333333333334,
            "missing_lines": [
              6
            ],
            "excluded_lines": []
          },
          "missing_lines": [
            6
          ],
          "excluded_lines": []
        }
      },
      "totals": {
        "covered_lines": 5,
        "num_statements": 6,
        "percent_covered": 83.33333333333334
      }
    }
    "#);
}

#[test]
fn test_cov_context_test_records_json_contexts() {
    let context = TestContext::with_files([
        (
            "src/app.py",
            indoc! {r"
                def shared():
                    value = 1
                    return value

                def only_one():
                    return shared() + 1

                def only_two():
                    return shared() + 2
            "},
        ),
        (
            "test_context.py",
            r"
import sys, os
sys.path.insert(0, os.path.dirname(__file__))
from src.app import only_one, only_two

def test_one():
    assert only_one() == 2

def test_two():
    assert only_two() == 3
",
        ),
    ]);

    assert_cmd_snapshot!(
        context
            .command_no_parallel()
            .arg("--cov=src")
            .arg("--cov-context=test")
            .arg("--cov-report=json")
            .arg("--status-level=none")
            .arg("test_context.py"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    "
    );

    let json = context.read_file("coverage.json");
    insta::assert_snapshot!(json, @r#"
    {
      "meta": {
        "format": 2,
        "version": "karva",
        "show_contexts": true
      },
      "files": {
        "src/app.py": {
          "executed_lines": [
            1,
            2,
            3,
            5,
            6,
            8,
            9
          ],
          "summary": {
            "covered_lines": 7,
            "num_statements": 7,
            "percent_covered": 100.0,
            "missing_lines": [],
            "excluded_lines": []
          },
          "missing_lines": [],
          "excluded_lines": [],
          "contexts": {
            "1": [
              "session"
            ],
            "2": [
              "test_context::test_one|run",
              "test_context::test_two|run"
            ],
            "3": [
              "test_context::test_one|run",
              "test_context::test_two|run"
            ],
            "5": [
              "session"
            ],
            "6": [
              "test_context::test_one|run"
            ],
            "8": [
              "session"
            ],
            "9": [
              "test_context::test_two|run"
            ]
          }
        }
      },
      "totals": {
        "covered_lines": 7,
        "num_statements": 7,
        "percent_covered": 100.0
      }
    }
    "#);
}

#[test]
fn test_cov_context_records_static_test_phases_and_filters_reports() {
    let context = TestContext::with_files([
        (
            "karva.toml",
            r#"
[profile.default.coverage]
sources = ["src"]
context = "python=3.14"
"#,
        ),
        (
            "src/app.py",
            r"
def setup_value():
    return 1

def run_value(value):
    return value

def teardown_value():
    return None
",
        ),
        (
            "test_context_phases.py",
            r#"
import karva
import pytest
from src.app import run_value, setup_value, teardown_value

@karva.fixture
def lifecycle():
    setup_value()
    yield
    teardown_value()

@karva.tags.parametrize("value", [
    pytest.param(1, id="one"),
    pytest.param(2, id="two"),
])
def test_phase(lifecycle, value):
    assert run_value(value) == value
"#,
        ),
    ]);

    assert_cmd_snapshot!(
        context.command().args([
            "--num-workers=2",
            "--cov-context=test",
            "--cov-report=json",
            "--status-level=none",
            "test_context_phases.py",
        ]),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    "
    );

    insta::assert_snapshot!(context.read_file("coverage.json"), @r#"
    {
      "meta": {
        "format": 2,
        "version": "karva",
        "show_contexts": true
      },
      "files": {
        "src/app.py": {
          "executed_lines": [
            2,
            3,
            5,
            6,
            8,
            9
          ],
          "summary": {
            "covered_lines": 6,
            "num_statements": 6,
            "percent_covered": 100.0,
            "missing_lines": [],
            "excluded_lines": []
          },
          "missing_lines": [],
          "excluded_lines": [],
          "contexts": {
            "2": [
              "python=3.14|session"
            ],
            "3": [
              "python=3.14|test_context_phases::test_phase(one)|setup",
              "python=3.14|test_context_phases::test_phase(two)|setup"
            ],
            "5": [
              "python=3.14|session"
            ],
            "6": [
              "python=3.14|test_context_phases::test_phase(one)|run",
              "python=3.14|test_context_phases::test_phase(two)|run"
            ],
            "8": [
              "python=3.14|session"
            ],
            "9": [
              "python=3.14|test_context_phases::test_phase(one)|teardown",
              "python=3.14|test_context_phases::test_phase(two)|teardown"
            ]
          }
        }
      },
      "totals": {
        "covered_lines": 6,
        "num_statements": 6,
        "percent_covered": 100.0
      }
    }
    "#);

    assert_cmd_snapshot!(
        context
            .coverage("report")
            .args(["--contexts", r"\|setup$", "--format", "total"]),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    17

    ----- stderr -----
    "
    );
}

#[test]
fn test_cov_context_keeps_failed_retry_lines() {
    let context = TestContext::with_files([
        (
            "src/app.py",
            indoc! {r"
                def first_path():
                    return 1

                def second_path():
                    return 2
            "},
        ),
        (
            "test_retry.py",
            r#"
import os
from src.app import first_path, second_path

def test_flaky():
    if os.environ["KARVA_ATTEMPT"] == "1":
        assert first_path() == 0
    assert second_path() == 2
"#,
        ),
    ]);

    assert_cmd_snapshot!(
        context
            .command_no_parallel()
            .args([
                "--cov=src",
                "--cov-context=test",
                "--cov-report=json",
                "--retry=1",
                "--status-level=none",
                "test_retry.py",
            ]),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed (1 flaky), 0 skipped
       FLAKY 2/2 [TIME] test_retry::test_flaky

    ----- stderr -----
    "
    );

    let json = context.read_file("coverage.json");
    insta::assert_snapshot!(json, @r#"
    {
      "meta": {
        "format": 2,
        "version": "karva",
        "show_contexts": true
      },
      "files": {
        "src/app.py": {
          "executed_lines": [
            1,
            2,
            4,
            5
          ],
          "summary": {
            "covered_lines": 4,
            "num_statements": 4,
            "percent_covered": 100.0,
            "missing_lines": [],
            "excluded_lines": []
          },
          "missing_lines": [],
          "excluded_lines": [],
          "contexts": {
            "1": [
              "session"
            ],
            "2": [
              "test_retry::test_flaky|run"
            ],
            "4": [
              "session"
            ],
            "5": [
              "test_retry::test_flaky|run"
            ]
          }
        }
      },
      "totals": {
        "covered_lines": 4,
        "num_statements": 4,
        "percent_covered": 100.0
      }
    }
    "#);
}

#[test]
fn test_cov_context_attributes_repeated_lines_to_every_context() {
    let context = TestContext::with_files([
        (
            "src/app.py",
            indoc! {r"
                def total(count):
                    result = 0
                    for value in range(count):
                        result += value
                    return result

                def batches():
                    while True:
                        for value in range(3):
                            value += 1
                        yield value
            "},
        ),
        (
            "test_repeated.py",
            indoc! {r"
                import threading

                import karva
                from src.app import batches, total

                suspended = batches()

                @karva.fixture
                def lifecycle():
                    total(3)
                    yield
                    total(3)

                @karva.tags.parametrize('count', [50, 1])
                def test_loop(count):
                    total(count)

                def test_fixture(lifecycle):
                    pass

                @karva.tags.parametrize('step', [1, 2])
                def test_suspended(step):
                    next(suspended)

                @karva.tags.parametrize('count', [50, 1])
                def test_thread(count):
                    thread = threading.Thread(target=total, args=(count,))
                    thread.start()
                    thread.join()

                def test_failed():
                    assert total(3) == 0
            "},
        ),
    ]);

    assert_cmd_snapshot!(context.command_no_parallel().args([
        "--cov=src",
        "--cov-context=test",
        "--cov-report=json",
        "--status-level=none",
        "test_repeated.py",
    ]), @"
    success: false
    exit_code: 1
    ----- stdout -----

    failures:

    test_repeated::test_failed:

    error[test-failure]: Test `test_failed` failed
      --> test_repeated.py:31:5
       |
    31 | def test_failed():
       |     ^^^^^^^^^^^
    info: Test failed here
      --> test_repeated.py:32:5
       |
    32 |     assert total(3) == 0
       |     ^^^^^^^^^^^^^^^^^^^^
    info: Evaluated values:
      total(3) = 3

    ────────────
         Summary [TIME] 8 tests run: 7 passed, 1 failed, 0 skipped

    ----- stderr -----
    ");

    let report: serde_json::Value =
        serde_json::from_str(&context.read_file("coverage.json")).expect("coverage report");
    let contexts = &report["files"]["src/app.py"]["contexts"];
    let contexts = serde_json::to_string_pretty(contexts).expect("JSON contexts");
    insta::assert_snapshot!(contexts, @r#"
    {
      "1": [
        "session"
      ],
      "10": [
        "test_repeated::test_suspended(step=1)|run",
        "test_repeated::test_suspended(step=2)|run"
      ],
      "11": [
        "test_repeated::test_suspended(step=1)|run",
        "test_repeated::test_suspended(step=2)|run"
      ],
      "2": [
        "test_repeated::test_failed|run",
        "test_repeated::test_fixture(lifecycle=None)|setup",
        "test_repeated::test_fixture(lifecycle=None)|teardown",
        "test_repeated::test_loop(count=1)|run",
        "test_repeated::test_loop(count=50)|run",
        "test_repeated::test_thread(count=1)|run",
        "test_repeated::test_thread(count=50)|run"
      ],
      "3": [
        "test_repeated::test_failed|run",
        "test_repeated::test_fixture(lifecycle=None)|setup",
        "test_repeated::test_fixture(lifecycle=None)|teardown",
        "test_repeated::test_loop(count=1)|run",
        "test_repeated::test_loop(count=50)|run",
        "test_repeated::test_thread(count=1)|run",
        "test_repeated::test_thread(count=50)|run"
      ],
      "4": [
        "test_repeated::test_failed|run",
        "test_repeated::test_fixture(lifecycle=None)|setup",
        "test_repeated::test_fixture(lifecycle=None)|teardown",
        "test_repeated::test_loop(count=1)|run",
        "test_repeated::test_loop(count=50)|run",
        "test_repeated::test_thread(count=1)|run",
        "test_repeated::test_thread(count=50)|run"
      ],
      "5": [
        "test_repeated::test_failed|run",
        "test_repeated::test_fixture(lifecycle=None)|setup",
        "test_repeated::test_fixture(lifecycle=None)|teardown",
        "test_repeated::test_loop(count=1)|run",
        "test_repeated::test_loop(count=50)|run",
        "test_repeated::test_thread(count=1)|run",
        "test_repeated::test_thread(count=50)|run"
      ],
      "7": [
        "session"
      ],
      "8": [
        "test_repeated::test_suspended(step=1)|run",
        "test_repeated::test_suspended(step=2)|run"
      ],
      "9": [
        "test_repeated::test_suspended(step=1)|run",
        "test_repeated::test_suspended(step=2)|run"
      ]
    }
    "#);
}

/// Python 3.13 and later do not report the body of a one-line function, so this
/// compares tests with each other instead of expecting the line.
#[test]
fn test_cov_context_attributes_one_line_functions_consistently() {
    let context = TestContext::with_files([
        (
            "src/app.py",
            "def one(): return 1\n\ndef two():\n    return one()\n",
        ),
        (
            "test_one_line.py",
            indoc! {r"
                from src.app import two

                def test_first():
                    assert two() == 1

                def test_second():
                    assert two() == 1

                def test_failed():
                    assert two() == 2
            "},
        ),
    ]);

    assert_cmd_snapshot!(context.command_no_parallel().args([
        "--cov=src",
        "--cov-context=test",
        "--cov-report=json",
        "--status-level=none",
        "test_one_line.py",
    ]), @"
    success: false
    exit_code: 1
    ----- stdout -----

    failures:

    test_one_line::test_failed:

    error[test-failure]: Test `test_failed` failed
     --> test_one_line.py:9:5
      |
    9 | def test_failed():
      |     ^^^^^^^^^^^
    info: Test failed here
      --> test_one_line.py:10:5
       |
    10 |     assert two() == 2
       |     ^^^^^^^^^^^^^^^^^
    info: Evaluated values:
      two() = 1

    ────────────
         Summary [TIME] 3 tests run: 2 passed, 1 failed, 0 skipped

    ----- stderr -----
    ");

    let report: serde_json::Value =
        serde_json::from_str(&context.read_file("coverage.json")).expect("coverage report");
    let contexts = &report["files"]["src/app.py"]["contexts"];
    let all_tests = [
        "test_one_line::test_failed|run",
        "test_one_line::test_first|run",
        "test_one_line::test_second|run",
    ];
    assert_eq!(contexts["4"], serde_json::json!(all_tests));

    let one_line: Vec<_> = contexts["1"]
        .as_array()
        .expect("line contexts")
        .iter()
        .filter(|context| *context != "session")
        .collect();
    assert!(
        one_line.is_empty() || one_line == all_tests,
        "one-line function attributed inconsistently: {one_line:?}"
    );
}

/// Python 3.13 and later report a one-line function only while a tool receives
/// `PY_START`, which must include its first call.
#[test]
fn test_cov_context_attributes_one_line_functions_under_other_tools() {
    let context = TestContext::with_files([
        (
            "src/app.py",
            indoc! {r"
                def profiled(): return 1
                def hooked(): return 1
                def monitored(): return 1
            "},
        ),
        (
            "test_tools.py",
            indoc! {r"
                import cProfile
                import sys

                from src.app import hooked, monitored, profiled

                def test_profiler():
                    assert cProfile.Profile().runcall(profiled) == 1

                def test_hook():
                    sys.setprofile(lambda *args: None)
                    hooked()
                    sys.setprofile(None)

                def test_monitoring():
                    if sys.version_info >= (3, 12):
                        monitoring = sys.monitoring
                        event = monitoring.events.PY_START
                        monitoring.use_tool_id(4, 'test')
                        monitoring.register_callback(4, event, lambda *args: monitoring.DISABLE)
                        monitoring.set_events(4, event)
                        monitored()
                        monitoring.set_events(4, 0)
                        monitoring.free_tool_id(4)
                    else:
                        monitored()
            "},
        ),
    ]);

    assert_cmd_snapshot!(context.command_no_parallel().args([
        "--cov=src",
        "--cov-context=test",
        "--cov-report=json",
        "--status-level=none",
        "test_tools.py",
    ]), @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 3 tests run: 3 passed, 0 skipped

    ----- stderr -----
    ");

    let report: serde_json::Value =
        serde_json::from_str(&context.read_file("coverage.json")).expect("coverage report");
    assert_eq!(
        report["files"]["src/app.py"]["contexts"],
        serde_json::json!({
            "1": ["session", "test_tools::test_profiler|run"],
            "2": ["session", "test_tools::test_hook|run"],
            "3": ["session", "test_tools::test_monitoring|run"],
        })
    );
}

#[test]
fn test_cov_branch_context_survives_exceptions_through_unmeasured_code() {
    let context = TestContext::with_files([
        (
            "src/app.py",
            indoc! {r"
                def parse(value):
                    if value < 0:
                        raise ValueError(value)
                    return value
            "},
        ),
        (
            "helper.py",
            indoc! {r"
                def call(function, value):
                    for _ in range(2):
                        result = function(value)
                    return result
            "},
        ),
        (
            "test_unwind.py",
            indoc! {r"
                import karva
                from helper import call
                from src.app import parse

                def test_rejected():
                    with karva.raises(ValueError):
                        call(parse, -1)

                def test_accepted():
                    assert call(parse, 1) == 1

                def test_escaped():
                    call(parse, -2)
            "},
        ),
    ]);

    assert_cmd_snapshot!(context.command_no_parallel().args([
        "--cov=src",
        "--cov-branch",
        "--cov-context=test",
        "--cov-report=json",
        "--status-level=none",
        "test_unwind.py",
    ]), @"
    success: false
    exit_code: 1
    ----- stdout -----

    failures:

    test_unwind::test_escaped:

    error[test-failure]: Test `test_escaped` failed
      --> test_unwind.py:12:5
       |
    12 | def test_escaped():
       |     ^^^^^^^^^^^^
    info: Test failed here
     --> src/app.py:3:9
      |
    3 |         raise ValueError(value)
      |         ^^^^^^^^^^^^^^^^^^^^^^^
    info: -2

    ────────────
         Summary [TIME] 3 tests run: 2 passed, 1 failed, 0 skipped

    ----- stderr -----
    ");

    insta::assert_snapshot!(context.read_file("coverage.json"), @r#"
    {
      "meta": {
        "format": 2,
        "version": "karva",
        "show_contexts": true
      },
      "files": {
        "src/app.py": {
          "executed_lines": [
            1,
            2,
            3,
            4
          ],
          "summary": {
            "covered_lines": 4,
            "num_statements": 4,
            "percent_covered": 100.0,
            "missing_lines": [],
            "excluded_lines": [],
            "num_branches": 2,
            "num_partial_branches": 0,
            "covered_branches": 2,
            "missing_branches": 0,
            "percent_branches_covered": 100.0
          },
          "missing_lines": [],
          "excluded_lines": [],
          "contexts": {
            "1": [
              "session"
            ],
            "2": [
              "test_unwind::test_accepted|run",
              "test_unwind::test_escaped|run",
              "test_unwind::test_rejected|run"
            ],
            "3": [
              "test_unwind::test_escaped|run",
              "test_unwind::test_rejected|run"
            ],
            "4": [
              "test_unwind::test_accepted|run"
            ]
          },
          "executed_branches": [
            [
              2,
              3
            ],
            [
              2,
              4
            ]
          ],
          "missing_branches": []
        }
      },
      "totals": {
        "covered_lines": 4,
        "num_statements": 4,
        "percent_covered": 100.0,
        "num_branches": 2,
        "num_partial_branches": 0,
        "covered_branches": 2,
        "missing_branches": 0,
        "percent_branches_covered": 100.0
      }
    }
    "#);
}

#[test]
fn test_cov_report_cli_override_uses_default_path_when_config_path_is_stale() {
    let context = TestContext::with_files([
        (
            "karva.toml",
            r#"
[profile.default.coverage]
sources = [""]
report = "xml"
report-path = "build/coverage.xml"
"#,
        ),
        (
            "test_partial.py",
            r"
def covered():
    return 1

def uncovered():
    return 2

def test_only_covered():
    assert covered() == 1
",
        ),
    ]);

    assert_cmd_snapshot!(
        context
            .command_no_parallel()
            .arg("--cov-report=json")
            .arg("--status-level=none")
            .arg("test_partial.py"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    "
    );

    let json = context.read_file("coverage.json");
    insta::assert_snapshot!(json, @r#"
    {
      "meta": {
        "format": 2,
        "version": "karva"
      },
      "files": {
        "test_partial.py": {
          "executed_lines": [
            2,
            3,
            5,
            8,
            9
          ],
          "summary": {
            "covered_lines": 5,
            "num_statements": 6,
            "percent_covered": 83.33333333333334,
            "missing_lines": [
              6
            ],
            "excluded_lines": []
          },
          "missing_lines": [
            6
          ],
          "excluded_lines": []
        }
      },
      "totals": {
        "covered_lines": 5,
        "num_statements": 6,
        "percent_covered": 83.33333333333334
      }
    }
    "#);
    assert!(!context.root().join("build/coverage.xml").exists());
}

#[test]
fn test_cov_report_default_path_is_project_root_from_subdirectory() {
    let context = TestContext::with_files([
        (
            "karva.toml",
            r#"
[profile.default.coverage]
sources = [""]
report = "json"
"#,
        ),
        (
            "tests/test_partial.py",
            r"
def covered():
    return 1

def uncovered():
    return 2

def test_only_covered():
    assert covered() == 1
",
        ),
    ]);

    let mut command = context.karva_command_in(context.root().join("tests"));
    command
        .arg("test")
        .arg("--no-parallel")
        .arg("--status-level=none")
        .arg("tests/test_partial.py");

    assert_cmd_snapshot!(command, @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");

    let json = context.read_file("coverage.json");
    insta::assert_snapshot!(json, @r#"
    {
      "meta": {
        "format": 2,
        "version": "karva"
      },
      "files": {
        "tests/test_partial.py": {
          "executed_lines": [
            2,
            3,
            5,
            8,
            9
          ],
          "summary": {
            "covered_lines": 5,
            "num_statements": 6,
            "percent_covered": 83.33333333333334,
            "missing_lines": [
              6
            ],
            "excluded_lines": []
          },
          "missing_lines": [
            6
          ],
          "excluded_lines": []
        }
      },
      "totals": {
        "covered_lines": 5,
        "num_statements": 6,
        "percent_covered": 83.33333333333334
      }
    }
    "#);
    assert!(!context.root().join("tests/coverage.json").exists());
}

#[test]
fn test_cov_report_cli_path_is_project_root_relative_from_subdirectory() {
    let context = TestContext::with_files([
        (
            "karva.toml",
            r#"
[profile.default.coverage]
sources = [""]
"#,
        ),
        (
            "tests/test_partial.py",
            r"
def covered():
    return 1

def uncovered():
    return 2

def test_only_covered():
    assert covered() == 1
",
        ),
    ]);

    let mut command = context.karva_command_in(context.root().join("tests"));
    command
        .arg("test")
        .arg("--no-parallel")
        .arg("--cov-report=json:build/coverage.json")
        .arg("--status-level=none")
        .arg("tests/test_partial.py");

    assert_cmd_snapshot!(command, @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");

    let json = context.read_file("build/coverage.json");
    insta::assert_snapshot!(json, @r#"
    {
      "meta": {
        "format": 2,
        "version": "karva"
      },
      "files": {
        "tests/test_partial.py": {
          "executed_lines": [
            2,
            3,
            5,
            8,
            9
          ],
          "summary": {
            "covered_lines": 5,
            "num_statements": 6,
            "percent_covered": 83.33333333333334,
            "missing_lines": [
              6
            ],
            "excluded_lines": []
          },
          "missing_lines": [
            6
          ],
          "excluded_lines": []
        }
      },
      "totals": {
        "covered_lines": 5,
        "num_statements": 6,
        "percent_covered": 83.33333333333334
      }
    }
    "#);
    assert!(!context.root().join("tests/build/coverage.json").exists());
}

#[test]
fn test_cov_report_html_with_custom_dir_from_config() {
    let context = TestContext::with_files([
        (
            "karva.toml",
            r#"
[profile.default.coverage]
sources = [""]
report = "html"
report-path = "build/htmlcov"
"#,
        ),
        (
            "test_partial.py",
            r"
def covered():
    return 1

def uncovered():
    return 2

def test_only_covered():
    assert covered() == 1
",
        ),
    ]);

    assert_cmd_snapshot!(
        context
            .command_no_parallel()
            .arg("--status-level=none")
            .arg("test_partial.py"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    "
    );

    let html = context.read_file("build/htmlcov/index.html");
    insta::assert_snapshot!(html, @r#"
    <!DOCTYPE html>
    <html lang="en">
    <head>
      <meta charset="utf-8">
      <meta name="viewport" content="width=device-width, initial-scale=1">
      <title>Coverage report</title>
      <style>body{font-family:system-ui,sans-serif;margin:2rem;color:#202124}table{border-collapse:collapse;width:100%}th,td{padding:.5rem;border-bottom:1px solid #ddd;text-align:left}td.num{text-align:right;font-variant-numeric:tabular-nums}code,.source{font-family:ui-monospace,SFMono-Regular,monospace}thead{background:#f5f5f5}h1{margin-top:0}a{color:#0969da}.source{display:block;overflow:auto;background:#f6f8fa;padding:1rem}.line{display:block;min-height:1.35em}.number{display:inline-block;width:3rem;text-align:right;color:#6e7781;text-decoration:none}.executed{background:#dafbe1}.missing{background:#ffebe9}.excluded{background:#f0f0f0;color:#6e7781}.partial{background:#fff8c5}.branches{color:#9a6700}.contexts{float:right;color:#57606a;font-size:.85em}</style>
    </head>
    <body>
      <h1>Coverage report</h1>
      <p>Total coverage: <strong>83%</strong> (5/6)</p>
      <table>
        <thead><tr><th>Name</th><th>Stmts</th><th>Miss</th><th>Cover</th><th>Missing</th></tr></thead>
        <tbody>
          <tr><td><a href="source-746573745f7061727469616c2e7079.html"><code>test_partial.py</code></a></td><td class="num">6</td><td class="num">1</td><td class="num">83%</td><td><code>6</code></td></tr>
          <tr><td><strong>TOTAL</strong></td><td class="num"><strong>6</strong></td><td class="num"><strong>1</strong></td><td class="num"><strong>83%</strong></td><td></td></tr>
        </tbody>
      </table>
    </body>
    </html>
    "#);
}

#[test]
fn test_cov_report_html_total_includes_branches() {
    let context = TestContext::with_file(
        "test_branch.py",
        r"
def choose(flag):
    if flag:
        return 'yes'
    return 'no'

def test_yes():
    assert choose(True) == 'yes'
",
    );

    assert_cmd_snapshot!(
        context
            .command_no_parallel()
            .arg("--cov")
            .arg("--cov-branch")
            .arg("--cov-report=html:htmlcov")
            .arg("--status-level=none")
            .arg("test_branch.py"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    "
    );

    let html = context.read_file("htmlcov/index.html");
    assert!(
        html.contains("<p>Total coverage: <strong>75%</strong> (6/8)</p>"),
        "{html}"
    );
}

#[test]
fn test_cov_report_path_warns_for_term_report_from_config() {
    let context = TestContext::with_files([
        (
            "karva.toml",
            r#"
[profile.default.coverage]
sources = [""]
report = "term"
report-path = "build/coverage.xml"
"#,
        ),
        (
            "test_partial.py",
            r"
def covered():
    return 1

def uncovered():
    return 2

def test_only_covered():
    assert covered() == 1
",
        ),
    ]);

    assert_cmd_snapshot!(
        context
            .command_no_parallel()
            .arg("--status-level=none")
            .arg("test_partial.py"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped
    warning: `coverage.report-path` is ignored when `coverage.report` is `term`

    Name              Stmts   Miss   Cover
    [LONG-LINE]
    test_partial.py       6      1     83%
    [LONG-LINE]
    TOTAL                 6      1     83%

    ----- stderr -----
    "
    );
}

#[test]
fn test_cov_skips_docstrings() {
    let context = TestContext::with_file(
        "test_docstrings.py",
        r#"
"""Module docstring."""


def doc_only():
    """Function with only a docstring is never called."""


def test_nothing():
    """This docstring should not count as a statement."""
    assert True
"#,
    );

    assert_cmd_snapshot!(
        context.command_no_parallel()
            .arg("--cov")
            .arg("--status-level=none")
            .arg("test_docstrings.py"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    Name                 Stmts   Miss   Cover
    [LONG-LINE]
    test_docstrings.py       3      0    100%
    [LONG-LINE]
    TOTAL                    3      0    100%

    ----- stderr -----
    "
    );
}

#[test]
fn test_cov_walks_class_bodies() {
    let context = TestContext::with_file(
        "test_class.py",
        r"
class Foo:
    def method(self):
        return 1

    def unused(self):
        return 2

def test_method():
    assert Foo().method() == 1
",
    );

    assert_cmd_snapshot!(
        context.command_no_parallel()
            .arg("--cov")
            .arg("--status-level=none")
            .arg("test_class.py"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    Name            Stmts   Miss   Cover
    [LONG-LINE]
    test_class.py       7      1     86%
    [LONG-LINE]
    TOTAL               7      1     86%

    ----- stderr -----
    "
    );
}

#[test]
fn test_cov_combines_across_workers() {
    let context = TestContext::with_files([
        (
            "test_a.py",
            r"
def test_a():
    assert 1 + 1 == 2
",
        ),
        (
            "test_b.py",
            r"
def test_b():
    assert 2 + 2 == 4
",
        ),
    ]);

    assert_cmd_snapshot!(
        context.command()
            .arg("--num-workers=2")
            .arg("--cov")
            .arg("--status-level=none"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    Name        Stmts   Miss   Cover
    [LONG-LINE]
    test_a.py       2      0    100%
    test_b.py       2      0    100%
    [LONG-LINE]
    TOTAL           4      0    100%

    ----- stderr -----
    "
    );
}

#[test]
fn test_cov_with_source_filter() {
    let context = TestContext::with_files([
        (
            "src/mymod.py",
            r"
def add(a, b):
    return a + b
",
        ),
        (
            "test_mymod.py",
            r"
import sys, os
sys.path.insert(0, os.path.dirname(__file__))
from src.mymod import add

def test_add():
    assert add(2, 3) == 5
",
        ),
    ]);

    assert_cmd_snapshot!(
        context.command_no_parallel()
            .arg("--cov=src")
            .arg("--status-level=none")
            .arg("test_mymod.py"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    Name           Stmts   Miss   Cover
    [LONG-LINE]
    src/mymod.py       2      0    100%
    [LONG-LINE]
    TOTAL              2      0    100%

    ----- stderr -----
    "
    );
}

#[test]
fn test_cov_include_and_omit_filters_report_rows() {
    let context = TestContext::with_files([
        (
            "src/app/service.py",
            r"
def used():
    return 1
",
        ),
        (
            "src/app/generated.py",
            r"
def generated():
    return 2
",
        ),
        (
            "src/other.py",
            r"
def outside():
    return 3
",
        ),
        (
            "test_service.py",
            r"
import sys, os
sys.path.insert(0, os.path.dirname(__file__))
from src.app.service import used

def test_used():
    assert used() == 1
",
        ),
    ]);

    assert_cmd_snapshot!(
        context.command_no_parallel()
            .arg("--cov=src")
            .arg("--cov-include=src/app/*")
            .arg("--cov-omit=src/app/generated.py")
            .arg("--status-level=none")
            .arg("test_service.py"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    Name                 Stmts   Miss   Cover
    [LONG-LINE]
    src/app/service.py       2      0    100%
    [LONG-LINE]
    TOTAL                    2      0    100%

    ----- stderr -----
    "
    );
}

#[test]
fn test_cov_sources_from_config() {
    let context = TestContext::with_files([
        (
            "karva.toml",
            r#"
[profile.default.coverage]
sources = ["src"]
"#,
        ),
        (
            "src/mymod.py",
            r"
def add(a, b):
    return a + b
",
        ),
        (
            "test_mymod.py",
            r"
import sys, os
sys.path.insert(0, os.path.dirname(__file__))
from src.mymod import add

def test_add():
    assert add(2, 3) == 5
",
        ),
    ]);

    assert_cmd_snapshot!(
        context.command_no_parallel()
            .arg("--status-level=none")
            .arg("test_mymod.py"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    Name           Stmts   Miss   Cover
    [LONG-LINE]
    src/mymod.py       2      0    100%
    [LONG-LINE]
    TOTAL              2      0    100%

    ----- stderr -----
    "
    );
}

#[test]
fn test_cov_include_and_omit_from_config() {
    let context = TestContext::with_files([
        (
            "karva.toml",
            r#"
[profile.default.coverage]
sources = ["src"]
include = ["src/app/*"]
omit = ["src/app/generated.py"]
"#,
        ),
        (
            "src/app/service.py",
            r"
def used():
    return 1
",
        ),
        (
            "src/app/generated.py",
            r"
def generated():
    return 2
",
        ),
        (
            "src/other.py",
            r"
def outside():
    return 3
",
        ),
        (
            "test_service.py",
            r"
import sys, os
sys.path.insert(0, os.path.dirname(__file__))
from src.app.service import used

def test_used():
    assert used() == 1
",
        ),
    ]);

    assert_cmd_snapshot!(
        context.command_no_parallel()
            .arg("--status-level=none")
            .arg("test_service.py"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    Name                 Stmts   Miss   Cover
    [LONG-LINE]
    src/app/service.py       2      0    100%
    [LONG-LINE]
    TOTAL                    2      0    100%

    ----- stderr -----
    "
    );
}

#[test]
fn test_no_cov_overrides_config_sources() {
    let context = TestContext::with_files([
        (
            "karva.toml",
            r#"
[profile.default.coverage]
sources = [""]
"#,
        ),
        (
            "test_simple.py",
            r"
def test_one():
    assert 1 + 1 == 2
",
        ),
    ]);

    assert_cmd_snapshot!(
        context.command_no_parallel()
            .arg("--no-cov")
            .arg("--status-level=none")
            .arg("test_simple.py"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    "
    );
}

/// `--cov --no-cov` (no-cov last) disables coverage; clap `overrides_with`
/// makes the later flag win.
#[test]
fn test_no_cov_after_cov_disables_coverage() {
    let context = TestContext::with_file(
        "test_simple.py",
        r"
def test_one():
    assert 1 + 1 == 2
",
    );

    assert_cmd_snapshot!(
        context.command_no_parallel()
            .arg("--cov")
            .arg("--no-cov")
            .arg("--status-level=none")
            .arg("test_simple.py"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    "
    );
}

/// `# pragma: no cover` on a simple statement excludes that line from
/// `Stmts`, while a pragma on a compound head excludes the whole block.
/// `uncovered()` would be 1 missed line; the pragma drops it from the
/// statement count entirely so coverage reports 100%.
#[test]
fn test_cov_pragma_no_cover_excludes_block() {
    let context = TestContext::with_file(
        "test_pragma.py",
        r"
def covered():
    return 1

def uncovered():  # pragma: no cover
    return 2

def test_only_covered():
    assert covered() == 1
",
    );

    assert_cmd_snapshot!(
        context.command_no_parallel()
            .arg("--cov")
            .arg("--status-level=none")
            .arg("test_pragma.py"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    Name             Stmts   Miss   Cover
    [LONG-LINE]
    test_pragma.py       4      0    100%
    [LONG-LINE]
    TOTAL                4      0    100%

    ----- stderr -----
    "
    );
}

#[test]
fn test_cov_includes_unimported_files_at_zero_percent() {
    let context = TestContext::with_files([
        ("src/__init__.py", ""),
        (
            "src/imported.py",
            r"
def used():
    return 1
",
        ),
        (
            "src/unimported.py",
            r"
def lonely():
    return 2

def other():
    return 3
",
        ),
        (
            "test_partial.py",
            r"
import sys, os
sys.path.insert(0, os.path.dirname(__file__))
from src.imported import used

def test_used():
    assert used() == 1
",
        ),
    ]);

    assert_cmd_snapshot!(
        context.command_no_parallel()
            .arg("--cov=src")
            .arg("--status-level=none")
            .arg("test_partial.py"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    Name                Stmts   Miss   Cover
    [LONG-LINE]
    src/imported.py         2      0    100%
    src/unimported.py       4      4      0%
    [LONG-LINE]
    TOTAL                   6      4     33%

    ----- stderr -----
    "
    );
}

/// Files run by several workers, by one worker, and by none share one report.
#[rstest]
fn test_cov_combines_executed_and_unexecuted_files(#[values(1, 2)] workers: usize) {
    let context = TestContext::with_files([
        (
            "src/shared.py",
            r"
def pick(value):
    if value:
        return 1
    return 2
",
        ),
        ("src/single.py", "VALUE = 1\n"),
        ("src/empty.py", ""),
        (
            "src/unexecuted.py",
            r"
def lonely(value):
    if value:
        return 1
    return 2

def ignored():  # pragma: no cover
    return 3
",
        ),
        (
            "test_a.py",
            r"
from src.shared import pick

def test_true():
    assert pick(True) == 1
",
        ),
        (
            "test_b.py",
            r"
from src.shared import pick
from src.single import VALUE

def test_false():
    assert pick(False) == 2 * VALUE
",
        ),
    ]);

    assert_cmd_snapshot!(
        context.command()
            .arg(format!("--num-workers={workers}"))
            .arg("--cov=src")
            .arg("--cov-branch")
            .arg("--cov-report=term-missing")
            .arg("--status-level=none"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    Name                Stmts   Miss   Branch   BrPart   Cover   Missing
    [LONG-LINE]
    src/shared.py           4      0        2        0    100%
    src/single.py           1      0        0        0    100%
    src/unexecuted.py       4      4        2        0      0%   2-5, 3->4, 3->5
    [LONG-LINE]
    TOTAL                   9      4        4        0     54%

    ----- stderr -----
    ");
}

/// Overlapping roots, path aliases, and working-directory changes in workers must
/// not make the controller report a source twice or lose one.
#[rstest]
fn test_cov_reports_each_source_once(#[values(1, 3)] workers: usize) {
    let context = TestContext::with_files([
        ("src/pkg/used.py", "VALUE = 1\n"),
        ("src/pkg/aliased.py", "VALUE = 1\n"),
        ("src/pkg/unused.py", "VALUE = 1\n"),
        (
            "tests/test_alias.py",
            r"
import runpy

def test_alias():
    runpy.run_path('src/../src/./pkg/aliased.py')
",
        ),
        (
            "tests/test_chdir.py",
            r"
import runpy

def test_chdir(monkeypatch):
    monkeypatch.chdir('src/pkg')
    runpy.run_path('used.py')
",
        ),
        (
            "tests/test_create.py",
            r"
from pathlib import Path

def test_create():
    Path('src/pkg/created.py').write_text('VALUE = 1')
",
        ),
    ]);

    assert_cmd_snapshot!(
        context.command()
            .arg(format!("--num-workers={workers}"))
            .arg("--cov=src")
            .arg("--cov=src/pkg")
            .arg("--cov=./src/../src/pkg/unused.py")
            .arg("--status-level=none")
            .arg("tests"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 3 tests run: 3 passed, 0 skipped

    Name                 Stmts   Miss   Cover
    [LONG-LINE]
    src/pkg/aliased.py       1      0    100%
    src/pkg/created.py       1      1      0%
    src/pkg/unused.py        1      1      0%
    src/pkg/used.py          1      0    100%
    [LONG-LINE]
    TOTAL                    4      2     50%

    ----- stderr -----
    ");
}

/// A total that silently omitted the unreadable file would be overstated.
#[test]
fn test_cov_reports_unreadable_unexecuted_file() {
    let context = TestContext::with_files([
        ("src/used.py", "VALUE = 1\n"),
        (
            "test_a.py",
            r"
from src.used import VALUE

def test_a():
    assert VALUE == 1
",
        ),
    ]);
    fs::write(context.root().join("src/latin.py"), b"NAME = '\xe9'\n").expect("write source");

    assert_cmd_snapshot!(
        context.command_no_parallel()
            .arg("--cov=src")
            .arg("--status-level=none")
            .arg("test_a.py"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ERROR Failed to save coverage data: failed to read from file `<temp_dir>/src/latin.py`: stream did not contain valid UTF-8
    ");
}

#[test]
fn test_cov_fail_under_below_threshold_fails() {
    let context = TestContext::with_file(
        "test_partial.py",
        r"
def covered():
    return 1

def uncovered():
    return 2

def test_only_covered():
    assert covered() == 1
",
    );

    assert_cmd_snapshot!(
        context.command_no_parallel()
            .arg("--cov")
            .arg("--cov-fail-under=90")
            .arg("--status-level=none")
            .arg("test_partial.py"),
        @"
    success: false
    exit_code: 1
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    Name              Stmts   Miss   Cover
    [LONG-LINE]
    test_partial.py       6      1     83%
    [LONG-LINE]
    TOTAL                 6      1     83%

    coverage failure: required total coverage of 90% not reached, total coverage was 83.33%

    ----- stderr -----
    "
    );
}

#[test]
fn test_cov_fail_under_at_threshold_passes() {
    let context = TestContext::with_file(
        "test_covered.py",
        r"
def add(a, b):
    return a + b

def test_add():
    assert add(1, 2) == 3
",
    );

    assert_cmd_snapshot!(
        context.command_no_parallel()
            .arg("--cov")
            .arg("--cov-fail-under=100")
            .arg("--status-level=none")
            .arg("test_covered.py"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    Name              Stmts   Miss   Cover
    [LONG-LINE]
    test_covered.py       4      0    100%
    [LONG-LINE]
    TOTAL                 4      0    100%

    ----- stderr -----
    "
    );
}

#[test]
fn test_cov_fail_under_from_config_below_threshold_fails() {
    let context = TestContext::with_files([
        (
            "karva.toml",
            r#"
[profile.default.coverage]
sources = [""]
fail-under = 90
"#,
        ),
        (
            "test_partial.py",
            r"
def covered():
    return 1

def uncovered():
    return 2

def test_only_covered():
    assert covered() == 1
",
        ),
    ]);

    assert_cmd_snapshot!(
        context.command_no_parallel()
            .arg("--status-level=none")
            .arg("test_partial.py"),
        @"
    success: false
    exit_code: 1
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    Name              Stmts   Miss   Cover
    [LONG-LINE]
    test_partial.py       6      1     83%
    [LONG-LINE]
    TOTAL                 6      1     83%

    coverage failure: required total coverage of 90% not reached, total coverage was 83.33%

    ----- stderr -----
    "
    );
}

/// CLI `--cov-fail-under` overrides the value set in `karva.toml`.
#[test]
fn test_cov_fail_under_cli_overrides_config() {
    let context = TestContext::with_files([
        (
            "karva.toml",
            r#"
[profile.default.coverage]
sources = [""]
fail-under = 100
"#,
        ),
        (
            "test_partial.py",
            r"
def covered():
    return 1

def uncovered():
    return 2

def test_only_covered():
    assert covered() == 1
",
        ),
    ]);

    assert_cmd_snapshot!(
        context.command_no_parallel()
            .arg("--cov-fail-under=50")
            .arg("--status-level=none")
            .arg("test_partial.py"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    Name              Stmts   Miss   Cover
    [LONG-LINE]
    test_partial.py       6      1     83%
    [LONG-LINE]
    TOTAL                 6      1     83%

    ----- stderr -----
    "
    );
}

#[test]
fn test_cov_fail_under_rejects_out_of_range() {
    let context = TestContext::with_file(
        "test_simple.py",
        r"
def test_one():
    assert 1 + 1 == 2
",
    );

    assert_cmd_snapshot!(
        context.command_no_parallel()
            .arg("--cov")
            .arg("--cov-fail-under=150")
            .arg("test_simple.py"),
        @r"
    success: false
    exit_code: 2
    ----- stdout -----

    ----- stderr -----
    error: invalid value '150' for '--cov-fail-under <PERCENT>': must be between 0 and 100, got `150`

    For more information, try '--help'.
    "
    );
}

/// Regression test for <https://github.com/MatthewMckee4/karva/issues/760>.
///
/// On Python 3.12+ the `sys.monitoring` LINE callback (and on older versions
/// the `sys.settrace` callback) can fire on threads other than the one that
/// installed the tracer. The `PyO3` `#[pyclass]` must therefore be safe to
/// access cross-thread; otherwise `unsendable` triggers a panic of the form
/// `CoverageTracer is unsendable, but sent to another thread`.
#[test]
fn test_cov_traces_python_threads() {
    let context = TestContext::with_file(
        "test_threaded.py",
        r"
import threading

def in_thread():
    x = 1
    y = x + 1
    return y

def test_thread_runs():
    results = []
    threads = [
        threading.Thread(target=lambda: results.append(in_thread()))
        for _ in range(4)
    ]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    assert results == [2, 2, 2, 2]
",
    );

    assert_cmd_snapshot!(
        context.command_no_parallel()
            .arg("--cov")
            .arg("--status-level=none")
            .arg("test_threaded.py"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    Name               Stmts   Miss   Cover
    [LONG-LINE]
    test_threaded.py      13      0    100%
    [LONG-LINE]
    TOTAL                 13      0    100%

    ----- stderr -----
    "
    );
}

#[test]
fn test_cov_report_term_missing_from_config() {
    let context = TestContext::with_files([
        (
            "karva.toml",
            r#"
[profile.default.coverage]
sources = [""]
report = "term-missing"
"#,
        ),
        (
            "test_missing.py",
            r"
def covered():
    return 1

def uncovered():
    return 2

def test_only_covered():
    assert covered() == 1
",
        ),
    ]);

    assert_cmd_snapshot!(
        context.command_no_parallel()
            .arg("--status-level=none")
            .arg("test_missing.py"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    Name              Stmts   Miss   Cover   Missing
    [LONG-LINE]
    test_missing.py       6      1     83%   6
    [LONG-LINE]
    TOTAL                 6      1     83%

    ----- stderr -----
    "
    );
}

#[rstest]
fn test_cov_multiline_condition(
    #[values("all", "first", "neither")] outcome: &str,
    #[values(false, true)] branches: bool,
) {
    let test = match outcome {
        "first" => indoc! {r"
            from example import choose

            def test_choose():
                assert choose(True, False) == 1
        "},
        "neither" => indoc! {r"
            from example import choose

            def test_choose():
                assert choose(False, False) == 0
        "},
        _ => indoc! {r"
            from example import choose

            def test_choose():
                assert choose(True, False) == 1
                assert choose(False, True) == 1
                assert choose(False, False) == 0
        "},
    };
    let context = TestContext::with_files([
        (
            "example.py",
            indoc! {r"
                def choose(first, second):
                    if (
                        first
                        or second
                    ):
                        return 1
                    return 0
            "},
        ),
        ("test_example.py", test),
    ]);
    let mut command = context.command_no_parallel();
    command.args([
        "--cov=example.py",
        "--cov-context=test",
        "--cov-report=json",
        "--status-level=none",
        "test_example.py",
    ]);
    if branches {
        command.arg("--cov-branch");
    }
    assert_cmd_snapshot!(command, @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
    let report: serde_json::Value =
        serde_json::from_str(&context.read_file("coverage.json")).expect("coverage JSON");
    let file = &report["files"]["example.py"];
    let (executed, missing, arcs, missing_arcs) = match outcome {
        "first" => (vec![1, 2, 6], vec![7], vec![[2, 6]], vec![[2, 7]]),
        "neither" => (vec![1, 2, 7], vec![6], vec![[2, 7]], vec![[2, 6]]),
        _ => (vec![1, 2, 6, 7], vec![], vec![[2, 6], [2, 7]], vec![]),
    };
    assert_eq!(file["executed_lines"], serde_json::json!(executed));
    assert_eq!(file["missing_lines"], serde_json::json!(missing));
    assert_eq!(
        file["contexts"]["2"],
        serde_json::json!(["test_example::test_choose|run"])
    );
    if branches {
        assert_eq!(file["executed_branches"], serde_json::json!(arcs));
        assert_eq!(file["missing_branches"], serde_json::json!(missing_arcs));
    }
    if outcome == "all" {
        assert_eq!(file["summary"]["percent_covered"], 100.0);
    }
}

#[rstest]
fn test_cov_decorated_implicit_returns_and_loop_else(#[values(false, true)] complete: bool) {
    let test = if complete {
        indoc! {r"
            from example import final_loop, final_condition, loop_else

            def test_branches():
                final_loop([])
                final_loop([1, 2])
                final_condition(False)
                final_condition(True)
                assert loop_else([]) == []
                assert loop_else([0]) == []
                assert loop_else([1]) == [1]
        "}
    } else {
        indoc! {r"
            from example import final_loop, final_condition, loop_else

            def test_branches():
                final_loop([1, 2])
                final_condition(True)
                assert loop_else([1]) == [1]
        "}
    };
    let context = TestContext::with_files([
        (
            "decorators.py",
            indoc! {r"
                def wrap(function):
                    def wrapper(*args, **kwargs):
                        return function(*args, **kwargs)
                    return wrapper
            "},
        ),
        (
            "example.py",
            indoc! {r"
                from decorators import wrap

                @wrap
                @wrap
                def final_loop(values):
                    for value in values:
                        assert value > 0

                @wrap
                @wrap
                def final_condition(enabled):
                    if enabled:
                        pass

                def loop_else(values):
                    for value in values:
                        if value:
                            break
                    else:
                        return []
                    return [1]
            "},
        ),
        ("test_example.py", test),
    ]);
    let mut command = context.command_no_parallel();
    command.args([
        "--cov=example.py",
        "--cov-branch",
        "--cov-context=test",
        "--cov-report=json",
        "--status-level=none",
        "test_example.py",
    ]);
    if complete {
        command.arg("--cov-fail-under=100");
    }
    assert_cmd_snapshot!(command, @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
    let report: serde_json::Value =
        serde_json::from_str(&context.read_file("coverage.json")).expect("coverage JSON");
    let file = &report["files"]["example.py"];
    let branches = serde_json::json!({
        "executed_branches": file["executed_branches"],
        "missing_branches": file["missing_branches"],
        "num_branches": file["summary"]["num_branches"],
        "percent_covered": file["summary"]["percent_covered"],
    });
    let branches = serde_json::to_string_pretty(&branches).expect("branch coverage JSON");
    if complete {
        insta::assert_snapshot!(branches, @r#"
        {
          "executed_branches": [
            [
              6,
              -3
            ],
            [
              6,
              7
            ],
            [
              12,
              -9
            ],
            [
              12,
              13
            ],
            [
              16,
              17
            ],
            [
              16,
              20
            ],
            [
              17,
              16
            ],
            [
              17,
              18
            ]
          ],
          "missing_branches": [],
          "num_branches": 8,
          "percent_covered": 100.0
        }
        "#);
    } else {
        insta::assert_snapshot!(branches, @r#"
        {
          "executed_branches": [
            [
              6,
              -3
            ],
            [
              6,
              7
            ],
            [
              12,
              13
            ],
            [
              16,
              17
            ],
            [
              17,
              18
            ]
          ],
          "missing_branches": [
            [
              12,
              -9
            ],
            [
              16,
              20
            ],
            [
              17,
              16
            ]
          ],
          "num_branches": 8,
          "percent_covered": 84.0
        }
        "#);
    }
}

#[rstest]
fn test_cov_branch_records_new_arcs_after_repeated_ones(
    #[values(false, true)] rare_taken: bool,
    #[values(false, true)] contexts: bool,
) {
    let count = if rare_taken { 100 } else { 99 };
    let test = format!(
        r"
from example import scan

def test_first():
    assert scan(3) == 3

def test_second():
    assert scan({count}) == 99
"
    );
    let context = TestContext::with_files([
        (
            "example.py",
            indoc! {r"
                def scan(count):
                    total = 0
                    for value in range(count):
                        if value == 99:
                            continue
                        total += 1
                    return total
            "},
        ),
        ("test_example.py", test.as_str()),
    ]);
    let mut command = context.command_no_parallel();
    command.args([
        "--cov=example.py",
        "--cov-branch",
        "--cov-report=json",
        "--status-level=none",
        "test_example.py",
    ]);
    if contexts {
        command.arg("--cov-context=test");
    }
    assert_cmd_snapshot!(command, @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");

    let report: serde_json::Value =
        serde_json::from_str(&context.read_file("coverage.json")).expect("coverage JSON");
    let file = &report["files"]["example.py"];
    let (executed, missing) = if rare_taken {
        (vec![[3, 4], [3, 7], [4, 5], [4, 6]], vec![])
    } else {
        (vec![[3, 4], [3, 7], [4, 6]], vec![[4, 5]])
    };
    assert_eq!(file["executed_branches"], serde_json::json!(executed));
    assert_eq!(file["missing_branches"], serde_json::json!(missing));

    if contexts {
        assert_eq!(
            file["contexts"]["6"],
            serde_json::json!([
                "test_example::test_first|run",
                "test_example::test_second|run"
            ])
        );
    }
}
