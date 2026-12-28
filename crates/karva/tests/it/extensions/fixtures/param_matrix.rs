use indoc::indoc;
use insta_cmd::assert_cmd_snapshot;

use crate::common::TestContext;

#[test]
fn async_parametrized_fixture_reaches_nested_fixture_and_tears_down() {
    let context = TestContext::with_file(
        "test.py",
        indoc! {r#"
            import karva

            events = []

            @karva.fixture(params=[1, 2], ids=["one", "two"])
            async def resource(request):
                events.append(("open", request.param))
                yield request.param
                events.append(("close", request.param))

            @karva.fixture
            async def wrapped(resource):
                return resource * 10

            async def test_value(wrapped):
                assert wrapped in (10, 20)
        "#},
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_value(one)
            PASS [TIME] test::test_value(two)
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn indirect_selection_preserves_direct_values_and_dependent_fixtures() {
    let context = TestContext::with_file(
        "test.py",
        indoc! {r#"
            import pytest

            @pytest.fixture
            def backend(request):
                return request.param.upper()

            @pytest.fixture
            def label(backend):
                return f"backend={backend}"

            @pytest.mark.parametrize(
                "backend, expected",
                [("sqlite", "backend=SQLITE"), ("postgres", "backend=POSTGRES")],
                indirect=["backend"],
            )
            def test_backend(label, expected):
                assert label == expected
        "#},
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_backend('sqlite'-'backend=SQLITE')
            PASS [TIME] test::test_backend('postgres'-'backend=POSTGRES')
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn parametrized_fixture_teardown_failure_is_reported_for_each_case() {
    let context = TestContext::with_file(
        "test.py",
        indoc! {r#"
            import karva

            @karva.fixture(params=[1, 2], ids=["one", "two"])
            def broken(request):
                yield request.param
                raise RuntimeError(f"teardown {request.param}")

            def test_broken(broken):
                assert broken in (1, 2)
        "#},
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test::test_broken(one)
           ERROR [TIME] test::test_broken(two)

    failures:

    test::test_broken(one):

    error[invalid-fixture-finalizer]: Discovered an invalid fixture finalizer `broken`
     --> test.py:4:5
      |
    4 | def broken(request):
      |     ^^^^^^
    info: Failed to reset fixture: teardown 1

    test::test_broken(two):

    error[invalid-fixture-finalizer]: Discovered an invalid fixture finalizer `broken`
     --> test.py:4:5
      |
    4 | def broken(request):
      |     ^^^^^^
    info: Failed to reset fixture: teardown 2

    ────────────
         Summary [TIME] 2 tests run: 0 passed, 2 errors, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn indirect_parameter_scope_mismatch_is_reported_before_fixture_body() {
    let context = TestContext::with_file(
        "test.py",
        indoc! {r#"
            import pytest

            @pytest.fixture
            def dependency():
                return 40

            @pytest.fixture(scope="module")
            def resource(request, dependency):
                raise AssertionError("fixture body should not run")

            @pytest.mark.parametrize("resource", [2], indirect=True, scope="module")
            def test_resource(resource):
                raise AssertionError("test body should not run")
        "#},
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test::test_resource(2)

    failures:

    test::test_resource(2) (requires fixture `resource`):

    error[fixture-failure]: Fixture `resource` failed
     --> test.py:8:5
      |
    8 | def resource(request, dependency):
      |     ^^^^^^^^
    info: ScopeMismatch: module-scoped fixture 'resource' cannot access function-scoped fixture 'dependency'

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn module_scoped_parametrized_fixture_is_shared_per_parameter() {
    let context = TestContext::with_files([
        (
            "conftest.py",
            indoc! {r#"
                import karva

                calls = []

                @karva.fixture(scope="module", params=["a", "b"])
                def shared(request):
                    calls.append(request.param)
                    return request.param
            "#},
        ),
        (
            "test.py",
            indoc! {r#"
                from conftest import calls

                def test_first(shared):
                    assert shared in ("a", "b")

                def test_independent():
                    assert calls == ["a", "b"]

                def test_second(shared):
                    assert calls.count(shared) == 1
            "#},
        ),
    ]);

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 3 tests across 1 worker
            PASS [TIME] test::test_first('a')
            PASS [TIME] test::test_second('a')
            PASS [TIME] test::test_first('b')
            PASS [TIME] test::test_second('b')
            PASS [TIME] test::test_independent
    ────────────
         Summary [TIME] 5 tests run: 5 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn module_fixture_axes_reuse_the_active_value_across_rounds() {
    let context = TestContext::with_file(
        "test.py",
        indoc! {r#"
            import pytest

            events = []

            @pytest.fixture(scope="module", params=["A", "B"])
            def left(request):
                events.append("+" + request.param)
                yield request.param
                events.append("-" + request.param)

            @pytest.fixture(scope="module", params=["x", "y"])
            def right(request):
                events.append("+" + request.param)
                yield request.param
                events.append("-" + request.param)

            def test_first(left, right):
                events.append(left + right)

            def test_second(left, right):
                assert events[-1] == left + right

            def test_sequence():
                assert events == ["+A", "+x", "Ax", "-x", "+y", "Ay",
                                  "-A", "+B", "By", "-y", "+x", "Bx"]
        "#},
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 3 tests across 1 worker
            PASS [TIME] test::test_first('A'-'x')
            PASS [TIME] test::test_second('A'-'x')
            PASS [TIME] test::test_first('A'-'y')
            PASS [TIME] test::test_second('A'-'y')
            PASS [TIME] test::test_first('B'-'y')
            PASS [TIME] test::test_second('B'-'y')
            PASS [TIME] test::test_first('B'-'x')
            PASS [TIME] test::test_second('B'-'x')
            PASS [TIME] test::test_sequence
    ────────────
         Summary [TIME] 9 tests run: 9 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn scoped_parameters_wrap_local_batches_and_honor_indirect_scope() {
    let context = TestContext::with_file(
        "test.py",
        indoc! {r#"
            import pytest

            setups = []

            @pytest.fixture(scope="module", params=["A", "B"])
            def left(request):
                setups.append(request.param)
                return request.param

            @pytest.mark.parametrize("key", [1, 2])
            def test_a(left, key):
                assert setups.count(left) == 1

            @pytest.mark.parametrize("key", [3, 4, 5])
            def test_b(left, key):
                assert setups.count(left) == 1

            @pytest.fixture
            def indirect(request):
                setups.append(request.param)
                return request.param

            @pytest.mark.parametrize("indirect", ["X", "Y"], indirect=True, scope="module")
            def test_c(indirect):
                assert setups.count(indirect) == 1

            @pytest.mark.parametrize("indirect", ["X", "Y"], indirect=True, scope="module")
            def test_d(indirect):
                assert setups.count(indirect) == 1

            def test_lifetimes():
                assert setups == ["A", "B", "X", "Y"]
        "#},
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 5 tests across 1 worker
            PASS [TIME] test::test_a(1-'A')
            PASS [TIME] test::test_a(2-'A')
            PASS [TIME] test::test_b(3-'A')
            PASS [TIME] test::test_b(4-'A')
            PASS [TIME] test::test_b(5-'A')
            PASS [TIME] test::test_a(1-'B')
            PASS [TIME] test::test_a(2-'B')
            PASS [TIME] test::test_b(3-'B')
            PASS [TIME] test::test_b(4-'B')
            PASS [TIME] test::test_b(5-'B')
            PASS [TIME] test::test_c('X')
            PASS [TIME] test::test_d('X')
            PASS [TIME] test::test_c('Y')
            PASS [TIME] test::test_d('Y')
            PASS [TIME] test::test_lifetimes
    ────────────
         Summary [TIME] 15 tests run: 15 passed, 0 skipped

    ----- stderr -----
    ");
}
