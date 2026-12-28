use indoc::indoc;
use insta::allow_duplicates;
use insta_cmd::assert_cmd_snapshot;
use rstest::rstest;

use crate::common::TestContext;

#[rstest]
fn fixture_params_expand_cases(#[values("karva", "pytest")] framework: &str) {
    let source = format!(
        r#"
            import {framework}

            @{framework}.fixture(params=["utf8", "ascii"], ids=["utf8", "ascii"])
            def encoding(request):
                return request.param

            def test_encoding(encoding):
                assert "hello".encode(encoding) == b"hello"
        "#
    );
    let context = TestContext::with_file("test.py", source);
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_encoding(utf8)
            PASS [TIME] test::test_encoding(ascii)
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}

#[rstest]
fn request_node_exposes_identity_and_closest_marker(#[values("karva", "pytest")] framework: &str) {
    let marker = if framework == "pytest" {
        "pytest.mark.case(\"method\", level=2)"
    } else {
        "karva.tags.case(\"method\", level=2)"
    };
    let source = format!(
        r#"
            import {framework}

            @{framework}.fixture
            def inspect_node(request):
                assert request.node.name == "test_node"
                assert request.node.nodeid.endswith("::test_node")
                marker = request.node.get_closest_marker("case")
                assert request.cls is None
                assert [m.name for m in request.node.iter_markers()] == ["case"]
                assert list(request.node.iter_markers("missing")) == []
                assert marker.name == "case"
                assert marker.args == ("method",)
                assert marker.kwargs == {{"level": 2}}
                assert request.node.get_closest_marker("missing") is None
                return True

            @{marker}
            def test_node(inspect_node):
                assert inspect_node
        "#
    );
    let context = TestContext::with_file("test_node.py", source);
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_node::test_node(inspect_node=True)
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn request_node_uses_parameter_identity_and_case_marker() {
    let context = TestContext::with_file(
        "test_node.py",
        indoc! {r#"
            import pytest

            @pytest.fixture
            def inspect_node(request):
                assert request.node.name == "test_node[one]"
                marker = request.node.get_closest_marker("case")
                assert marker.args == ("case",)
                assert [m.args for m in request.node.iter_markers("case")] == [
                    ("case",), ("function",)
                ]
                return True

            @pytest.mark.parametrize(
                "value",
                [pytest.param(1, id="one", marks=pytest.mark.case("case"))],
            )
            @pytest.mark.case("function")
            def test_node(value, inspect_node):
                assert value == 1
                assert inspect_node
        "#},
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_node::test_node(one)
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn request_node_uses_implicit_parameter_identity() {
    let context = TestContext::with_file(
        "test_node.py",
        indoc! {r#"
            import pytest

            @pytest.fixture
            def inspect_node(request):
                assert request.node.name == "test_node[1]"
                assert request.node.nodeid == "test_node.py::test_node[1]"
                return True

            @pytest.mark.parametrize("value", [1])
            def test_node(value, inspect_node):
                assert value == 1
                assert inspect_node
        "#},
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_node::test_node(value=1, inspect_node=True)
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn request_node_uses_root_relative_nodeid() {
    let context = TestContext::with_file(
        "nested/test_node.py",
        indoc! {r#"
            import pytest

            @pytest.fixture
            def inspect_node(request):
                assert request.node.name == "test_node"
                assert request.node.nodeid == "nested/test_node.py::test_node"
                return True

            def test_node(inspect_node):
                assert inspect_node
        "#},
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] nested.test_node::test_node(inspect_node=True)
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[rstest]
fn request_node_uses_scope_node_for_module_fixtures(#[values("karva", "pytest")] framework: &str) {
    let source = format!(
        r#"
            import {framework}

            @{framework}.fixture(scope="module")
            def inspect_node(request):
                assert not hasattr(request, "cls")
                assert request.node.name == "test_node.py"
                assert request.node.nodeid == "test_node.py"
                return True

            def test_node(inspect_node):
                assert inspect_node
        "#,
    );
    let context = TestContext::with_file("test_node.py", source);
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_node::test_node(inspect_node=True)
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[rstest]
fn request_node_uses_class_node_for_class_fixtures(#[values("karva", "pytest")] framework: &str) {
    let source = format!(
        r#"
            import {framework}
            import pytest

            pytestmark = pytest.mark.modulemark

            @{framework}.fixture(scope="class")
            def inspect_node(request):
                if request.node.name == "TestThing":
                    assert request.cls is TestThing
                    request.cls.ready = True
                    assert request.node.nodeid == "test_node.py::TestThing"
                    assert request.node.get_closest_marker("classmark").name == "classmark"
                    assert request.node.get_closest_marker("modulemark").name == "modulemark"
                else:
                    assert request.cls is None
                    assert request.node.name == "test_module"
                    assert request.node.nodeid == "test_node.py::test_module"
                    assert request.node.get_closest_marker("classmark") is None
                    assert request.node.get_closest_marker("modulemark").name == "modulemark"
                assert request.node.get_closest_marker("methodmark") is None
                return True

            @pytest.mark.classmark
            class TestThing:
                @pytest.mark.methodmark
                def test_class(self, inspect_node):
                    assert self.ready
                    assert inspect_node

            def test_module(inspect_node):
                assert inspect_node
        "#,
    );
    let context = TestContext::with_file("test_node.py", source);
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test_node::TestThing::test_class(inspect_node=True)
            PASS [TIME] test_node::test_module(inspect_node=True)
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn request_node_uses_root_relative_nodeid_for_package_fixture() {
    let context = TestContext::with_files([
        ("nested/__init__.py", ""),
        (
            "nested/test_node.py",
            indoc! {r#"
                import pytest

                @pytest.fixture(scope="package")
                def inspect_node(request):
                    assert request.node.name == "nested"
                    assert request.node.nodeid == "nested"
                    return True

                def test_node(inspect_node):
                    assert inspect_node
            "#},
        ),
    ]);
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] nested.test_node::test_node(inspect_node=True)
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[rstest]
fn fixture_params_reach_dependent_fixtures(#[values("karva", "pytest")] framework: &str) {
    let source = format!(
        r"
            import {framework}

            @{framework}.fixture(params=[1, 2])
            def number(request):
                return request.param

            @{framework}.fixture
            def doubled(number):
                return number * 2

            def test_doubled(number, doubled):
                assert doubled == number * 2
        "
    );
    let context = TestContext::with_file("test.py", source);
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_doubled(1)
            PASS [TIME] test::test_doubled(2)
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn indirect_boolean_and_named_parameters_reach_fixtures() {
    let context = TestContext::with_file(
        "test.py",
        indoc! {r#"
            import pytest

            @pytest.fixture
            def backend(request):
                return request.param.upper()

            @pytest.mark.parametrize(
                "backend, expected",
                [("sqlite", "SQLITE"), ("postgres", "POSTGRES")],
                indirect=["backend"],
            )
            def test_backend(backend, expected):
                assert backend == expected

            @pytest.fixture
            def direct(request):
                return request.param

            @pytest.mark.parametrize("direct", [3, 4], indirect=True)
            def test_boolean_indirect(direct):
                assert direct in (3, 4)
        "#},
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test::test_backend('sqlite'-'SQLITE')
            PASS [TIME] test::test_backend('postgres'-'POSTGRES')
            PASS [TIME] test::test_boolean_indirect(3)
            PASS [TIME] test::test_boolean_indirect(4)
    ────────────
         Summary [TIME] 4 tests run: 4 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn indirect_parameter_scope_is_checked_before_fixture_setup() {
    let context = TestContext::with_file(
        "test.py",
        indoc! {r#"
            import pytest

            @pytest.fixture(scope="module")
            def resource(request):
                return request.param

            @pytest.mark.parametrize("resource", [1], indirect=True, scope="function")
            def test_resource(resource):
                assert resource == 1
        "#},
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_resource(1)
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn equal_fixture_parameter_values_remain_separate_cases() {
    let context = TestContext::with_file(
        "test.py",
        indoc! {r#"
            import karva

            @karva.fixture(params=[{"value": 1}, {"value": 1}])
            def payload(request):
                return request.param

            def test_payload(payload):
                assert payload == {"value": 1}
        "#},
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_payload({'value': 1}0)
            PASS [TIME] test::test_payload({'value': 1}1)
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn empty_fixture_parameters_skip_without_calling_fixture() {
    let context = TestContext::with_file(
        "test.py",
        indoc! {r#"
            import karva

            @karva.fixture(params=[])
            def empty():
                raise AssertionError("the fixture must not run")

            def test_empty(empty):
                raise AssertionError("the test must not run")
        "#},
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 skipped

    ----- stderr -----
    ");
}

#[test]
fn missing_indirect_fixture_is_a_collection_error() {
    let context = TestContext::with_file(
        "test.py",
        indoc! {r#"
            import pytest

            @pytest.mark.parametrize("missing", [1], indirect=True)
            def test_missing(missing):
                pass
        "#},
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test::test_missing(1)

    failures:

    test::test_missing(1):

    error[missing-fixtures]: Test `test_missing` has missing fixtures
     --> test.py:4:5
      |
    4 | def test_missing(missing):
      |     ^^^^^^^^^^^^
    info: Missing fixtures: `missing`

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn invalid_indirect_value_is_rejected() {
    let context = TestContext::with_file(
        "test.py",
        indoc! {r#"
            import pytest

            @pytest.fixture
            def value(request):
                return request.param

            @pytest.mark.parametrize("value", [1], indirect=["other"])
            def test_value(value):
                pass
        "#},
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
    diagnostics:

    error[failed-to-import-module]: Failed to import python module `test`: indirect fixture 'other' is not a parametrized argument

    ────────────
         Summary [TIME] 0 tests run: 0 passed, 0 skipped

    ----- stderr -----
    ");
}

#[rstest]
fn imported_fixture_parameters_keep_aliases_and_ids(#[values("karva", "pytest")] framework: &str) {
    let fixtures = format!(
        r#"
            import {framework}

            @{framework}.fixture(params=[10, 20], ids=["ten", "twenty"])
            def original(request):
                assert request.fixturename == "renamed"
                return request.param
        "#
    );
    let context = TestContext::with_files([
        ("helpers.py", fixtures.as_str()),
        (
            "test_import.py",
            r"
                from helpers import original as renamed

                def test_imported(renamed):
                    assert renamed in (10, 20)
            ",
        ),
    ]);
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_import::test_imported(ten)
            PASS [TIME] test_import::test_imported(twenty)
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn request_metadata_identifies_fixture_and_active_names() {
    let context = TestContext::with_file(
        "test.py",
        indoc! {r#"
            import karva

            @karva.fixture(params=[3])
            def resource(request):
                assert request.scope == "function"
                assert request.fixturename == "resource"
                assert "resource" in request.fixturenames
                return request.param

            def test_metadata(resource, request):
                assert request.fixturename is None
                assert "resource" in request.fixturenames
                assert resource == 3
        "#},
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_metadata(3)
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn module_dependent_fixture_rejects_function_scoped_indirect_parameter() {
    let context = TestContext::with_file(
        "test.py",
        indoc! {r#"
            import pytest

            @pytest.fixture
            def resource(request):
                return request.param

            @pytest.fixture(scope="module")
            def dependent(resource):
                return resource

            @pytest.mark.parametrize("resource", [1], indirect=True, scope="module")
            def test_resource(dependent):
                assert dependent == 1
        "#},
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test::test_resource(1)

    failures:

    test::test_resource(1):

    error[fixture-scope-mismatch]: Fixture `dependent` with `module` scope cannot depend on fixture `resource` with `function` scope
     --> test.py:8:5
      |
    8 | def dependent(resource):
      |     ^^^^^^^^^
    info: Fixture `resource` has `function` scope
     --> test.py:4:5
      |
    4 | def resource(request):
      |     ^^^^^^^^

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn async_parameterized_fixture_uses_request_param() {
    let context = TestContext::with_file(
        "test.py",
        indoc! {r#"
            import asyncio
            import karva

            @karva.fixture(params=["a", "b"], ids=["alpha", "beta"])
            async def value(request):
                await asyncio.sleep(0)
                return request.param

            async def test_value(value):
                await asyncio.sleep(0)
                assert value in ("a", "b")
        "#},
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_value(alpha)
            PASS [TIME] test::test_value(beta)
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn autouse_parameterized_fixture_is_cached_for_derived_fixtures() {
    let context = TestContext::with_file(
        "test.py",
        indoc! {r#"
            import karva

            calls = []

            @karva.fixture(scope="module", auto_use=True, params=[2, 4], ids=["two", "four"])
            def shared(request):
                calls.append(request.param)
                return request.param

            @karva.fixture
            def doubled(shared):
                return shared * 2

            def test_one(doubled):
                assert doubled in (4, 8)

            def test_two(shared):
                assert calls == ([2] if shared == 2 else [2, 4])
        "#},
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test::test_one(two)
            PASS [TIME] test::test_two(two)
            PASS [TIME] test::test_one(four)
            PASS [TIME] test::test_two(four)
    ────────────
         Summary [TIME] 4 tests run: 4 passed, 0 skipped

    ----- stderr -----
    ");
}

#[rstest]
fn request_addfinalizer_runs_callbacks_in_reverse_order(
    #[values("karva", "pytest")] framework: &str,
) {
    let source = format!(
        r#"
            import {framework}

            events = []

            @{framework}.fixture
            def resource(request):
                request.addfinalizer(lambda: events.append("first"))
                request.addfinalizer(lambda: events.append("second"))
                return "resource"

            def test_resource(resource):
                assert events == []

            def test_after(resource):
                assert events == ["second", "first"]
        "#
    );
    let context = TestContext::with_file("test.py", source);
    allow_duplicates! {
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test::test_resource(resource='resource')
            PASS [TIME] test::test_after(resource='resource')
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
    }
}

#[test]
fn request_addfinalizer_on_test_request_runs_after_test() {
    let context = TestContext::with_file(
        "test.py",
        indoc! {r#"
            import karva

            events = []

            def test_register(request):
                request.addfinalizer(lambda: events.append("cleaned"))
                assert events == []

            def test_observe():
                assert events == ["cleaned"]
        "#},
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test::test_register
            PASS [TIME] test::test_observe
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn request_addfinalizer_runs_callbacks_registered_after_yield() {
    let context = TestContext::with_file(
        "test.py",
        indoc! {r#"
            import karva

            events = []

            @karva.fixture
            def resource(request):
                request.addfinalizer(lambda: events.append("setup"))
                yield "resource"
                request.addfinalizer(lambda: events.append("after-yield"))

            def test_resource(resource):
                assert events == []

            def test_observe(resource):
                assert events == ["after-yield", "setup"]
        "#},
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test::test_resource(resource='resource')
            PASS [TIME] test::test_observe(resource='resource')
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn request_addfinalizer_allows_callbacks_to_register_more_cleanup() {
    let context = TestContext::with_file(
        "test.py",
        indoc! {r#"
            import karva

            events = []

            @karva.fixture
            def resource(request):
                def first():
                    events.append("first")
                    request.addfinalizer(lambda: events.append("nested"))
                request.addfinalizer(first)
                return "resource"

            def test_resource(resource):
                assert events == []

            def test_observe(resource):
                assert events == ["first", "nested"]
        "#},
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test::test_resource(resource='resource')
            PASS [TIME] test::test_observe(resource='resource')
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn request_addfinalizer_runs_when_fixture_setup_fails() {
    let context = TestContext::with_file(
        "test.py",
        indoc! {r#"
            import karva

            events = []

            @karva.fixture
            def broken(request):
                request.addfinalizer(lambda: events.append("cleaned"))
                raise RuntimeError("setup failed")

            def test_broken(broken):
                assert False

            def test_observe():
                assert events == ["cleaned"]
        "#},
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @r#"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 2 tests across 1 worker
           ERROR [TIME] test::test_broken
            PASS [TIME] test::test_observe

    failures:

    test::test_broken (requires fixture `broken`):

    error[fixture-failure]: Fixture `broken` failed
     --> test.py:6:5
      |
    6 | def broken(request):
      |     ^^^^^^
    info: Fixture ran with arguments:
    info:   `request`: `<FixtureRequest 'broken'>`
    info: Fixture failed here
     --> test.py:8:5
      |
    8 |     raise RuntimeError("setup failed")
      |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: setup failed

    ────────────
         Summary [TIME] 2 tests run: 1 passed, 1 error, 0 skipped

    ----- stderr -----
    "#);
}

#[test]
fn request_addfinalizer_preserves_body_failure_and_fixture_cleanup() {
    let context = TestContext::with_file(
        "test.py",
        indoc! {r#"
            import karva

            events = []

            @karva.fixture
            def resource(request):
                request.addfinalizer(lambda: events.append("cleaned"))
                return "resource"

            def test_failure(resource):
                assert False, "body failed"

            def test_observe():
                assert events == ["cleaned"]
        "#},
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @r#"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 2 tests across 1 worker
            FAIL [TIME] test::test_failure(resource='resource')
            PASS [TIME] test::test_observe

    failures:

    test::test_failure(resource='resource'):

    error[test-failure]: Test `test_failure` failed
      --> test.py:10:5
       |
    10 | def test_failure(resource):
       |     ^^^^^^^^^^^^
    info: Test ran with arguments:
    info:   `resource`: `resource`
    info: Test failed here
      --> test.py:11:5
       |
    11 |     assert False, "body failed"
       |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: body failed

    ────────────
         Summary [TIME] 2 tests run: 1 passed, 1 failed, 0 skipped

    ----- stderr -----
    "#);
}

#[test]
fn request_addfinalizer_handles_shared_scope_and_retries() {
    let context = TestContext::with_file(
        "test.py",
        indoc! {r#"
            import os
            import karva

            events = []

            @karva.fixture(scope="module")
            def shared(request):
                request.addfinalizer(lambda: events.append("shared"))
                return "resource"

            def test_retry(shared, request):
                request.addfinalizer(lambda: events.append(os.environ["KARVA_ATTEMPT"]))
                if os.environ["KARVA_ATTEMPT"] == "1":
                    assert False, "retry"
                assert events == ["1"]

            def test_after(shared):
                assert events == ["1", "2"]
        "#},
    );
    assert_cmd_snapshot!(context.command_no_parallel().arg("--retry=1"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
      TRY 1 FAIL [TIME] test::test_retry(shared='resource', request)
      TRY 2 PASS [TIME] test::test_retry(shared='resource', request)
            PASS [TIME] test::test_after(shared='resource')
    ────────────
         Summary [TIME] 2 tests run: 2 passed (1 flaky), 0 skipped
       FLAKY 2/2 [TIME] test::test_retry(shared='resource', request)

    ----- stderr -----
    ");
}

#[test]
fn request_addfinalizer_preserves_multiple_cleanup_failures() {
    let context = TestContext::with_file(
        "test.py",
        indoc! {r#"
            import karva

            @karva.fixture
            def broken(request):
                def first():
                    raise ValueError("first callback")
                def second():
                    raise TypeError("second callback")
                request.addfinalizer(first)
                request.addfinalizer(second)
                yield "resource"
                raise RuntimeError("generator teardown")

            def test_broken(broken):
                assert broken == "resource"
        "#},
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test::test_broken(broken='resource')

    failures:

    test::test_broken(broken='resource'):

    error[invalid-fixture-finalizer]: Discovered an invalid fixture finalizer `broken`
     --> test.py:4:5
      |
    4 | def broken(request):
      |     ^^^^^^
    info: Failed to reset fixture: generator teardown

    error[invalid-fixture-finalizer]: Discovered an invalid fixture finalizer `broken`
     --> test.py:4:5
      |
    4 | def broken(request):
      |     ^^^^^^
    info: Fixture finalizer callback failed: second callback

    error[invalid-fixture-finalizer]: Discovered an invalid fixture finalizer `broken`
     --> test.py:4:5
      |
    4 | def broken(request):
      |     ^^^^^^
    info: Fixture finalizer callback failed: first callback

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn request_node_iterates_matching_markers_for_fixture_skips() {
    let context = TestContext::with_file(
        "test_support.py",
        indoc! {r#"
            import pytest

            @pytest.fixture(autouse=True)
            def check_support(request):
                for mark in request.node.iter_markers(name="supported"):
                    if not mark.kwargs["enabled"]:
                        pytest.skip("unsupported backend")

            def test_unmarked():
                pass

            @pytest.mark.supported(enabled=False)
            class TestBackend:
                @pytest.mark.supported(enabled=True)
                @pytest.mark.other
                def test_disabled(self):
                    raise AssertionError("should be skipped")
        "#},
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test_support::test_unmarked
    ────────────
         Summary [TIME] 2 tests run: 1 passed, 1 skipped

    ----- stderr -----
    ");
}
