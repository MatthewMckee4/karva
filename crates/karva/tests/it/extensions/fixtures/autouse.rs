use indoc::formatdoc;
use insta::allow_duplicates;
use insta_cmd::assert_cmd_snapshot;
use rstest::rstest;

use crate::common::TestContext;
use crate::extensions::get_auto_use_kw;

#[rstest]
fn autouse_fixtures_wrap_requested_fixtures(#[values("pytest", "karva")] framework: &str) {
    let auto_use_kw = get_auto_use_kw(framework);
    let conftest = format!(
        r#"
import {framework}

events = []

@{framework}.fixture({auto_use_kw}=True)
def guard():
    events.append("guard setup")
    yield
    events.append("guard teardown")
"#
    );
    let tests = format!(
        r#"
import {framework}
from .conftest import events

@{framework}.fixture
def first():
    events.append("first setup")
    yield
    events.append("first teardown")

@{framework}.fixture
def inner():
    events.append("inner setup")
    yield
    events.append("inner teardown")

@{framework}.fixture
def outer(inner):
    events.append("outer setup")
    yield
    events.append("outer teardown")

def test_fixtures(first, outer):
    events.append("test")

def test_fixture_order():
    assert events[:-1] == [
        "guard setup", "first setup", "inner setup", "outer setup", "test",
        "outer teardown", "inner teardown", "first teardown", "guard teardown",
    ], events
"#
    );
    let context = TestContext::with_files([
        ("suite/conftest.py", conftest.as_str()),
        ("suite/test_order.py", tests.as_str()),
    ]);

    allow_duplicates! {
        assert_cmd_snapshot!(context.command_no_parallel(), @"
        success: true
        exit_code: 0
        ----- stdout -----
            Starting 2 tests across 1 worker
                PASS [TIME] suite.test_order::test_fixtures(first=None, outer=None)
                PASS [TIME] suite.test_order::test_fixture_order
        ────────────
             Summary [TIME] 2 tests run: 2 passed, 0 skipped

        ----- stderr -----
        ");
    }
}

#[rstest]
fn function_autouse_reuses_package_autouse_with_shadowed_dependency(
    #[values("pytest", "karva")] framework: &str,
) {
    let auto_use_kw = get_auto_use_kw(framework);
    let conftest = format!(
        r#"
import {framework}

@{framework}.fixture(scope="session")
def session_value():
    return "package"

@{framework}.fixture(scope="package", {auto_use_kw}=True)
def package_value(session_value):
    return session_value
"#
    );
    let tests = format!(
        r#"
import {framework}

@{framework}.fixture(scope="session")
def session_value():
    raise AssertionError("the package fixture is already cached")

@{framework}.fixture({auto_use_kw}=True)
def function_value():
    return "function"

def test_cached_package_fixture(package_value, function_value):
    assert package_value == "package"
    assert function_value == "function"
"#
    );
    let context = TestContext::with_files([
        ("suite/conftest.py", conftest.as_str()),
        ("suite/test_cached.py", tests.as_str()),
    ]);

    allow_duplicates! {
        assert_cmd_snapshot!(context.command_no_parallel(), @"
        success: true
        exit_code: 0
        ----- stdout -----
            Starting 1 test across 1 worker
                PASS [TIME] suite.test_cached::test_cached_package_fixture(package_value='package', function_value='function')
        ────────────
             Summary [TIME] 1 test run: 1 passed, 0 skipped

        ----- stderr -----
        ");
    }
}

#[rstest]
fn test_function_scope_auto_use_fixture(#[values("pytest", "karva")] framework: &str) {
    let auto_use_kw = get_auto_use_kw(framework);
    let context = TestContext::with_file(
        "test.py",
        format!(
            r#"
import {framework}

arr = []

@{framework}.fixture(scope="function", {auto_use_kw}=True)
def auto_function_fixture():
    arr.append(1)
    yield
    arr.append(2)

def test_something():
    assert arr == [1]

def test_something_else():
    assert arr == [1, 2, 1]
"#
        ),
    );

    allow_duplicates! {
        assert_cmd_snapshot!(context.command_no_parallel(), @"
        success: true
        exit_code: 0
        ----- stdout -----
            Starting 2 tests across 1 worker
                PASS [TIME] test::test_something
                PASS [TIME] test::test_something_else
        ────────────
             Summary [TIME] 2 tests run: 2 passed, 0 skipped

        ----- stderr -----
        ");
    }
}

#[rstest]
fn test_module_auto_use_fixture_is_shared_and_finalized(
    #[values("pytest", "karva")] framework: &str,
) {
    let auto_use_kw = get_auto_use_kw(framework);
    let context = TestContext::with_file(
        "test.py",
        format!(
            r#"
from pathlib import Path
import {framework}

calls = []

@{framework}.fixture(scope="module", {auto_use_kw}=True)
def automatic():
    calls.append("setup")
    yield
    Path("cleaned-up").write_text("teardown")

def test_first():
    assert calls == ["setup"]
    assert not Path("cleaned-up").exists()

def test_second():
    assert calls == ["setup"]
    assert not Path("cleaned-up").exists()
"#
        ),
    );
    allow_duplicates! {
        assert_cmd_snapshot!(context.command_no_parallel(), @"
        success: true
        exit_code: 0
        ----- stdout -----
            Starting 2 tests across 1 worker
                PASS [TIME] test::test_first
                PASS [TIME] test::test_second
        ────────────
             Summary [TIME] 2 tests run: 2 passed, 0 skipped

        ----- stderr -----
        ");
    }
    assert_eq!(context.read_file("cleaned-up"), "teardown");
}

#[rstest]
fn test_package_auto_use_fixture_is_shared_and_finalized(
    #[values("pytest", "karva")] framework: &str,
) {
    let auto_use_kw = get_auto_use_kw(framework);
    let context = TestContext::with_file(
        "test.py",
        format!(
            r#"
from pathlib import Path
import {framework}

calls = []

@{framework}.fixture(scope="package", {auto_use_kw}=True)
def automatic():
    calls.append("setup")
    yield
    Path("cleaned-up").write_text("teardown")

def test_first():
    assert calls == ["setup"]
    assert not Path("cleaned-up").exists()

def test_second():
    assert calls == ["setup"]
    assert not Path("cleaned-up").exists()
"#
        ),
    );
    allow_duplicates! {
        assert_cmd_snapshot!(context.command_no_parallel(), @"
        success: true
        exit_code: 0
        ----- stdout -----
            Starting 2 tests across 1 worker
                PASS [TIME] test::test_first
                PASS [TIME] test::test_second
        ────────────
             Summary [TIME] 2 tests run: 2 passed, 0 skipped

        ----- stderr -----
        ");
    }
    assert_eq!(context.read_file("cleaned-up"), "teardown");
}

#[rstest]
fn test_session_auto_use_fixture_is_shared_and_finalized(
    #[values("pytest", "karva")] framework: &str,
) {
    let auto_use_kw = get_auto_use_kw(framework);
    let context = TestContext::with_file(
        "test.py",
        format!(
            r#"
from pathlib import Path
import {framework}

calls = []

@{framework}.fixture(scope="session", {auto_use_kw}=True)
def automatic():
    calls.append("setup")
    yield
    Path("cleaned-up").write_text("teardown")

def test_first():
    assert calls == ["setup"]
    assert not Path("cleaned-up").exists()

def test_second():
    assert calls == ["setup"]
    assert not Path("cleaned-up").exists()
"#
        ),
    );
    allow_duplicates! {
        assert_cmd_snapshot!(context.command_no_parallel(), @"
        success: true
        exit_code: 0
        ----- stdout -----
            Starting 2 tests across 1 worker
                PASS [TIME] test::test_first
                PASS [TIME] test::test_second
        ────────────
             Summary [TIME] 2 tests run: 2 passed, 0 skipped

        ----- stderr -----
        ");
    }
    assert_eq!(context.read_file("cleaned-up"), "teardown");
}

#[rstest]
fn test_auto_use_fixture(#[values("pytest", "karva")] framework: &str) {
    let auto_use_kw = get_auto_use_kw(framework);
    let context = TestContext::with_file(
        "test.py",
        format!(
            r#"
                from {framework} import fixture

                @fixture
                def first_entry():
                    return "a"

                @fixture
                def order(first_entry):
                    return []

                @fixture({auto_use_kw}=True)
                def append_first(order, first_entry):
                    return order.append(first_entry)

                def test_string_only(order, first_entry):
                    assert order == [first_entry]

                def test_string_and_int(order, first_entry):
                    order.append(2)
                    assert order == [first_entry, 2]
                "#
        ),
    );

    allow_duplicates! {
        assert_cmd_snapshot!(context.command_no_parallel(), @"
        success: true
        exit_code: 0
        ----- stdout -----
            Starting 2 tests across 1 worker
                PASS [TIME] test::test_string_only(order=['a'], first_entry='a')
                PASS [TIME] test::test_string_and_int(order=['a'], first_entry='a')
        ────────────
             Summary [TIME] 2 tests run: 2 passed, 0 skipped

        ----- stderr -----
        ");
    }
}
#[test]
fn test_auto_use_fixture_in_parent_module() {
    let context = TestContext::with_files([
        (
            "foo/conftest.py",
            "
            import karva

            arr = []

            @karva.fixture(auto_use=True)
            def global_fixture():
                arr.append(1)
                yield
                arr.append(2)
            ",
        ),
        (
            "foo/inner/test_file2.py",
            "
            from ..conftest import arr

            def test_function1():
                assert arr == [1], arr

            def test_function2():
                assert arr == [1, 2, 1], arr
            ",
        ),
    ]);

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] foo.inner.test_file2::test_function1
            PASS [TIME] foo.inner.test_file2::test_function2
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_auto_use_fixture_setup_failure() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import karva

@karva.fixture(auto_use=True)
def failing_fixture():
    raise RuntimeError("Setup failed!")

def test_something():
    assert True

def test_something_else():
    assert True
"#,
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @r#"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 2 tests across 1 worker
           ERROR [TIME] test::test_something
           ERROR [TIME] test::test_something_else

    failures:

    test::test_something (uses auto-use fixture `failing_fixture`):
    test::test_something_else (uses auto-use fixture `failing_fixture`):

    error[fixture-failure]: Fixture `failing_fixture` failed
     --> test.py:5:5
      |
    5 | def failing_fixture():
      |     ^^^^^^^^^^^^^^^
    info: Fixture failed here
     --> test.py:6:5
      |
    6 |     raise RuntimeError("Setup failed!")
      |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: Setup failed!

    ────────────
         Summary [TIME] 2 tests run: 0 passed, 2 errors, 0 skipped

    ----- stderr -----
    "#);
}

#[test]
fn test_auto_use_fixture_teardown_failure() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import karva

@karva.fixture(auto_use=True)
def failing_teardown_fixture():
    yield
    raise RuntimeError("Teardown failed!")

def test_something():
    assert True


"#,
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test::test_something

    failures:

    test::test_something:

    error[invalid-fixture-finalizer]: Discovered an invalid fixture finalizer `failing_teardown_fixture`
     --> test.py:5:5
      |
    5 | def failing_teardown_fixture():
      |     ^^^^^^^^^^^^^^^^^^^^^^^^
    info: Failed to reset fixture: Teardown failed!

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_scoped_auto_use_setup_failure_runs_registered_finalizers() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import karva

@karva.fixture(scope="module", auto_use=True)
def failing_teardown_fixture():
    yield
    raise RuntimeError("Teardown failed!")

@karva.fixture(scope="module", auto_use=True)
def failing_setup_fixture():
    raise RuntimeError("Setup failed!")

def test_unreachable():
    raise AssertionError("test body ran")
"#,
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @r#"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test::test_unreachable

    failures:

    test::test_unreachable (uses auto-use fixture `failing_setup_fixture`):

    error[fixture-failure]: Fixture `failing_setup_fixture` failed
      --> test.py:10:5
       |
    10 | def failing_setup_fixture():
       |     ^^^^^^^^^^^^^^^^^^^^^
    info: Fixture failed here
      --> test.py:11:5
       |
    11 |     raise RuntimeError("Setup failed!")
       |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: Setup failed!

    error[invalid-fixture-finalizer]: Discovered an invalid fixture finalizer `failing_teardown_fixture`
     --> test.py:5:5
      |
    5 | def failing_teardown_fixture():
      |     ^^^^^^^^^^^^^^^^^^^^^^^^
    info: Failed to reset fixture: Teardown failed!

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    "#);
}

#[test]
fn test_auto_use_fixture_with_failing_dependency() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import karva

@karva.fixture
def failing_dep():
    raise ValueError("Dependency failed!")

@karva.fixture(auto_use=True)
def auto_fixture(failing_dep):
    return "should not reach here"

def test_something():
    assert True
"#,
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @r#"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test::test_something

    failures:

    test::test_something (uses auto-use fixture `auto_fixture`):

    error[fixture-failure]: Fixture `failing_dep` failed
     --> test.py:5:5
      |
    5 | def failing_dep():
      |     ^^^^^^^^^^^
    info: Fixture `auto_fixture` requires `failing_dep`
     --> test.py:9:5
      |
    9 | def auto_fixture(failing_dep):
      |     ^^^^^^^^^^^^
    info: Fixture failed here
     --> test.py:6:5
      |
    6 |     raise ValueError("Dependency failed!")
      |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: Dependency failed!

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    "#);
}

#[test]
fn test_scoped_auto_use_fixture_setup_failure() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import karva

@karva.fixture(scope="module", auto_use=True)
def failing_scoped_fixture():
    raise RuntimeError("Scoped fixture failed!")

def test_first():
    assert True

def test_second():
    assert True
"#,
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @r#"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 2 tests across 1 worker
           ERROR [TIME] test::test_first
           ERROR [TIME] test::test_second

    failures:

    test::test_first (uses auto-use fixture `failing_scoped_fixture`):
    test::test_second (uses auto-use fixture `failing_scoped_fixture`):

    error[fixture-failure]: Fixture `failing_scoped_fixture` failed
     --> test.py:5:5
      |
    5 | def failing_scoped_fixture():
      |     ^^^^^^^^^^^^^^^^^^^^^^
    info: Fixture failed here
     --> test.py:6:5
      |
    6 |     raise RuntimeError("Scoped fixture failed!")
      |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: Scoped fixture failed!

    ────────────
         Summary [TIME] 2 tests run: 0 passed, 2 errors, 0 skipped

    ----- stderr -----
    "#);
}

#[rstest]
fn test_nearest_conftest_auto_use_fixture_shadows_outer_fixture(
    #[values("pytest", "karva")] framework: &str,
) {
    let auto_use_kw = get_auto_use_kw(framework);
    let context = TestContext::new();
    context.write_file(
        "conftest.py",
        format!(
            r#"
import {framework}

@{framework}.fixture({auto_use_kw}=True)
def selected_fixture():
    return "outer"
"#
        ),
    );
    context.write_file(
        "nested/conftest.py",
        format!(
            r#"
import {framework}

@{framework}.fixture({auto_use_kw}=True)
def selected_fixture():
    return "inner"
"#
        ),
    );
    context.write_file(
        "nested/test_example.py",
        r#"
def test_selected_fixture(selected_fixture):
    assert selected_fixture == "inner"
"#,
    );

    allow_duplicates! {
        assert_cmd_snapshot!(context.command_no_parallel(), @"
        success: true
        exit_code: 0
        ----- stdout -----
            Starting 1 test across 1 worker
                PASS [TIME] nested.test_example::test_selected_fixture(selected_fixture='inner')
        ────────────
             Summary [TIME] 1 test run: 1 passed, 0 skipped

        ----- stderr -----
        ");
    }
}

/// Mirrors the cibuildwheel scenario exactly: multiple autouse fixtures in a subdirectory
/// conftest, where one depends on a non-autouse fixture from the parent conftest.
///
/// Before the fix for #633/#635, only the first autouse fixture from each conftest
/// was applied (due to a spurious `break`). The second autouse (`set_second`) would
/// never run, and `fake_pkg` (which depends on a parent fixture) would also be missed.
#[rstest]
fn test_multiple_autouse_fixtures_in_subdirectory_conftest(
    #[values("pytest", "karva")] framework: &str,
) {
    let auto_use_kw = get_auto_use_kw(framework);
    let parent_conftest = format!(
        r#"
import {framework}

@{framework}.fixture
def parent_value():
    return "from_parent"
"#
    );
    let sub_conftest = format!(
        r#"
import {framework}

@{framework}.fixture({auto_use_kw}=True)
def first_autouse(monkeypatch):
    monkeypatch.setenv("FIRST_SET", "yes")

@{framework}.fixture({auto_use_kw}=True)
def second_autouse(monkeypatch, parent_value):
    monkeypatch.setenv("SECOND_SET", parent_value)
"#
    );
    let context = TestContext::with_files([
        ("unit_test/conftest.py", parent_conftest.as_str()),
        ("unit_test/main_tests/conftest.py", sub_conftest.as_str()),
        (
            "unit_test/main_tests/test_something.py",
            "
import os

def test_both_autouse_ran():
    assert os.environ.get('FIRST_SET') == 'yes', os.environ.get('FIRST_SET')
    assert os.environ.get('SECOND_SET') == 'from_parent', os.environ.get('SECOND_SET')
",
        ),
    ]);

    allow_duplicates! {
        assert_cmd_snapshot!(context.command_no_parallel(), @"
        success: true
        exit_code: 0
        ----- stdout -----
            Starting 1 test across 1 worker
                PASS [TIME] unit_test.main_tests.test_something::test_both_autouse_ran
        ────────────
             Summary [TIME] 1 test run: 1 passed, 0 skipped

        ----- stderr -----
        ");
    }
}

/// All autouse fixtures in a module must be applied, not just the first one.
#[rstest]
fn test_multiple_auto_use_fixtures(#[values("pytest", "karva")] framework: &str) {
    let auto_use_kw = get_auto_use_kw(framework);
    let context = TestContext::with_file(
        "test.py",
        format!(
            r#"
import {framework}

arr = []

@{framework}.fixture({auto_use_kw}=True)
def first_fixture():
    arr.append("first")

@{framework}.fixture({auto_use_kw}=True)
def second_fixture():
    arr.append("second")

def test_both_fixtures_run():
    assert arr == ["first", "second"], arr
"#
        ),
    );

    allow_duplicates! {
        assert_cmd_snapshot!(context.command_no_parallel(), @"
        success: true
        exit_code: 0
        ----- stdout -----
            Starting 1 test across 1 worker
                PASS [TIME] test::test_both_fixtures_run
        ────────────
             Summary [TIME] 1 test run: 1 passed, 0 skipped

        ----- stderr -----
        ");
    }
}

#[rstest]
#[case("nested/conftest.py", "function", "function")]
#[case("nested/conftest.py", "module", "module")]
#[case("nested/test_example.py", "function", "module")]
#[case("nested/test_example.py", "module", "function")]
fn inherited_autouse_uses_non_autouse_override(
    #[values("pytest", "karva")] framework: &str,
    #[case] override_path: &str,
    #[case] parent_scope: &str,
    #[case] override_scope: &str,
) {
    let context = TestContext::with_file(
        "conftest.py",
        format!(
            r#"
from pathlib import Path
import {framework}

@{framework}.fixture(scope="{parent_scope}", {auto_use_kw}=True)
def selected_fixture():
    Path("parent-ran").touch()
    return "parent"
"#,
            auto_use_kw = get_auto_use_kw(framework),
        ),
    );
    context.write_file(
        override_path,
        format!(
            r#"
from pathlib import Path
import {framework}

@{framework}.fixture(scope="{override_scope}")
def selected_fixture():
    Path("override-ran").touch()
    yield "override"
    Path("override-ran").unlink()
"#,
        ),
    );
    let tests = r#"
from pathlib import Path

def test_inherited_autouse():
    assert Path("override-ran").exists()
    assert not Path("parent-ran").exists()

def test_inherited_autouse_again():
    assert Path("override-ran").exists()
    assert not Path("parent-ran").exists()
"#;
    if override_path.ends_with("conftest.py") {
        context.write_file("nested/test_example.py", tests);
    } else {
        let source = context.read_file(override_path);
        context.write_file(
            override_path,
            formatdoc!(
                r"
                    {source}
                    {tests}"
            ),
        );
    }

    assert_cmd_snapshot!(context.command_no_parallel().arg("--status-level=none"), @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}
