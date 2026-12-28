//! Filename patterns apply only to directory walks.

use insta_cmd::assert_cmd_snapshot;
use rstest::rstest;

use crate::common::TestContext;

#[test]
fn pytest_defaults_are_opt_in() {
    let context = TestContext::with_files([
        ("testing/benchmark.py", "def test_extra(): assert False"),
        ("testing/test_first.py", "def test_first(): pass"),
        ("testing/nested/last_test.py", "def test_last(): pass"),
    ]);
    assert_cmd_snapshot!(context.command_no_parallel().arg("testing"), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 3 tests across 1 worker
            FAIL [TIME] testing.benchmark::test_extra
            PASS [TIME] testing.test_first::test_first
            PASS [TIME] testing.nested.last_test::test_last

    failures:

    testing.benchmark::test_extra:

    error[test-failure]: Test `test_extra` failed
     --> testing/benchmark.py:1:5
      |
    1 | def test_extra(): assert False
      |     ^^^^^^^^^^
    info: Test failed here
     --> testing/benchmark.py:1:1
      |
    1 | def test_extra(): assert False
      | ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^

    ────────────
         Summary [TIME] 3 tests run: 2 passed, 1 failed, 0 skipped

    ----- stderr -----
    ");
    assert_cmd_snapshot!(context.command_no_parallel().args(["--pytest-discovery", "testing"]), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] testing.test_first::test_first
            PASS [TIME] testing.nested.last_test::test_last
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}

#[rstest]
fn explicit_patterns_keep_nested_fixtures(
    #[values(
        "[tool.pytest.ini_options]\npython_files = 'spec_*.py *_check.py'",
        "[tool.pytest.ini_options]\npython_files = ['spec_*.py', '*_check.py']",
        "[tool.pytest]\npython_files = ['spec_*.py', '*_check.py']"
    )]
    config: &str,
) {
    let context = TestContext::with_files([
        ("pyproject.toml", config),
        (
            "suite/conftest.py",
            "from karva import fixture\n@fixture\ndef value(): return 42",
        ),
        (
            "suite/deep/spec_case.py",
            "def test_case(value): assert value == 42",
        ),
        ("suite/other_check.py", "def test_other(): pass"),
        ("suite/test_ignored.py", "def test_excluded(): assert False"),
    ]);
    insta::allow_duplicates! {
        assert_cmd_snapshot!(context.command_no_parallel().arg("--pytest-discovery"), @"
        success: true
        exit_code: 0
        ----- stdout -----
            Starting 2 tests across 1 worker
                PASS [TIME] suite.other_check::test_other
                PASS [TIME] suite.deep.spec_case::test_case(value=42)
        ────────────
             Summary [TIME] 2 tests run: 2 passed, 0 skipped

        ----- stderr -----
        ");
    }
}

#[test]
fn explicit_selectors_bypass_patterns() {
    let context = TestContext::with_files([
        (
            "pyproject.toml",
            "[tool.pytest.ini_options]\npython_files = []",
        ),
        ("helper.py", "def test_one(): pass\ndef test_two(): pass"),
    ]);
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
    ────────────
         Summary [TIME] 0 tests run: 0 passed, 0 skipped
    error: no tests to run
    (hint: use `--no-tests` to customize)

    ----- stderr -----
    ");
    assert_cmd_snapshot!(context.command_no_parallel().arg("helper.py"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] helper::test_one
            PASS [TIME] helper::test_two
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
    assert_cmd_snapshot!(context.command_no_parallel().arg("helper.py::test_two"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] helper::test_two
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn native_patterns_override_pytest() {
    let context = TestContext::with_files([
        (
            "pyproject.toml",
            "[tool.pytest.ini_options]\npython_files = ['test_*.py']\n[tool.karva.profile.default.test]\npython-files = ['spec_*.py']",
        ),
        ("spec_case.py", "def test_case(): pass"),
        ("test_ignored.py", "def test_excluded(): assert False"),
    ]);
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] spec_case::test_case
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}
