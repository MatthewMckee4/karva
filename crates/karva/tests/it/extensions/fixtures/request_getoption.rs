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

#[test]
fn request_getoption_local_defaults() {
    let context = TestContext::with_file(
        "test.py",
        r#"
        import pytest

        def test_defaults(pytestconfig, request):
            assert pytestconfig is request.config
            assert pytestconfig.getoption("--skip-exe") is False
            assert request.config.getoption("only_exe") is False
            assert pytestconfig.getoption("--test-images") is False
            assert request.config.getoption("test_images", True) is False
            assert pytestconfig.getoption("-I") is False
            assert request.config.getoption("color") is True
            assert pytestconfig.getoption("browser") == "firefox"
            assert request.config.getoption("--engine") == "webkit"
            assert request.config.getoption("count") == 3
            assert pytestconfig.getoption("empty", True) is None
            assert pytestconfig.getoption("override") is True
            for name in ("engine", "missing", "dynamic", "--old", "--new", "--one", "--two", "shared"):
                with pytest.raises(ValueError, match="no option named"):
                    request.config.getoption(name)
        "#,
    );
    context.write_file(
        "conftest.py",
        r#"
        SKIP_EXE = "--skip-exe"
        ONLY_EXE = "--only-exe"
        REBOUND = "--old"

        def pytest_addoption(parser):
            parser.addoption(SKIP_EXE, action="store_true")
            parser.addoption(ONLY_EXE, action="store_true")
            parser.addoption(REBOUND, action="store_true")
            parser.addoption("-I", "--test-images", action="store_true")
            parser.addoption("--color", action="store_false")
            parser.addoption("--engine", dest="browser", default="webkit")
            parser.addoption("--count", default=3)
            parser.addoption("--empty", default=None)
            parser.addoption("--override", action="store_true", default=True)
            parser.addoption("--dynamic", action="store_true", default=choose())
            parser.addoption("--one", dest="shared", default=True)
            parser.addoption("--two", dest="shared", default=False)
            raise AssertionError("hook must never run")

        REBOUND = "--new"
        "#,
    );
    let mut command = context.command_no_parallel();
    command.env("KARVA_PYTEST_OPTIONS", r#"{"browser":"firefox"}"#);
    assert_cmd_snapshot!(command, @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_defaults(pytestconfig, request)
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn request_getoption_sibling_conftests() {
    let context = TestContext::with_file(
        "a/test_a.py",
        "def test_a(pytestconfig): assert pytestconfig.getoption('local') == -1\n",
    );
    context.write_file(
        "a/conftest.py",
        "def pytest_addoption(parser): parser.addoption('--local', default=-1)\n",
    );
    context.write_file(
        "b/test_b.py",
        r#"
        def test_b(request, pytestconfig):
            assert request.config is pytestconfig
            assert pytestconfig.getoption("local", None) is None
        "#,
    );
    let mut command = context.command_no_parallel();
    command.env_remove("KARVA_PYTEST_OPTIONS");
    assert_cmd_snapshot!(command, @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] a.test_a::test_a(pytestconfig)
            PASS [TIME] b.test_b::test_b(request, pytestconfig)
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}
