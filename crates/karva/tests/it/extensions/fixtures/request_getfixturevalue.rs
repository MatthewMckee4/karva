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

#[rstest]
fn request_getfixturevalue_reuses_nested_values_and_tears_them_down(
    #[values("karva", "pytest")] framework: &str,
) {
    let source = format!(
        r#"
            import {framework}

            events = []

            @{framework}.fixture
            def leaf():
                events.append("open")
                yield "leaf"
                events.append("close")

            @{framework}.fixture
            def nested(request):
                first = request.getfixturevalue("leaf")
                second = request.getfixturevalue("leaf")
                assert first is second
                return first

            def test_nested(nested):
                assert events == ["open"]

            def test_teardown():
                assert events == ["open", "close"]
        "#
    );
    let context = TestContext::with_file("test.py", source);
    allow_duplicates! {
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test::test_nested(nested='leaf')
            PASS [TIME] test::test_teardown
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    "
    );
    }
}

#[test]
fn module_fixture_request_remains_valid_during_its_teardown() {
    let context = TestContext::with_file(
        "test.py",
        indoc! {r#"
            import karva

            @karva.fixture(scope="module")
            def shared():
                return "shared"

            @karva.fixture(scope="module")
            def owner(request):
                value = request.getfixturevalue("shared")
                yield value
                assert request.getfixturevalue("shared") == value

            def test_owner(owner):
                assert owner == "shared"
        "#},
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_owner(owner='shared')
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    "
    );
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

#[test]
fn request_getfixturevalue_reports_unavailable_parameter() {
    let context = TestContext::with_file(
        "test.py",
        indoc! {r#"
            import karva

            @karva.fixture(params=[1, 2])
            def choice(request):
                return request.param

            @karva.fixture
            def dynamic(request):
                return request.getfixturevalue("choice")

            def test_dynamic(dynamic):
                pass
        "#},
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @r#"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test::test_dynamic

    failures:

    test::test_dynamic (requires fixture `dynamic`):

    error[fixture-failure]: Fixture `dynamic` failed
     --> test.py:8:5
      |
    8 | def dynamic(request):
      |     ^^^^^^^
    info: Fixture ran with arguments:
    info:   `request`: `<FixtureRequest 'dynamic'>`
    info: Fixture failed here
     --> test.py:9:5
      |
    9 |     return request.getfixturevalue("choice")
      |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: fixture 'choice' has no parameter defined for this test

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    "#
    );
}

#[test]
fn request_getfixturevalue_reports_missing_fixture() {
    let context = TestContext::with_file(
        "test.py",
        indoc! {r#"
            import karva

            @karva.fixture
            def dynamic(request):
                return request.getfixturevalue("missing")

            def test_dynamic(dynamic):
                pass
        "#},
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @r#"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test::test_dynamic

    failures:

    test::test_dynamic (requires fixture `dynamic`):

    error[fixture-failure]: Fixture `dynamic` failed
     --> test.py:4:5
      |
    4 | def dynamic(request):
      |     ^^^^^^^
    info: Fixture ran with arguments:
    info:   `request`: `<FixtureRequest 'dynamic'>`
    info: Fixture failed here
     --> test.py:5:5
      |
    5 |     return request.getfixturevalue("missing")
      |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: fixture 'missing' not found

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    "#
    );
}

#[test]
fn escaped_request_is_invalid_after_its_test_finishes() {
    let context = TestContext::with_file(
        "test.py",
        indoc! {r#"
            import karva

            requests = []

            @karva.fixture
            def capture(request):
                requests.append(request)
                return None

            @karva.fixture
            def value():
                return 42

            def test_capture(capture):
                pass

            def test_escaped_request():
                requests[0].getfixturevalue("value")
        "#},
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @r#"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test::test_capture(capture=None)
            FAIL [TIME] test::test_escaped_request

    failures:

    test::test_escaped_request:

    error[test-failure]: Test `test_escaped_request` failed
      --> test.py:17:5
       |
    17 | def test_escaped_request():
       |     ^^^^^^^^^^^^^^^^^^^^
    info: Test failed here
      --> test.py:18:5
       |
    18 |     requests[0].getfixturevalue("value")
       |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: fixture request is no longer active

    ────────────
         Summary [TIME] 2 tests run: 1 passed, 1 failed, 0 skipped

    ----- stderr -----
    "#
    );
}

#[test]
fn escaped_request_is_invalid_after_fixture_setup_fails() {
    let context = TestContext::with_file(
        "test.py",
        indoc! {r#"
            import karva

            requests = []

            @karva.fixture
            def failed(request):
                requests.append(request)
                raise RuntimeError("setup failed")

            @karva.fixture
            def value():
                return 42

            def test_failed(failed):
                pass

            def test_escaped_request():
                requests[0].getfixturevalue("value")
        "#},
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @r#"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 2 tests across 1 worker
           ERROR [TIME] test::test_failed
            FAIL [TIME] test::test_escaped_request

    failures:

    test::test_escaped_request:

    error[test-failure]: Test `test_escaped_request` failed
      --> test.py:17:5
       |
    17 | def test_escaped_request():
       |     ^^^^^^^^^^^^^^^^^^^^
    info: Test failed here
      --> test.py:18:5
       |
    18 |     requests[0].getfixturevalue("value")
       |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: fixture request is no longer active

    test::test_failed (requires fixture `failed`):

    error[fixture-failure]: Fixture `failed` failed
     --> test.py:6:5
      |
    6 | def failed(request):
      |     ^^^^^^
    info: Fixture ran with arguments:
    info:   `request`: `<FixtureRequest 'failed'>`
    info: Fixture failed here
     --> test.py:8:5
      |
    8 |     raise RuntimeError("setup failed")
      |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: setup failed

    ────────────
         Summary [TIME] 2 tests run: 0 passed, 1 failed, 1 error, 0 skipped

    ----- stderr -----
    "#
    );
}

#[rstest]
fn request_finalizers_and_dynamic_lookup_preserve_teardown_order(
    #[values("karva", "pytest")] framework: &str,
) {
    let source = format!(
        r#"
            import {framework}

            events = []

            @{framework}.fixture
            def leaf():
                events.append("leaf setup")
                yield "leaf"
                events.append("leaf teardown")

            @{framework}.fixture
            def owner(request):
                events.append("owner setup")
                value = request.getfixturevalue("leaf")
                request.addfinalizer(lambda: events.append("owner callback"))
                yield value
                events.append("owner teardown")

            def test_owner(owner):
                assert events == ["owner setup", "leaf setup"]

            def test_teardown_order():
                assert events == [
                    "owner setup",
                    "leaf setup",
                    "owner teardown",
                    "owner callback",
                    "leaf teardown",
                ]
        "#
    );
    let context = TestContext::with_file("test.py", source);
    allow_duplicates! {
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test::test_owner(owner='leaf')
            PASS [TIME] test::test_teardown_order
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    "
    );
    }
}

#[rstest]
fn class_scoped_dynamic_lookup_uses_class_lifetime(#[values("karva", "pytest")] framework: &str) {
    let source = format!(
        r#"
            import {framework}

            events = []

            @{framework}.fixture(scope="class")
            def leaf():
                events.append("leaf setup")
                yield "leaf"
                events.append("leaf teardown")

            @{framework}.fixture(scope="class")
            def owner(request):
                events.append("owner setup")
                assert request.node.name == "TestOwner"
                assert request.node.nodeid.endswith("::TestOwner")
                value = request.getfixturevalue("leaf")
                yield value
                events.append("owner teardown")

            class TestOwner:
                def test_one(self, owner):
                    assert events == ["owner setup", "leaf setup"]

                def test_two(self, owner):
                    assert owner == "leaf"
                    assert events == ["owner setup", "leaf setup"]

            def test_after_class():
                assert events == [
                    "owner setup",
                    "leaf setup",
                    "owner teardown",
                    "leaf teardown",
                ]
        "#
    );
    let context = TestContext::with_file("test.py", source);
    allow_duplicates! {
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 3 tests across 1 worker
            PASS [TIME] test::TestOwner::test_one(owner='leaf')
            PASS [TIME] test::TestOwner::test_two(owner='leaf')
            PASS [TIME] test::test_after_class
    ────────────
         Summary [TIME] 3 tests run: 3 passed, 0 skipped

    ----- stderr -----
    "
    );
    }
}

#[rstest]
fn class_defined_dynamic_fixtures_share_the_retained_instance(
    #[values("karva", "pytest")] framework: &str,
) {
    let source = format!(
        r#"
            import {framework}

            owners = []

            class TestFixtures:
                @{framework}.fixture(scope="class")
                def base(self):
                    owners.append(self)
                    return "base"

                @{framework}.fixture(scope="class")
                def dynamic(self, request):
                    owners.append(self)
                    assert request.getfixturevalue("base") == "base"
                    return "dynamic"

                def test_one(self, dynamic):
                    assert dynamic == "dynamic"
                    assert len(owners) == 2
                    assert owners[0] is owners[1]

                def test_two(self, dynamic):
                    assert dynamic == "dynamic"
                    assert len(owners) == 2
                    assert owners[0] is not self
        "#
    );
    let context = TestContext::with_file("test.py", source);
    allow_duplicates! {
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test::TestFixtures::test_one(dynamic='dynamic')
            PASS [TIME] test::TestFixtures::test_two(dynamic='dynamic')
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    "
    );
    }
}
