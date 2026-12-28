use crate::common::TestContext;
use insta::allow_duplicates;
use insta_cmd::assert_cmd_snapshot;
use rstest::rstest;

#[test]
fn request_getoption_in_pytest_fixture_and_test() {
    let context = TestContext::with_file(
        "test.py",
        r#"
        import pytest

        @pytest.fixture(scope="session")
        def browser(request, pytestconfig):
            assert pytestconfig is request.config
            return pytestconfig.getoption("--browser")

        def test_options(browser, request):
            assert browser == "firefox"
            assert request.config.getoption("slow", default=True) is False
            assert request.config.getoption("browser", "chrome") == "chrome"
            assert request.config.getoption("empty", default=True) is None
            assert request.config.getoption("missing", default=None, skip=True) is None

        def test_optional(pytestconfig):
            pytestconfig.getoption("empty", skip=True)
            assert False
        "#,
    );
    let mut command = context.command_no_parallel();
    command.env(
        "KARVA_PYTEST_OPTIONS",
        r#"{"--browser":"firefox","slow":false,"empty":null}"#,
    );
    assert_cmd_snapshot!(command, @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test::test_options(browser='firefox', request)
    ────────────
         Summary [TIME] 2 tests run: 1 passed, 1 skipped

    ----- stderr -----
    ");
}

#[test]
fn request_getoption_missing() {
    let context = TestContext::with_file(
        "test.py",
        r#"
        def test_missing(request):
            request.getfixturevalue("pytestconfig").getoption("--browser")
        "#,
    );
    let mut command = context.command_no_parallel();
    command.env_remove("KARVA_PYTEST_OPTIONS");
    assert_cmd_snapshot!(command, @r#"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
            FAIL [TIME] test::test_missing

    failures:

    test::test_missing:

    error[test-failure]: Test `test_missing` failed
     --> test.py:2:5
      |
    2 | def test_missing(request):
      |     ^^^^^^^^^^^^
    info: Test ran with arguments:
    info:   `request`: `<FixtureRequest None>`
    info: Test failed here
     --> test.py:3:5
      |
    3 |     request.getfixturevalue("pytestconfig").getoption("--browser")
      |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: no option named '--browser'

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 failed, 0 skipped

    ----- stderr -----
    "#);
}

#[test]
fn request_getoption_rejects_duplicate_keys() {
    let context = TestContext::with_file(
        "test.py",
        r#"
        def test_duplicate(request):
            request.config.getoption("slow", default=False)
        "#,
    );
    let mut command = context.command_no_parallel();
    command.env("KARVA_PYTEST_OPTIONS", r#"{"slow":true,"slow":false}"#);
    assert_cmd_snapshot!(command, @r#"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
            FAIL [TIME] test::test_duplicate

    failures:

    test::test_duplicate:

    error[test-failure]: Test `test_duplicate` failed
     --> test.py:2:5
      |
    2 | def test_duplicate(request):
      |     ^^^^^^^^^^^^^^
    info: Test ran with arguments:
    info:   `request`: `<FixtureRequest None>`
    info: Test failed here
     --> test.py:3:5
      |
    3 |     request.config.getoption("slow", default=False)
      |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: Invalid KARVA_PYTEST_OPTIONS: duplicate keys

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 failed, 0 skipped

    ----- stderr -----
    "#);
}

#[rstest]
fn request_getoption_rejects_invalid_options(#[values("[]", "{")] options: &str) {
    let context = TestContext::with_file(
        "test.py",
        r#"
        import pytest

        def test_invalid(request):
            with pytest.raises(ValueError, match="KARVA_PYTEST_OPTIONS"):
                request.config.getoption("slow", default=False)
        "#,
    );
    let mut command = context.command_no_parallel();
    command.env("KARVA_PYTEST_OPTIONS", options);
    allow_duplicates! {
        assert_cmd_snapshot!(command, @"
        success: true
        exit_code: 0
        ----- stdout -----
            Starting 1 test across 1 worker
                PASS [TIME] test::test_invalid
        ────────────
             Summary [TIME] 1 test run: 1 passed, 0 skipped

        ----- stderr -----
        ");
    }
}
