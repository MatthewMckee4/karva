use indoc::indoc;
use insta::allow_duplicates;
use insta_cmd::assert_cmd_snapshot;
use rstest::rstest;

use crate::common::TestContext;

#[rstest]
fn request_getfixturevalue_resolves_a_fixture_outside_the_signature(
    #[values("karva", "pytest")] framework: &str,
) {
    let source = format!(
        r#"
            import {framework}

            calls = []

            @{framework}.fixture
            def value():
                calls.append("setup")
                return 42

            @{framework}.fixture
            def dynamic(request):
                return request.getfixturevalue("value")

            def test_dynamic(dynamic):
                assert dynamic == 42
                assert calls == ["setup"]
        "#
    );
    let context = TestContext::with_file("test.py", source);
    allow_duplicates! {
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_dynamic(dynamic=42)
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    "
    );
    }
}

#[test]
fn request_getfixturevalue_reports_recursive_dependencies() {
    let context = TestContext::with_file(
        "test.py",
        indoc! {r#"
            import karva

            @karva.fixture
            def first(request):
                return request.getfixturevalue("second")

            @karva.fixture
            def second(first):
                return first

            def test_cycle(first):
                pass
        "#},
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @r#"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test::test_cycle

    failures:

    test::test_cycle (requires fixture `first`):

    error[fixture-failure]: Fixture `first` failed
     --> test.py:4:5
      |
    4 | def first(request):
      |     ^^^^^
    info: Fixture ran with arguments:
    info:   `request`: `<FixtureRequest 'first'>`
    info: Fixture failed here
     --> test.py:5:5
      |
    5 |     return request.getfixturevalue("second")
      |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: recursive dependency involving fixture 'first'

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    "#
    );
}

#[test]
fn request_getfixturevalue_reports_scope_mismatch() {
    let context = TestContext::with_file(
        "test.py",
        indoc! {r#"
            import karva

            @karva.fixture(scope="module")
            def module_value(request):
                return request.getfixturevalue("function_value")

            @karva.fixture
            def function_value():
                return 42

            def test_scope(module_value):
                pass
        "#},
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @r#"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test::test_scope

    failures:

    test::test_scope (requires fixture `module_value`):

    error[fixture-failure]: Fixture `module_value` failed
     --> test.py:4:5
      |
    4 | def module_value(request):
      |     ^^^^^^^^^^^^
    info: Fixture ran with arguments:
    info:   `request`: `<FixtureRequest 'module_val...`
    info: Fixture failed here
     --> test.py:5:5
      |
    5 |     return request.getfixturevalue("function_value")
      |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: ScopeMismatch: module-scoped fixture 'module_value' cannot access function-scoped fixture 'function_value'

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    "#
    );
}
