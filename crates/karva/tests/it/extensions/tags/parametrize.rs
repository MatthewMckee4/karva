use insta::allow_duplicates;
use insta_cmd::assert_cmd_snapshot;
use rstest::rstest;

use crate::common::TestContext;
use crate::extensions::{get_auto_use_kw, get_parametrize_function};

#[rstest]
#[case("karva", "SHARED", true)]
#[case("karva", "shared()", false)]
#[case("karva", "holder.tag", true)]
#[case("karva", "parametrize('ignored', [None])", false)]
#[case("pytest", "SHARED", false)]
#[case("pytest", "shared()", true)]
#[case("pytest", "holder.tag", false)]
#[case("pytest", "parametrize('ignored', [None])", true)]
fn runtime_parametrize_combines_with_literal_decorators(
    #[case] framework: &str,
    #[case] runtime_tag: &str,
    #[case] runtime_above: bool,
) {
    let parametrize = get_parametrize_function(framework);
    let literal = format!("{parametrize}(\"y\", [1, 2, 3])");
    let (above, below) = if runtime_above {
        (runtime_tag, literal.as_str())
    } else {
        (literal.as_str(), runtime_tag)
    };
    let context = TestContext::with_file(
        "test.py",
        format!(
            r#"
import {framework}
from types import SimpleNamespace

SHARED = {parametrize}("mode", ["a", "b"])
holder = SimpleNamespace(tag=SHARED)

def shared():
    return SHARED

def parametrize(*args):
    return SHARED

@{above}
@{below}
def test_combined(mode, y):
    assert mode in ["a", "b"]
    assert y in [1, 2, 3]
"#
        ),
    );
    allow_duplicates! {
        assert_cmd_snapshot!(context.command_no_parallel().arg("--status-level=none"), @"
        success: true
        exit_code: 0
        ----- stdout -----
        ────────────
             Summary [TIME] 6 tests run: 6 passed, 0 skipped

        ----- stderr -----
        ");
    }
}

#[rstest]
fn runtime_decorator_can_come_from_a_pytest_mark(
    #[values("pytest.mark.custom(add_cases)", "pytest.mark.custom")] decorator: &str,
) {
    let replacement = if decorator == "pytest.mark.custom" {
        "pytest.mark.custom = add_cases"
    } else {
        ""
    };
    let context = TestContext::with_file(
        "test.py",
        format!(
            r#"
import pytest

def add_cases(function):
    return pytest.mark.parametrize("mode", ["a", "b"])(function)

{replacement}

@{decorator}
@pytest.mark.parametrize("y", [1, 2, 3])
def test_combined(mode, y):
    assert mode in ["a", "b"]
    assert y in [1, 2, 3]
"#
        ),
    );
    allow_duplicates! {
        assert_cmd_snapshot!(context.command_no_parallel().arg("--status-level=none"), @"
        success: true
        exit_code: 0
        ----- stdout -----
        ────────────
             Summary [TIME] 6 tests run: 6 passed, 0 skipped

        ----- stderr -----
        ");
    }
}

#[test]
fn reassigned_parametrize_attribute_does_not_limit_runtime_cases() {
    let context = TestContext::with_file(
        "test.py",
        r#"
from karva import tags as kt
import pytest

shared = kt.parametrize("mode", ["a", "b"])

def replacement(*args):
    return shared

kt.parametrize = replacement

@kt.parametrize("ignored", [None])
@pytest.mark.parametrize("y", [1, 2, 3])
def test_combined(mode, y):
    assert mode in ["a", "b"]
    assert y in [1, 2, 3]
"#,
    );
    assert_cmd_snapshot!(context.command_no_parallel().arg("--status-level=none"), @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 6 tests run: 6 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn runtime_parametrize_reports_failure_in_previously_dropped_case() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import karva

SHARED = karva.tags.parametrize("mode", ["a", "b"])

@karva.tags.parametrize("y", [1, 2, 3])
@SHARED
def test_combined(mode, y):
    assert (mode, y) != ("b", 3)
"#,
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @r#"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_combined(mode='a', y=1)
            PASS [TIME] test::test_combined(mode='a', y=2)
            PASS [TIME] test::test_combined(mode='a', y=3)
            PASS [TIME] test::test_combined(mode='b', y=1)
            PASS [TIME] test::test_combined(mode='b', y=2)
            FAIL [TIME] test::test_combined(mode='b', y=3)

    failures:

    test::test_combined(mode='b', y=3):

    error[test-failure]: Test `test_combined` failed
     --> test.py:8:5
      |
    8 | def test_combined(mode, y):
      |     ^^^^^^^^^^^^^
    info: Test ran with arguments:
    info:   `mode`: `b`
    info:   `y`: `3`
    info: Test failed here
     --> test.py:9:5
      |
    9 |     assert (mode, y) != ("b", 3)
      |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: Evaluated values:
      (mode, y) = ('b', 3)

    ────────────
         Summary [TIME] 6 tests run: 5 passed, 1 failed, 0 skipped

    ----- stderr -----
    "#);
}

#[rstest]
fn test_parametrize_rejects_too_few_values_before_execution(
    #[values("pytest", "karva")] framework: &str,
) {
    let parametrize = get_parametrize_function(framework);
    let context = TestContext::with_file(
        "test.py",
        format!(
            r#"
from pathlib import Path
import {framework}
parametrize = {parametrize}

@parametrize("left,right", [(1, 2), (3,)])
def test_invalid(left, right):
    Path("test-ran").touch()

def test_valid():
    Path("test-ran").touch()
"#
        ),
    );
    allow_duplicates! {
        assert_cmd_snapshot!(context.command_no_parallel(), @r#"
        success: false
        exit_code: 1
        ----- stdout -----
            Starting 2 tests across 1 worker
               ERROR [TIME] test::test_invalid

        failures:

        test::test_invalid:

        error[invalid-parametrize]: Expected 2 values for `left,right`, but case 2 contains 1 value
         --> test.py:6:37
          |
        6 | @parametrize("left,right", [(1, 2), (3,)])
          |              ------------           ^^^^ contains 1 value
          |              |
          |              expects 2 values

        ────────────
             Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

        ----- stderr -----
        "#);
    }
    assert!(!context.root().join("test-ran").exists());
}

#[rstest]
fn test_parametrize_rejects_too_many_values_before_execution(
    #[values("pytest", "karva")] framework: &str,
) {
    let parametrize = get_parametrize_function(framework);
    let context = TestContext::with_file(
        "test.py",
        format!(
            r#"
from pathlib import Path
import {framework}
parametrize = {parametrize}

@parametrize("left,right", [(1, 2), (3, 4, 5)])
def test_invalid(left, right):
    Path("test-ran").touch()

def test_valid():
    Path("test-ran").touch()
"#
        ),
    );
    allow_duplicates! {
        assert_cmd_snapshot!(context.command_no_parallel(), @r#"
        success: false
        exit_code: 1
        ----- stdout -----
            Starting 2 tests across 1 worker
               ERROR [TIME] test::test_invalid

        failures:

        test::test_invalid:

        error[invalid-parametrize]: Expected 2 values for `left,right`, but case 2 contains 3 values
         --> test.py:6:37
          |
        6 | @parametrize("left,right", [(1, 2), (3, 4, 5)])
          |              ------------           ^^^^^^^^^ contains 3 values
          |              |
          |              expects 2 values

        ────────────
             Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

        ----- stderr -----
        "#);
    }
    assert!(!context.root().join("test-ran").exists());
}

#[test]
fn test_parametrize_rejects_wrong_arity_with_karva_keyword_arguments() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import karva

@karva.tags.parametrize(
    arg_values=[(1, 2), (3,)],
    arg_names=("left", "right"),
)
def test_value(left, right):
    pass
"#,
    );

    assert_cmd_snapshot!(context.command(), @r#"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test::test_value

    failures:

    test::test_value:

    error[invalid-parametrize]: Expected 2 values for `left,right`, but case 2 contains 1 value
     --> test.py:5:25
      |
    5 |     arg_values=[(1, 2), (3,)],
      |                         ^^^^ contains 1 value
     ::: test.py:6:15
      |
    6 |     arg_names=("left", "right"),
      |               ----------------- expects 2 values

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    "#);
}

#[test]
fn test_parametrize_rejects_wrong_arity_with_pytest_keyword_arguments() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import pytest

@pytest.mark.parametrize(
    argvalues=[(1, 2), (3,)],
    argnames=("left," "right"),
)
def test_value(left, right):
    pass
"#,
    );

    assert_cmd_snapshot!(context.command(), @r#"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test::test_value

    failures:

    test::test_value:

    error[invalid-parametrize]: Expected 2 values for `left,right`, but case 2 contains 1 value
     --> test.py:5:24
      |
    5 |     argvalues=[(1, 2), (3,)],
      |                        ^^^^ contains 1 value
     ::: test.py:6:15
      |
    6 |     argnames=("left," "right"),
      |               --------------- expects 2 values

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    "#);
}

#[test]
fn test_parametrize_rejects_wrong_arity_with_aliased_decorator_and_named_values() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import karva

CASES = [(1, 2), (3,)]
cases = karva.tags.parametrize

@cases(("left", "right"), CASES)
def test_value(left, right):
    pass
"#,
    );

    assert_cmd_snapshot!(context.command(), @r#"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test::test_value

    failures:

    test::test_value:

    error[invalid-parametrize]: Expected 2 values for `left,right`, but case 2 contains 1 value
     --> test.py:7:27
      |
    7 | @cases(("left", "right"), CASES)
      |        -----------------  ^^^^^ case 2 contains 1 value
      |        |
      |        expects 2 values

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    "#);
}

#[test]
fn test_parametrize_rejects_wrong_arity_with_unpacked_positional_arguments() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import karva

ARGS = ("left,right", [(1,)])

@karva.tags.parametrize(*ARGS)
def test_value(left, right):
    pass
"#,
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test::test_value

    failures:

    test::test_value:

    error[invalid-parametrize]: Expected 2 values for `left,right`, but case 1 contains 1 value
     --> test.py:7:5
      |
    7 | def test_value(left, right):
      |     ^^^^^^^^^^

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_parametrize_rejects_wrong_arity_with_unpacked_keyword_arguments() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import karva

KWARGS = {"arg_names": "left,right", "arg_values": [(1,)]}

@karva.tags.parametrize(**KWARGS)
def test_value(left, right):
    pass
"#,
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test::test_value

    failures:

    test::test_value:

    error[invalid-parametrize]: Expected 2 values for `left,right`, but case 1 contains 1 value
     --> test.py:7:5
      |
    7 | def test_value(left, right):
      |     ^^^^^^^^^^

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_parametrize_rejects_wrong_arity_with_multiline_list_names() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import karva

cases = karva.tags.parametrize

@cases(
    [
        "left",
        "right",
    ],
    [
        (1, 2),
        (3,),
    ],
)
def test_value(left, right):
    pass
"#,
    );

    assert_cmd_snapshot!(context.command(), @r#"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test::test_value

    failures:

    test::test_value:

    error[invalid-parametrize]: Expected 2 values for `left,right`, but case 2 contains 1 value
      --> test.py:13:9
       |
    13 |           (3,),
       |           ^^^^ contains 1 value
      ::: test.py:7:5
       |
     7 | /     [
     8 | |         "left",
     9 | |         "right",
    10 | |     ],
       | |_____- expects 2 values

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    "#);
}

#[test]
fn test_parametrize_rejects_wrong_arity_on_matching_stacked_decorator() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import karva

@karva.tags.parametrize("left,right", [(1, 2)])
@karva.tags.parametrize("left,right", [(3,)])
def test_value(left, right):
    pass
"#,
    );

    assert_cmd_snapshot!(context.command(), @r#"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test::test_value

    failures:

    test::test_value:

    error[invalid-parametrize]: Expected 2 values for `left,right`, but case 1 contains 1 value
     --> test.py:5:40
      |
    5 | @karva.tags.parametrize("left,right", [(3,)])
      |                         ------------   ^^^^ contains 1 value
      |                         |
      |                         expects 2 values

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    "#);
}

#[test]
fn test_parametrize_rejects_wrong_arity_for_one_name() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import karva

@karva.tags.parametrize("value", [karva.param(1, 2)])
def test_value(value):
    pass
"#,
    );

    assert_cmd_snapshot!(context.command(), @r#"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test::test_value

    failures:

    test::test_value:

    error[invalid-parametrize]: Expected 1 value for `value`, but case 1 contains 2 values
     --> test.py:4:35
      |
    4 | @karva.tags.parametrize("value", [karva.param(1, 2)])
      |                         -------   ^^^^^^^^^^^^^^^^^ contains 2 values
      |                         |
      |                         expects 1 value

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    "#);
}

#[test]
fn test_parametrize_rejects_duplicate_name_string() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import karva

@karva.tags.parametrize("value,value", [(1, 2)])
def test_value(value):
    pass
"#,
    );

    allow_duplicates! {
        assert_cmd_snapshot!(context.command(), @r#"
        success: false
        exit_code: 1
        ----- stdout -----
            Starting 1 test across 1 worker
               ERROR [TIME] test::test_value

        failures:

        test::test_value:

        error[invalid-parametrize]: Parameter `value` is parametrized more than once
         --> test.py:4:25
          |
        4 | @karva.tags.parametrize("value,value", [(1, 2)])
          |                         ^^^^^^^^^^^^^ duplicate parameter

        ────────────
             Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

        ----- stderr -----
        "#);
    }
}

#[test]
fn test_parametrize_rejects_duplicate_name_in_multiline_tuple() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import karva

@karva.tags.parametrize(
    (
        "value",
        "value",
    ),
    [(1, 2)],
)
def test_value(value):
    pass
"#,
    );

    assert_cmd_snapshot!(context.command(), @r#"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test::test_value

    failures:

    test::test_value:

    error[invalid-parametrize]: Parameter `value` is parametrized more than once
     --> test.py:7:9
      |
    7 |         "value",
      |         ^^^^^^^ duplicate parameter
     ::: test.py:6:9
      |
    6 |         "value",
      |         ------- first parametrized here

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    "#);
}

#[test]
fn test_parametrize_duplicate_diagnostic_ignores_unrelated_decorator_arguments() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import karva

def metadata(*args):
    def decorate(function):
        return function
    return decorate

@metadata(["value"], [1])
@karva.tags.parametrize(["value", "value"], [(1, 2)])
def test_value(value):
    pass
"#,
    );

    assert_cmd_snapshot!(context.command(), @r#"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test::test_value

    failures:

    test::test_value:

    error[invalid-parametrize]: Parameter `value` is parametrized more than once
      --> test.py:10:35
       |
    10 | @karva.tags.parametrize(["value", "value"], [(1, 2)])
       |                          -------  ^^^^^^^ duplicate parameter
       |                          |
       |                          first parametrized here

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    "#);
}

#[rstest]
fn test_parametrize_rejects_duplicate_name_list(#[values("pytest", "karva")] framework: &str) {
    let parametrize = get_parametrize_function(framework);
    let context = TestContext::with_file(
        "test.py",
        format!(
            r#"
import {framework}
parametrize = {parametrize}

@parametrize(["value", "value"], [(1, 2)])
def test_value(value):
    pass
"#
        ),
    );

    allow_duplicates! {
        assert_cmd_snapshot!(context.command(), @r#"
        success: false
        exit_code: 1
        ----- stdout -----
            Starting 1 test across 1 worker
               ERROR [TIME] test::test_value

        failures:

        test::test_value:

        error[invalid-parametrize]: Parameter `value` is parametrized more than once
         --> test.py:5:24
          |
        5 | @parametrize(["value", "value"], [(1, 2)])
          |               -------  ^^^^^^^ duplicate parameter
          |               |
          |               first parametrized here

        ────────────
             Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

        ----- stderr -----
        "#);
    }
}

#[rstest]
fn test_parametrize_rejects_duplicate_name_across_decorators(
    #[values("pytest", "karva")] framework: &str,
) {
    let parametrize = get_parametrize_function(framework);
    let context = TestContext::with_file(
        "test.py",
        format!(
            r#"
import {framework}
parametrize = {parametrize}

@parametrize("value", [1])
@parametrize("value", [2])
def test_value(value):
    pass
"#
        ),
    );

    allow_duplicates! {
        assert_cmd_snapshot!(context.command(), @r#"
        success: false
        exit_code: 1
        ----- stdout -----
            Starting 1 test across 1 worker
               ERROR [TIME] test::test_value

        failures:

        test::test_value:

        error[invalid-parametrize]: Parameter `value` is parametrized more than once
         --> test.py:6:14
          |
        6 | @parametrize("value", [2])
          |              ^^^^^^^ duplicate parameter
         ::: test.py:5:14
          |
        5 | @parametrize("value", [1])
          |              ------- first parametrized here

        ────────────
             Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

        ----- stderr -----
        "#);
    }
}

#[rstest]
fn test_parametrize_rejects_unknown_name(#[values("pytest", "karva")] framework: &str) {
    let parametrize = get_parametrize_function(framework);
    let context = TestContext::with_file(
        "test.py",
        format!(
            r#"
import {framework}
parametrize = {parametrize}

@parametrize("missing", [1])
def test_value(value):
    pass
"#
        ),
    );

    allow_duplicates! {
        assert_cmd_snapshot!(context.command(), @r#"
        success: false
        exit_code: 1
        ----- stdout -----
            Starting 1 test across 1 worker
               ERROR [TIME] test::test_value

        failures:

        test::test_value:

        error[invalid-parametrize]: Parameter `missing` does not exist in the test function signature
         --> test.py:5:14
          |
        5 | @parametrize("missing", [1])
          |              ^^^^^^^^^ not accepted by test
         ::: test.py:6:15
          |
        6 | def test_value(value):
          |               ------- available parameter

        ────────────
             Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

        ----- stderr -----
        "#);
    }
}

#[test]
fn test_parametrize_rejects_unknown_name_with_aliased_decorator() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import karva

cases = karva.tags.parametrize

@cases(("value", "missing"), [(1, 2)])
def test_value(value):
    pass
"#,
    );

    assert_cmd_snapshot!(context.command(), @r#"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test::test_value

    failures:

    test::test_value:

    error[invalid-parametrize]: Parameter `missing` does not exist in the test function signature
     --> test.py:6:18
      |
    6 | @cases(("value", "missing"), [(1, 2)])
      |                  ^^^^^^^^^ not accepted by test
     ::: test.py:7:15
      |
    7 | def test_value(value):
      |               ------- available parameter

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    "#);
}

#[test]
fn test_pytest_empty_cases_skip_and_continue() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import pytest
def unexpected_id(value):
    raise AssertionError("empty cases have no values to name")


@pytest.fixture
def data(request):
    raise AssertionError("must not set up skipped fixtures")

@pytest.mark.parametrize("data", [], ids=[], indirect=True)
def test_empty(data):
    raise AssertionError

@pytest.mark.parametrize("x", [1, 2])
@pytest.mark.parametrize(("a", "b"), iter(()), ids=unexpected_id)
def test_stacked(a, b, x):
    raise AssertionError

def test_after():
    pass
"#,
    );

    assert_cmd_snapshot!(context.command(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 3 tests across 1 worker
            PASS [TIME] test::test_after
    ────────────
         Summary [TIME] 4 tests run: 1 passed, 3 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_pytest_empty_cases_validate_names() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import pytest

@pytest.mark.parametrize("missing", [])
def test_empty():
    pass
"#,
    );

    assert_cmd_snapshot!(context.command(), @r#"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test::test_empty

    failures:

    test::test_empty:

    error[invalid-parametrize]: Parameter `missing` does not exist in the test function signature
     --> test.py:4:26
      |
    4 | @pytest.mark.parametrize("missing", [])
      |                          ^^^^^^^^^ not accepted by test
     ::: test.py:5:15
      |
    5 | def test_empty():
      |               -- test accepts no parameters

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    "#);
}

#[test]
fn test_parametrize_rejects_empty_cases() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import karva
parametrize = karva.tags.parametrize

@parametrize("value", [])
def test_value(value):
    pass
"#,
    );

    assert_cmd_snapshot!(context.command(), @r#"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test::test_value

    failures:

    test::test_value:

    error[invalid-parametrize]: Parametrization has no cases
     --> test.py:5:23
      |
    5 | @parametrize("value", [])
      |              -------  ^^ no cases provided
      |              |
      |              parameters declared here

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    "#);
}

#[test]
fn test_parametrize_rejects_empty_cases_with_aliased_keyword_arguments() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import karva

cases = karva.tags.parametrize

@cases(arg_values=(), arg_names=("value",))
def test_value(value):
    pass
"#,
    );

    assert_cmd_snapshot!(context.command(), @r#"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test::test_value

    failures:

    test::test_value:

    error[invalid-parametrize]: Parametrization has no cases
     --> test.py:6:19
      |
    6 | @cases(arg_values=(), arg_names=("value",))
      |                   ^^            ---------- parameters declared here
      |                   |
      |                   no cases provided

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    "#);
}

#[rstest]
fn test_parametrize_rejects_empty_name(#[values("pytest", "karva")] framework: &str) {
    let parametrize = get_parametrize_function(framework);
    let context = TestContext::with_file(
        "test.py",
        format!(
            r#"
import {framework}
parametrize = {parametrize}

@parametrize("", [1])
def test_value(value):
    pass
"#
        ),
    );

    allow_duplicates! {
        assert_cmd_snapshot!(context.command(), @r#"
        success: false
        exit_code: 1
        ----- stdout -----
            Starting 1 test across 1 worker
               ERROR [TIME] test::test_value

        failures:

        test::test_value:

        error[invalid-parametrize]: Parameter name cannot be empty
         --> test.py:5:14
          |
        5 | @parametrize("", [1])
          |              ^^ empty parameter name
         ::: test.py:6:15
          |
        6 | def test_value(value):
          |               ------- available parameter

        ────────────
             Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

        ----- stderr -----
        "#);
    }
}

#[rstest]
fn test_parametrize_rejects_invalid_name(#[values("pytest", "karva")] framework: &str) {
    let parametrize = get_parametrize_function(framework);
    let context = TestContext::with_file(
        "test.py",
        format!(
            r#"
import {framework}
parametrize = {parametrize}

@parametrize("not valid", [1])
def test_value(value):
    pass
"#
        ),
    );

    allow_duplicates! {
        assert_cmd_snapshot!(context.command(), @r#"
        success: false
        exit_code: 1
        ----- stdout -----
            Starting 1 test across 1 worker
               ERROR [TIME] test::test_value

        failures:

        test::test_value:

        error[invalid-parametrize]: `not valid` is not a valid Python identifier
         --> test.py:5:14
          |
        5 | @parametrize("not valid", [1])
          |              ^^^^^^^^^^^ invalid parameter name
         ::: test.py:6:15
          |
        6 | def test_value(value):
          |               ------- available parameter

        ────────────
             Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

        ----- stderr -----
        "#);
    }
}

#[test]
fn test_parametrize_unknown_name_diagnostic_with_multiline_signature() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import karva

@karva.tags.parametrize("missing", [1])
def test_value(
    value,
    *,
    other,
):
    pass
"#,
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @r#"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test::test_value

    failures:

    test::test_value:

    error[invalid-parametrize]: Parameter `missing` does not exist in the test function signature
     --> test.py:4:25
      |
    4 |   @karva.tags.parametrize("missing", [1])
      |                           ^^^^^^^^^ not accepted by test
     ::: test.py:5:15
      |
    5 |   def test_value(
      |  _______________-
    6 | |     value,
    7 | |     *,
    8 | |     other,
    9 | | ):
      | |_- available parameters

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    "#);
}

#[test]
fn test_parametrize_empty_name_diagnostic_with_multiline_signature() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import karva

@karva.tags.parametrize("", [1])
def test_value(
    value,
):
    pass
"#,
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @r#"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test::test_value

    failures:

    test::test_value:

    error[invalid-parametrize]: Parameter name cannot be empty
     --> test.py:4:25
      |
    4 |   @karva.tags.parametrize("", [1])
      |                           ^^ empty parameter name
     ::: test.py:5:15
      |
    5 |   def test_value(
      |  _______________-
    6 | |     value,
    7 | | ):
      | |_- available parameter

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    "#);
}

#[test]
fn test_parametrize_invalid_name_diagnostic_with_multiline_signature() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import karva

@karva.tags.parametrize("not valid", [1])
def test_value(
    value: int = 1,
):
    pass
"#,
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @r#"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test::test_value

    failures:

    test::test_value:

    error[invalid-parametrize]: `not valid` is not a valid Python identifier
     --> test.py:4:25
      |
    4 |   @karva.tags.parametrize("not valid", [1])
      |                           ^^^^^^^^^^^ invalid parameter name
     ::: test.py:5:15
      |
    5 |   def test_value(
      |  _______________-
    6 | |     value: int = 1,
    7 | | ):
      | |_- available parameter

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    "#);
}

#[test]
fn test_parametrize_with_fixture() {
    let test_context = TestContext::with_file(
        "test.py",
        r#"
import karva

@karva.fixture
def fixture_value():
    return 42

@karva.tags.parametrize("a", [1, 2, 3])
def test_parametrize_with_fixture(a, fixture_value):
    assert a > 0
    assert fixture_value == 42"#,
    );

    assert_cmd_snapshot!(test_context.command(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_parametrize_with_fixture(a=1, fixture_value=42)
            PASS [TIME] test::test_parametrize_with_fixture(a=2, fixture_value=42)
            PASS [TIME] test::test_parametrize_with_fixture(a=3, fixture_value=42)
    ────────────
         Summary [TIME] 3 tests run: 3 passed, 0 skipped

    ----- stderr -----
    ");
}

#[rstest]
fn test_parametrize_accepts_generator(#[values("pytest", "karva")] framework: &str) {
    let parametrize = get_parametrize_function(framework);
    let context = TestContext::with_file(
        "test.py",
        format!(
            r#"
import {framework}
parametrize = {parametrize}

@parametrize("value", (value for value in [1, 2]))
def test_value(value):
    assert value in [1, 2]
"#
        ),
    );
    allow_duplicates! {
        assert_cmd_snapshot!(context.command_no_parallel(), @"
        success: true
        exit_code: 0
        ----- stdout -----
            Starting 1 test across 1 worker
                PASS [TIME] test::test_value(value=1)
                PASS [TIME] test::test_value(value=2)
        ────────────
             Summary [TIME] 2 tests run: 2 passed, 0 skipped

        ----- stderr -----
        ");
    }
}

#[rstest]
fn test_parametrize_accepts_dict_keys(#[values("pytest", "karva")] framework: &str) {
    let parametrize = get_parametrize_function(framework);
    let context = TestContext::with_file(
        "test.py",
        format!(
            r#"
import {framework}
parametrize = {parametrize}

@parametrize("value", {{1: None, 2: None}}.keys())
def test_value(value):
    assert value in [1, 2]
"#
        ),
    );
    allow_duplicates! {
        assert_cmd_snapshot!(context.command_no_parallel(), @"
        success: true
        exit_code: 0
        ----- stdout -----
            Starting 1 test across 1 worker
                PASS [TIME] test::test_value(value=1)
                PASS [TIME] test::test_value(value=2)
        ────────────
             Summary [TIME] 2 tests run: 2 passed, 0 skipped

        ----- stderr -----
        ");
    }
}

#[test]
fn test_parametrize_with_missing_fixture_reports_each_case() {
    let test_context = TestContext::with_file(
        "test.py",
        r#"
import pytest

@pytest.mark.parametrize("value", [1, 1], ids=["first", "second"])
def test_example(value, plugin_fixture):
    plugin_fixture.check(value)
"#,
    );

    assert_cmd_snapshot!(test_context.command().arg("--result-output=results.json"), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test::test_example(first)
           ERROR [TIME] test::test_example(second)

    failures:

    test::test_example(first):
    test::test_example(second):

    error[missing-fixtures]: Test `test_example` has missing fixtures
     --> test.py:5:5
      |
    5 | def test_example(value, plugin_fixture):
      |     ^^^^^^^^^^^^
    info: Missing fixtures: `plugin_fixture`

    ────────────
         Summary [TIME] 2 tests run: 0 passed, 2 errors, 0 skipped

    ----- stderr -----
    ");
    let report: serde_json::Value =
        serde_json::from_str(&test_context.read_file("results.json")).expect("valid report");
    let tests = report["tests"].as_array().expect("tests");
    assert_eq!(tests.len(), 2);
    let index = |name: &str| {
        let case = tests
            .iter()
            .find(|case| case["full_name"] == name)
            .expect("reported case");
        case["parameter_indices"]["value"].as_u64()
    };
    assert_eq!(index("test::test_example(first)"), Some(0));
    assert_eq!(index("test::test_example(second)"), Some(1));
}

#[test]
fn test_parametrize_with_missing_fixture_does_not_run_auto_use_fixture() {
    let test_context = TestContext::with_file(
        "test.py",
        r#"
import pytest

@pytest.fixture(autouse=True)
def auto_fixture():
    raise AssertionError("auto-use fixture ran")

@pytest.mark.parametrize("value", range(3))
def test_example(value, plugin_fixture):
    plugin_fixture.check(value)
"#,
    );

    assert_cmd_snapshot!(test_context.command(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test::test_example(value=0)
           ERROR [TIME] test::test_example(value=1)
           ERROR [TIME] test::test_example(value=2)

    failures:

    test::test_example(value=0):
    test::test_example(value=1):
    test::test_example(value=2):

    error[missing-fixtures]: Test `test_example` has missing fixtures
     --> test.py:9:5
      |
    9 | def test_example(value, plugin_fixture):
      |     ^^^^^^^^^^^^
    info: Missing fixtures: `plugin_fixture`

    ────────────
         Summary [TIME] 3 tests run: 0 passed, 3 errors, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_parametrized_variants_retry_independently() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import os
import karva

@karva.tags.parametrize("value", [1, 2])
def test_flaky(value):
    assert os.environ["KARVA_ATTEMPT"] == "2"
        "#,
    );

    assert_cmd_snapshot!(context.command_no_parallel().arg("--retry=1"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
      TRY 1 FAIL [TIME] test::test_flaky(value=1)
      TRY 2 PASS [TIME] test::test_flaky(value=1)
      TRY 1 FAIL [TIME] test::test_flaky(value=2)
      TRY 2 PASS [TIME] test::test_flaky(value=2)
    ────────────
         Summary [TIME] 2 tests run: 2 passed (2 flaky), 0 skipped
       FLAKY 2/2 [TIME] test::test_flaky(value=1)
       FLAKY 2/2 [TIME] test::test_flaky(value=2)

    ----- stderr -----
    ");
}

#[test]
fn test_argument_order_matches_function_signature() {
    let test_context = TestContext::with_file(
        "test.py",
        r#"
import os
import karva

@karva.fixture
def first():
    return 1

@karva.fixture
def third():
    return 3

@karva.tags.parametrize("second", [2])
def test_order(third, second, first):
    assert os.environ["KARVA_TEST_NAME"] == "test::test_order(third=3, second=2, first=1)"
    assert False
        "#,
    );

    assert_cmd_snapshot!(test_context.command(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
            FAIL [TIME] test::test_order(third=3, second=2, first=1)

    failures:

    test::test_order(third=3, second=2, first=1):

    error[test-failure]: Test `test_order` failed
      --> test.py:14:5
       |
    14 | def test_order(third, second, first):
       |     ^^^^^^^^^^
    info: Test ran with arguments:
    info:   `third`: `3`
    info:   `second`: `2`
    info:   `first`: `1`
    info: Test failed here
      --> test.py:16:5
       |
    16 |     assert False
       |     ^^^^^^^^^^^^

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 failed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_parametrize_with_fixture_parametrize_priority() {
    let test_context = TestContext::with_file(
        "test.py",
        r#"import karva

@karva.fixture
def a():
    return -1

@karva.tags.parametrize("a", [1, 2, 3])
def test_parametrize_with_fixture(a):
    assert a > 0"#,
    );

    assert_cmd_snapshot!(test_context.command(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_parametrize_with_fixture(a=1)
            PASS [TIME] test::test_parametrize_with_fixture(a=2)
            PASS [TIME] test::test_parametrize_with_fixture(a=3)
    ────────────
         Summary [TIME] 3 tests run: 3 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_module_level_pytest_parametrize() {
    let test_context = TestContext::with_file(
        "test.py",
        r#"import pytest

pytestmark = pytest.mark.parametrize("value", [1, 2])

def test_value(value):
    assert value > 0
"#,
    );

    assert_cmd_snapshot!(test_context.command(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_value(value=1)
            PASS [TIME] test::test_value(value=2)
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_multiple_module_level_pytest_parametrize_marks() {
    let test_context = TestContext::with_file(
        "test.py",
        r#"import pytest

pytestmark = [
    pytest.mark.parametrize("left", [1, 2]),
    pytest.mark.parametrize("right", [3, 4]),
]

def test_values(left, right):
    assert left < right
"#,
    );

    assert_cmd_snapshot!(test_context.command(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_values(left=1, right=3)
            PASS [TIME] test::test_values(left=1, right=4)
            PASS [TIME] test::test_values(left=2, right=3)
            PASS [TIME] test::test_values(left=2, right=4)
    ────────────
         Summary [TIME] 4 tests run: 4 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_parametrize_two_decorators() {
    let test_context = TestContext::with_file(
        "test.py",
        r#"import karva

@karva.tags.parametrize("a", [1, 2])
@karva.tags.parametrize("b", [1, 2])
def test_function(a: int, b: int):
    assert a > 0 and b > 0
"#,
    );

    assert_cmd_snapshot!(test_context.command(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_function(a=1, b=1)
            PASS [TIME] test::test_function(a=2, b=1)
            PASS [TIME] test::test_function(a=1, b=2)
            PASS [TIME] test::test_function(a=2, b=2)
    ────────────
         Summary [TIME] 4 tests run: 4 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_parametrize_three_decorators() {
    let test_context = TestContext::with_file(
        "test.py",
        r#"
import karva

@karva.tags.parametrize("a", [1, 2])
@karva.tags.parametrize("b", [1, 2])
@karva.tags.parametrize("c", [1, 2])
def test_function(a: int, b: int, c: int):
    assert a > 0 and b > 0 and c > 0
"#,
    );

    assert_cmd_snapshot!(test_context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_function(a=1, b=1, c=1)
            PASS [TIME] test::test_function(a=2, b=1, c=1)
            PASS [TIME] test::test_function(a=1, b=2, c=1)
            PASS [TIME] test::test_function(a=2, b=2, c=1)
            PASS [TIME] test::test_function(a=1, b=1, c=2)
            PASS [TIME] test::test_function(a=2, b=1, c=2)
            PASS [TIME] test::test_function(a=1, b=2, c=2)
            PASS [TIME] test::test_function(a=2, b=2, c=2)
    ────────────
         Summary [TIME] 8 tests run: 8 passed, 0 skipped

    ----- stderr -----
    ");
}

#[rstest]
fn test_parametrize_multiple_args_single_string(#[values("pytest", "karva")] framework: &str) {
    let parametrize = get_parametrize_function(framework);
    let test_context = TestContext::with_file(
        "test.py",
        format!(
            r#"
                import {framework}

                @{parametrize}("input,expected", [
                    (2, 4),
                    (3, 9),
                ])
                def test_square(input, expected):
                    assert input ** 2 == expected
                "#
        ),
    );

    allow_duplicates! {
        assert_cmd_snapshot!(test_context.command(), @"
        success: true
        exit_code: 0
        ----- stdout -----
            Starting 1 test across 1 worker
                PASS [TIME] test::test_square(input=2, expected=4)
                PASS [TIME] test::test_square(input=3, expected=9)
        ────────────
             Summary [TIME] 2 tests run: 2 passed, 0 skipped

        ----- stderr -----
        ");
    }
}

#[rstest]
fn parametrize_iterable_ids(#[values("pytest", "karva")] framework: &str) {
    let parametrize = get_parametrize_function(framework);
    let test_context = TestContext::with_file(
        "test.py",
        format!(
            r#"
import {framework}

colors = {{"red": 1, "blue": 2}}

@{parametrize}(["name", "value"], colors.items(), ids=colors.keys())
def test_colors(name, value):
    assert colors[name] == value

@{parametrize}("number", [10, 20], ids=range(2))
def test_numbers(number):
    assert number > 0

def labels():
    yield "first"
    yield None
    raise AssertionError("read past the last case")

@{parametrize}("value", [1, 2], ids=labels())
def test_labels(value):
    assert value > 0
"#
        ),
    );

    allow_duplicates! {
        assert_cmd_snapshot!(test_context.command(), @"
        success: true
        exit_code: 0
        ----- stdout -----
            Starting 3 tests across 1 worker
                PASS [TIME] test::test_colors(red)
                PASS [TIME] test::test_colors(blue)
                PASS [TIME] test::test_numbers(0)
                PASS [TIME] test::test_numbers(1)
                PASS [TIME] test::test_labels(first)
                PASS [TIME] test::test_labels(value=2)
        ────────────
             Summary [TIME] 6 tests run: 6 passed, 0 skipped

        ----- stderr -----
        ");
    }
}

#[test]
fn parametrize_iterable_ids_length_mismatch() {
    let test_context = TestContext::with_file(
        "test.py",
        r#"
import pytest

@pytest.mark.parametrize("value", [1, 2], ids={"one": 1}.keys())
def test_value(value):
    pass
"#,
    );

    assert_cmd_snapshot!(test_context.command(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
    diagnostics:

    error[failed-to-import-module]: Failed to import python module `test`: 2 parameter sets specified, with different number of ids: 1

    ────────────
         Summary [TIME] 0 tests run: 0 passed, 0 skipped

    ----- stderr -----
    ");
}

#[rstest]
fn test_parametrize_with_ids(#[values("pytest", "karva")] framework: &str) {
    let parametrize = get_parametrize_function(framework);
    let test_context = TestContext::with_file(
        "test.py",
        format!(
            r#"
import {framework}

@{parametrize}("value", [1, 2], ids=["one", "two"])
def test_value(value):
    assert value > 0

def parameter_id(value):
    return value.upper() if isinstance(value, str) else None

@{parametrize}("number,label", [(1, "one"), (2, "two")], ids=parameter_id)
def test_pair(number, label):
    assert number == {{"one": 1, "two": 2}}[label]
"#
        ),
    );

    allow_duplicates! {
        assert_cmd_snapshot!(test_context.command(), @"
        success: true
        exit_code: 0
        ----- stdout -----
            Starting 2 tests across 1 worker
                PASS [TIME] test::test_value(one)
                PASS [TIME] test::test_value(two)
                PASS [TIME] test::test_pair(1-ONE)
                PASS [TIME] test::test_pair(2-TWO)
        ────────────
             Summary [TIME] 4 tests run: 4 passed, 0 skipped

        ----- stderr -----
        ");
    }
}

#[rstest]
fn test_parametrize_quotes_default_string_ids(#[values("pytest", "karva")] framework: &str) {
    let parametrize = get_parametrize_function(framework);
    let test_context = TestContext::with_file(
        "test.py",
        format!(
            r#"
import {framework}

@{framework}.fixture
def label():
    return "fixture"

@{parametrize}("value", ["plain", "can't"])
def test_strings(label, value):
    assert label == "fixture"

@{parametrize}("left", ["one"])
@{parametrize}("right", [2], ids=["two"])
def test_stacked(left, right):
    assert left == "one"
    assert right == 2

def no_id(value):
    return None

@{parametrize}("value", ["callable"], ids=no_id)
def test_callable(value):
    assert value == "callable"
"#
        ),
    );

    allow_duplicates! {
        assert_cmd_snapshot!(test_context.command(), @r#"
        success: true
        exit_code: 0
        ----- stdout -----
            Starting 3 tests across 1 worker
                PASS [TIME] test::test_strings(label='fixture', value='plain')
                PASS [TIME] test::test_strings(label='fixture', value="can't")
                PASS [TIME] test::test_stacked(two-'one')
                PASS [TIME] test::test_callable('callable')
        ────────────
             Summary [TIME] 4 tests run: 4 passed, 0 skipped

        ----- stderr -----
        "#);
    }
}

#[test]
fn test_pytest_parametrize_ids_use_pytest_positional_index() {
    let test_context = TestContext::with_file(
        "test.py",
        r#"
import pytest

@pytest.mark.parametrize("value", [1, 2], False, ["one", "two"])
def test_value(value):
    assert value > 0
"#,
    );

    assert_cmd_snapshot!(test_context.command(), @"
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

#[rstest]
fn test_stacked_parametrize_combines_ids(#[values("pytest", "karva")] framework: &str) {
    let parametrize = get_parametrize_function(framework);
    let test_context = TestContext::with_file(
        "test.py",
        format!(
            r#"
import {framework}

@{parametrize}("left", [1, 2], ids=["one", "two"])
@{parametrize}("right", [3, 4], ids=["three", "four"])
def test_values(left, right):
    assert left < right
"#
        ),
    );

    allow_duplicates! {
        assert_cmd_snapshot!(test_context.command(), @"
        success: true
        exit_code: 0
        ----- stdout -----
            Starting 1 test across 1 worker
                PASS [TIME] test::test_values(three-one)
                PASS [TIME] test::test_values(three-two)
                PASS [TIME] test::test_values(four-one)
                PASS [TIME] test::test_values(four-two)
        ────────────
             Summary [TIME] 4 tests run: 4 passed, 0 skipped

        ----- stderr -----
        ");
    }
}

#[rstest]
fn test_parametrize_disambiguates_duplicate_ids(#[values("pytest", "karva")] framework: &str) {
    let parametrize = get_parametrize_function(framework);
    let test_context = TestContext::with_file(
        "test.py",
        format!(
            r#"
import {framework}

@{parametrize}(
    "value",
    [1, 2, 3, 4, 5],
    ids=["same", "same", "same0", "ending1", "ending1"],
)
def test_value(value):
    pass
"#
        ),
    );

    allow_duplicates! {
        assert_cmd_snapshot!(test_context.command(), @"
        success: true
        exit_code: 0
        ----- stdout -----
            Starting 1 test across 1 worker
                PASS [TIME] test::test_value(same1)
                PASS [TIME] test::test_value(same2)
                PASS [TIME] test::test_value(same0)
                PASS [TIME] test::test_value(ending1_0)
                PASS [TIME] test::test_value(ending1_1)
        ────────────
             Summary [TIME] 5 tests run: 5 passed, 0 skipped

        ----- stderr -----
        ");
    }
}

#[test]
fn test_parametrize_with_pytest_param_single_arg() {
    let test_context = TestContext::with_file(
        "test.py",
        r#"
import pytest

@pytest.mark.parametrize("a", [
    pytest.param(1),
    pytest.param(2, id="two"),
    pytest.param(3),
])
def test_single_arg(a):
    assert a > 0
"#,
    );

    assert_cmd_snapshot!(test_context.command(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_single_arg(a=1)
            PASS [TIME] test::test_single_arg(two)
            PASS [TIME] test::test_single_arg(a=3)
    ────────────
         Summary [TIME] 3 tests run: 3 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_parametrize_with_pytest_param_multiple_args() {
    let test_context = TestContext::with_file(
        "test.py",
        r#"
import pytest

@pytest.mark.parametrize("input,expected", [
    pytest.param(2, 4),
    pytest.param(3, 9),
    pytest.param(4, 16),
])
def test_square(input, expected):
    assert input ** 2 == expected
"#,
    );

    assert_cmd_snapshot!(test_context.command(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_square(input=2, expected=4)
            PASS [TIME] test::test_square(input=3, expected=9)
            PASS [TIME] test::test_square(input=4, expected=16)
    ────────────
         Summary [TIME] 3 tests run: 3 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_parametrize_with_pytest_param_list_args() {
    let test_context = TestContext::with_file(
        "test.py",
        r#"
import pytest

@pytest.mark.parametrize(["input", "expected"], [
    pytest.param(2, 4),
    pytest.param(3, 9),
    pytest.param(4, 16),
])
def test_square(input, expected):
    assert input ** 2 == expected
"#,
    );

    assert_cmd_snapshot!(test_context.command(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_square(input=2, expected=4)
            PASS [TIME] test::test_square(input=3, expected=9)
            PASS [TIME] test::test_square(input=4, expected=16)
    ────────────
         Summary [TIME] 3 tests run: 3 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_parametrize_with_mixed_pytest_param_and_tuples() {
    let test_context = TestContext::with_file(
        "test.py",
        r#"
import pytest

@pytest.mark.parametrize("input,expected", [
    pytest.param(2, 4),
    (3, 9),
    pytest.param(4, 16),
])
def test_square(input, expected):
    assert input ** 2 == expected
"#,
    );

    assert_cmd_snapshot!(test_context.command(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_square(input=2, expected=4)
            PASS [TIME] test::test_square(input=3, expected=9)
            PASS [TIME] test::test_square(input=4, expected=16)
    ────────────
         Summary [TIME] 3 tests run: 3 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_parametrize_with_list_inside_param() {
    let test_context = TestContext::with_file(
        "test.py",
        r#"
import pytest

@pytest.mark.parametrize(
    "length,nums",
    [
        pytest.param(1, [1]),
        pytest.param(2, [1, 2]),
        pytest.param(0, []),
    ],
)
def test_list_value(length, nums):
    assert len(nums) == length
"#,
    );

    assert_cmd_snapshot!(test_context.command(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_list_value(length=1, nums=[1])
            PASS [TIME] test::test_list_value(length=2, nums=[1, 2])
            PASS [TIME] test::test_list_value(length=0, nums=[])
    ────────────
         Summary [TIME] 3 tests run: 3 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_pytest_param_skip_does_not_execute_case() {
    let context = TestContext::with_file(
        "test.py",
        r#"
from pathlib import Path
import pytest

@pytest.mark.parametrize("value", [pytest.param(1, marks=pytest.mark.skip)])
def test_value(value):
    Path("test-ran").touch()
"#,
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
    assert!(!context.root().join("test-ran").exists());
}

#[rstest]
fn test_parametrize_with_pytest_param_false_keyword_condition(
    #[values("skipif", "xfail")] mark: &str,
    #[values("condition=False", "True, condition=False", "condition='False'")] condition: &str,
) {
    let test_context = TestContext::with_file(
        "test.py",
        format!(
            r#"
import pytest

@pytest.mark.parametrize("value", [
    pytest.param(1, marks=pytest.mark.{mark}({condition}, reason="not broken")),
])
def test_value(value):
    assert value == 1
"#
        ),
    );

    allow_duplicates! {
    assert_cmd_snapshot!(test_context.command(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_value(value=1)
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
    }
}

#[test]
fn test_parametrize_with_karva_param_single_arg() {
    let test_context = TestContext::with_file(
        "test.py",
        r#"
import karva

@karva.tags.parametrize("a", [
    karva.param(1),
    karva.param(2, id="two"),
    karva.param(3),
], ids=["one", "ignored", "three"])
def test_single_arg(a):
    if a == 2:
        import os
        assert os.environ["KARVA_TEST_NAME"] == "test::test_single_arg(two)"
    assert a > 0
"#,
    );

    assert_cmd_snapshot!(test_context.command(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_single_arg(one)
            PASS [TIME] test::test_single_arg(two)
            PASS [TIME] test::test_single_arg(three)
    ────────────
         Summary [TIME] 3 tests run: 3 passed, 0 skipped

    ----- stderr -----
    ");

    assert_cmd_snapshot!(
        test_context
            .command_no_parallel()
            .args(["-E", "test(=\"test::test_single_arg(two)\")"]),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_single_arg(two)
    ────────────
         Summary [TIME] 3 tests run: 1 passed, 2 skipped

    ----- stderr -----
    "
    );
}

#[test]
fn test_karva_param_rejects_empty_id() {
    let test_context = TestContext::with_file(
        "test.py",
        r#"
import karva

@karva.tags.parametrize("value", [karva.param(1, id="")])
def test_value(value):
    pass
"#,
    );

    assert_cmd_snapshot!(test_context.command(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test::test_value

    failures:

    test::test_value:

    error[invalid-parametrize]: Parameter ID cannot be empty
     --> test.py:5:5
      |
    5 | def test_value(value):
      |     ^^^^^^^^^^

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_parametrize_with_karva_param_multiple_args() {
    let test_context = TestContext::with_file(
        "test.py",
        r#"
import karva

@karva.tags.parametrize("input,expected", [
    karva.param(2, 4),
    karva.param(3, 9),
    karva.param(4, 16),
])
def test_square(input, expected):
    assert input ** 2 == expected
"#,
    );

    assert_cmd_snapshot!(test_context.command(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_square(input=2, expected=4)
            PASS [TIME] test::test_square(input=3, expected=9)
            PASS [TIME] test::test_square(input=4, expected=16)
    ────────────
         Summary [TIME] 3 tests run: 3 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_parametrize_with_karva_param_list_args() {
    let test_context = TestContext::with_file(
        "test.py",
        r#"
import karva

@karva.tags.parametrize(["input", "expected"], [
    karva.param(2, 4),
    karva.param(3, 9),
    karva.param(4, 16),
])
def test_square(input, expected):
    assert input ** 2 == expected
"#,
    );

    assert_cmd_snapshot!(test_context.command(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_square(input=2, expected=4)
            PASS [TIME] test::test_square(input=3, expected=9)
            PASS [TIME] test::test_square(input=4, expected=16)
    ────────────
         Summary [TIME] 3 tests run: 3 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_parametrize_with_mixed_karva_param_and_tuples() {
    let test_context = TestContext::with_file(
        "test.py",
        r#"
import karva

@karva.tags.parametrize("input,expected", [
    karva.param(2, 4),
    (3, 9),
    karva.param(4, 16),
])
def test_square(input, expected):
    assert input ** 2 == expected
"#,
    );

    assert_cmd_snapshot!(test_context.command(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_square(input=2, expected=4)
            PASS [TIME] test::test_square(input=3, expected=9)
            PASS [TIME] test::test_square(input=4, expected=16)
    ────────────
         Summary [TIME] 3 tests run: 3 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_parametrize_with_karva_list_inside_param() {
    let test_context = TestContext::with_file(
        "test.py",
        r#"
import karva

@karva.tags.parametrize(
    "length,nums",
    [
        karva.param(1, [1]),
        karva.param(2, [1, 2]),
        karva.param(0, []),
    ],
)
def test_list_value(length, nums):
    assert len(nums) == length
"#,
    );

    assert_cmd_snapshot!(test_context.command(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_list_value(length=1, nums=[1])
            PASS [TIME] test::test_list_value(length=2, nums=[1, 2])
            PASS [TIME] test::test_list_value(length=0, nums=[])
    ────────────
         Summary [TIME] 3 tests run: 3 passed, 0 skipped

    ----- stderr -----
    ");
}

#[rstest]
fn test_karva_param_skip(#[values("karva.tags.skip", "karva.tags.skip(True)")] tag: &str) {
    let context = TestContext::with_file(
        "test.py",
        format!(
            r#"
from pathlib import Path
import karva

@karva.tags.parametrize("value", [karva.param(1, tags=({tag},))])
def test_value(value):
    Path("test-ran").touch()
"#
        ),
    );
    allow_duplicates! {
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
    assert!(!context.root().join("test-ran").exists());
}

#[rstest]
fn test_karva_param_expected_failure(
    #[values("karva.tags.expect_fail", "karva.tags.expect_fail(True)")] tag: &str,
) {
    let context = TestContext::with_file(
        "test.py",
        format!(
            r#"
from pathlib import Path
import karva

@karva.tags.parametrize("value", [karva.param(1, tags=({tag},))])
def test_value(value):
    Path("test-ran").touch()
    assert False, "expected failure"
"#
        ),
    );
    allow_duplicates! {
        assert_cmd_snapshot!(context.command_no_parallel(), @"
        success: true
        exit_code: 0
        ----- stdout -----
            Starting 1 test across 1 worker
                PASS [TIME] test::test_value(value=1)
        ────────────
             Summary [TIME] 1 test run: 1 passed, 0 skipped

        ----- stderr -----
        ");
    }
    assert!(context.root().join("test-ran").exists());
}

#[test]
fn test_parametrize_with_karva_param_invalid_tag_reports_value() {
    let test_context = TestContext::with_file(
        "test.py",
        r#"
import karva

@karva.tags.parametrize("value", [
    karva.param(1, tags=[123]),
])
def test_value(value):
    assert value == 1
"#,
    );

    assert_cmd_snapshot!(test_context.command(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
    diagnostics:

    error[failed-to-import-module]: Failed to import python module `test`: Invalid tag `123` of type `int`; expected a karva tag or callable returning one

    ────────────
         Summary [TIME] 0 tests run: 0 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_pytest_param_accepts_mark_list() {
    let context = TestContext::with_file(
        "test.py",
        r#"
from pathlib import Path
import pytest

@pytest.mark.parametrize("value", [pytest.param(1, marks=[pytest.mark.skip])])
def test_value(value):
    Path("test-ran").touch()
"#,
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
    assert!(!context.root().join("test-ran").exists());
}

#[test]
fn test_parametrize_with_pytest_param_marks_skip_reason() {
    let test_context = TestContext::with_file(
        "test.py",
        r#"
import pytest

@pytest.mark.parametrize("x", [
    pytest.param(1),
    pytest.param(2, marks=pytest.mark.skip(reason="not ready")),
])
def test_with_skip_reason(x):
    assert x > 0
"#,
    );

    assert_cmd_snapshot!(test_context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_with_skip_reason(x=1)
    ────────────
         Summary [TIME] 2 tests run: 1 passed, 1 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_parametrize_with_pytest_param_skipif_string_condition_uses_module_globals() {
    let test_context = TestContext::with_file(
        "test.py",
        r#"
import pytest

SHOULD_SKIP = False

@pytest.mark.parametrize("x", [
    pytest.param(1),
    pytest.param(2, marks=pytest.mark.skipif("SHOULD_SKIP", reason="module global")),
])
def test_with_skipif(x):
    assert x > 0
"#,
    );

    assert_cmd_snapshot!(test_context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_with_skipif(x=1)
            PASS [TIME] test::test_with_skipif(x=2)
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_pytest_parametrize_mixed_arguments() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import pytest

@pytest.mark.parametrize(["value"], argvalues=[1, 2])
def test_value(value):
    assert value in [1, 2]
"#,
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_value(value=1)
            PASS [TIME] test::test_value(value=2)
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_pytest_parametrize_keyword_arguments() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import pytest

@pytest.mark.parametrize(argnames=["value"], argvalues=[1, 2])
def test_value(value):
    assert value in [1, 2]
"#,
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_value(value=1)
            PASS [TIME] test::test_value(value=2)
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_parametrize_invalid_arg_names() {
    let context = TestContext::with_file(
        "test.py",
        r"
import karva

@karva.tags.parametrize(123, [1, 2])
def test_invalid(x):
    assert True
",
    );

    assert_cmd_snapshot!(context.command(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
    diagnostics:

    error[failed-to-import-module]: Failed to import python module `test`: Expected a string or a list of strings for the arg_names, and a list of lists of objects for the arg_values

    ────────────
         Summary [TIME] 0 tests run: 0 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_pytest_parametrize_invalid_arg_names() {
    let context = TestContext::with_file(
        "test.py",
        r"
import pytest

@pytest.mark.parametrize(123, [1, 2])
def test_invalid(x):
    assert True
",
    );

    assert_cmd_snapshot!(context.command(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
    diagnostics:

    error[failed-to-import-module]: Failed to import python module `test`: pytest parametrize mark argnames must be a string or list of strings

    ────────────
         Summary [TIME] 0 tests run: 0 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_pytest_parametrize_missing_argvalues() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import pytest

@pytest.mark.parametrize("x")
def test_invalid(x):
    assert True
"#,
    );

    assert_cmd_snapshot!(context.command(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
    diagnostics:

    error[failed-to-import-module]: Failed to import python module `test`: pytest parametrize mark requires argvalues

    ────────────
         Summary [TIME] 0 tests run: 0 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_pytest_param_invalid_mark_is_rejected() {
    let context = TestContext::with_file(
        "test.py",
        r"
import pytest

@pytest.mark.parametrize('x', [
    pytest.param(1, marks=pytest.mark.timeout(0)),
])
def test_invalid(x):
    assert True
",
    );

    assert_cmd_snapshot!(context.command(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
    diagnostics:

    error[failed-to-import-module]: Failed to import python module `test`: pytest timeout mark seconds must be a finite, positive number

    ────────────
         Summary [TIME] 0 tests run: 0 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_pytest_param_expected_failure_executes_case() {
    let context = TestContext::with_file(
        "test.py",
        r#"
from pathlib import Path
import pytest

@pytest.mark.parametrize("value", [pytest.param(1, marks=pytest.mark.xfail)])
def test_value(value):
    Path("test-ran").touch()
    assert False, "expected failure"
"#,
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_value(value=1)
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
    assert!(context.root().join("test-ran").exists());
}

#[test]
fn test_pytest_param_accepts_expected_failure_mark_list() {
    let context = TestContext::with_file(
        "test.py",
        r#"
from pathlib import Path
import pytest

@pytest.mark.parametrize("value", [pytest.param(1, marks=[pytest.mark.xfail])])
def test_value(value):
    Path("test-ran").touch()
    assert False, "expected failure"
"#,
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_value(value=1)
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
    assert!(context.root().join("test-ran").exists());
}

#[rstest]
fn test_parametrize_overrides_fixture_dependencies(#[values("pytest", "karva")] framework: &str) {
    let parametrize = get_parametrize_function(framework);
    let auto_use_kw = get_auto_use_kw(framework);
    let context = TestContext::with_file(
        "test.py",
        format!(
            r#"
import {framework}

backend_setups = []

@{framework}.fixture({auto_use_kw}=True)
def backend():
    backend_setups.append("postgresql")
    return "postgresql"

@{framework}.fixture
def engine(backend):
    return f"engine:{{backend}}"

@{framework}.fixture
def client(engine):
    return f"client({{engine}})"

def test_default_engine(engine):
    assert engine == "engine:postgresql"

@{parametrize}("backend", ["sqlite", "postgresql"])
def test_override(backend, engine, client):
    assert engine == f"engine:{{backend}}"
    assert client == f"client(engine:{{backend}})"
    assert backend_setups == ["postgresql"]

def test_default_client(client):
    assert client == "client(engine:postgresql)"
    assert backend_setups == ["postgresql", "postgresql"]
"#
        ),
    );

    allow_duplicates! {
        assert_cmd_snapshot!(context.command_no_parallel(), @"
        success: true
        exit_code: 0
        ----- stdout -----
            Starting 3 tests across 1 worker
                PASS [TIME] test::test_default_engine(engine='engine:postgresql')
                PASS [TIME] test::test_override(backend='sqlite', engine='engine:sqlite', client='client(engine:sqlite)')
                PASS [TIME] test::test_override(backend='postgresql', engine='engine:postgresql', client='client(engine:postgresql)')
                PASS [TIME] test::test_default_client(client='client(engine:postgresql)')
        ────────────
             Summary [TIME] 4 tests run: 4 passed, 0 skipped

        ----- stderr -----
        ");
    }
}

#[test]
fn test_parametrize_rejects_broad_fixture_dependency() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import pytest

@pytest.fixture(scope="module")
def backend():
    return "postgresql"

@pytest.fixture(scope="module")
def engine(backend):
    return f"engine:{backend}"

@pytest.mark.parametrize("backend", ["sqlite"])
def test_override(backend, engine):
    assert engine == f"engine:{backend}"

def test_default(engine):
    assert engine == "engine:postgresql"
"#,
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 2 tests across 1 worker
           ERROR [TIME] test::test_override(backend='sqlite')
            PASS [TIME] test::test_default(engine='engine:postgresql')

    failures:

    test::test_override(backend='sqlite'):

    error[fixture-scope-mismatch]: Fixture `engine` with `module` scope cannot depend on parametrized argument `backend` with `function` scope
     --> test.py:9:5
      |
    9 | def engine(backend):
      |     ^^^^^^

    ────────────
         Summary [TIME] 2 tests run: 1 passed, 1 error, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_parametrize_supplies_fixture_only_arguments() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import pytest

engines = []
themes = []

@pytest.fixture
def backend():
    return "postgresql"

@pytest.fixture
def engine(backend):
    assert len(themes) > len(engines)
    engines.append(backend)
    return backend

@pytest.fixture
def scheme():
    return "light"

@pytest.fixture(autouse=True)
def apply_theme(scheme):
    themes.append(scheme)

@pytest.mark.parametrize("backend", ["sqlite", "postgresql"])
def test_dependency(engine):
    assert engine == engines[-1]

@pytest.mark.usefixtures("engine")
@pytest.mark.parametrize("backend", ["sqlite"])
def test_usefixtures():
    assert engines == ["sqlite", "postgresql", "sqlite"]

@pytest.mark.parametrize("scheme", ["dark"])
def test_autouse():
    assert themes == ["light", "light", "light", "dark"]
"#,
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 3 tests across 1 worker
            PASS [TIME] test::test_dependency(engine='sqlite', backend='sqlite')
            PASS [TIME] test::test_dependency(engine='postgresql', backend='postgresql')
            PASS [TIME] test::test_usefixtures(backend='sqlite')
            PASS [TIME] test::test_autouse(scheme='dark')
    ────────────
         Summary [TIME] 4 tests run: 4 passed, 0 skipped

    ----- stderr -----
    ");
}

#[rstest]
fn resolves_indirect_pytest_parameters(
    #[values("True", "indirect=True", "indirect=['client']")] option: &str,
) {
    let context = TestContext::with_file(
        "test.py",
        format!(
            r#"
import pytest

@pytest.fixture
def client(request):
    return "built-" + request.param

@pytest.mark.parametrize("client", ["raw"], {option})
def test_client(client):
    assert client == "built-raw"
"#
        ),
    );
    assert_cmd_snapshot!(context.command(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_client('raw')
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn accepts_direct_pytest_parameters() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import pytest

@pytest.mark.parametrize("x", [1], indirect=False)
@pytest.mark.parametrize("y", [2], indirect=[])
def test_direct(x, y):
    assert x + y == 3
"#,
    );
    assert_cmd_snapshot!(context.command(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_direct(x=1, y=2)
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn accepts_parameters_from_a_decorator_wrapper_signature() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import pytest

def json_test():
    def decorator(function):
        @pytest.mark.parametrize(("css", "expected"), [("a", "a")])
        def test(css, expected, *, tmp_path, optional=None):
            assert tmp_path.is_dir() and optional is None
            assert function(css) == expected
        return test
    return decorator

@json_test()
def test_one(input):
    return input
"#,
    );

    assert_cmd_snapshot!(context.command(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_one(css='a', expected='a', tmp_path)
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn rejects_parameters_removed_by_a_decorator_wrapper() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import pytest

def json_test():
    def decorator(function):
        @pytest.mark.parametrize("input", ["a"])
        def test(css, expected):
            return function(css)
        return test
    return decorator

@json_test()
def test_one(input):
    return input
"#,
    );

    assert_cmd_snapshot!(context.command(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test::test_one

    failures:

    test::test_one:

    error[invalid-parametrize]: Parameter `input` does not exist in the test function signature
      --> test.py:13:5
       |
    13 | def test_one(input):
       |     ^^^^^^^^

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn pytest_generate_tests_local_dimensions() {
    let context = TestContext::with_files([
        (
            "conftest.py",
            r#"
def pytest_generate_tests(metafunc):
    if "backend" in metafunc.fixturenames:
        metafunc.parametrize("backend", ["a", "b"], indirect=True)
"#,
        ),
        (
            "nested/conftest.py",
            r#"
def pytest_generate_tests(metafunc):
    assert metafunc.function.__name__ == "test_matrix"
    metafunc.parametrize("offset", [3], ids=["nested"])
"#,
        ),
        (
            "nested/test_matrix.py",
            r#"
import pytest

@pytest.fixture
def backend(request):
    return request.param.upper()

def pytest_generate_tests(metafunc):
    assert metafunc.module.TestMatrix is metafunc.cls
    assert metafunc.definition.get_closest_marker("parametrize").args[0] == "z"
    assert list(metafunc.definition.iter_markers("missing")) == []
    assert "self" not in metafunc.fixturenames
    metafunc.parametrize(("x", "y"), [
        pytest.param(1, 2, id="pair"),
        pytest.param(0, 0, marks=pytest.mark.skip(reason="unused"), id="skip"),
    ])

class TestMatrix:
    @pytest.mark.parametrize("z", [4, 5])
    def test_matrix(self, x, y, offset, backend, z):
        assert x + y == offset
        assert backend in ("A", "B")
        assert z in (4, 5)
"#,
        ),
        ("test_sibling.py", "def test_sibling(): pass"),
    ]);
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test_sibling::test_sibling
            PASS [TIME] nested.test_matrix::TestMatrix::test_matrix(pair-nested-'a'-4)
            PASS [TIME] nested.test_matrix::TestMatrix::test_matrix(pair-nested-'a'-5)
            PASS [TIME] nested.test_matrix::TestMatrix::test_matrix(pair-nested-'b'-4)
            PASS [TIME] nested.test_matrix::TestMatrix::test_matrix(pair-nested-'b'-5)
    ────────────
         Summary [TIME] 9 tests run: 5 passed, 4 skipped

    ----- stderr -----
    ");
    assert_cmd_snapshot!(context.command().args(["--num-workers=2", "--status-level=none"]), @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 9 tests run: 5 passed, 4 skipped

    ----- stderr -----
    ");
    assert_cmd_snapshot!(context.command().arg("nested/test_matrix.py::TestMatrix::test_matrix[2]"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] nested.test_matrix::TestMatrix::test_matrix(pair-nested-'b'-4)
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn pytest_generate_tests_invalid() {
    let context = TestContext::with_file(
        "test_generate.py",
        r#"
def pytest_generate_tests(metafunc):
    metafunc.parametrize("x", metafunc.config.getoption("values"))

def test_example(x): pass
"#,
    );
    assert_cmd_snapshot!(context.command(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
    diagnostics:

    error[invalid-parametrize]: pytest_generate_tests failed: AttributeError: 'Metafunc' object has no attribute 'config'
     --> test_generate.py:5:5
      |
    5 | def test_example(x): pass
      |     ^^^^^^^^^^^^

    ────────────
         Summary [TIME] 0 tests run: 0 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn pytest_generate_tests_duplicate() {
    let context = TestContext::with_file(
        "test_generate.py",
        r#"
import pytest

def pytest_generate_tests(metafunc):
    metafunc.parametrize("x", [1, 2])

@pytest.mark.parametrize("x", [3, 4])
def test_example(x): pass
"#,
    );
    assert_cmd_snapshot!(context.command(), @r#"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test_generate::test_example

    failures:

    test_generate::test_example:

    error[invalid-parametrize]: Parameter `x` is parametrized more than once
     --> test_generate.py:7:26
      |
    7 | @pytest.mark.parametrize("x", [3, 4])
      |                          ^^^ duplicate parameter

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    "#);
}

#[test]
fn pytest_generate_tests_conftest_selection() {
    let context = TestContext::with_files([
        (
            "conftest.py",
            r#"
def pytest_generate_tests(metafunc):
    if "value" in metafunc.fixturenames:
        metafunc.parametrize("value", (v for v in [1, 2]), ids=lambda v: f"v{v}")
"#,
        ),
        (
            "test_generated.py",
            r#"
import pytest

@pytest.mark.parametrize("factor", [3, 4])
def test_product(value, factor, request):
    assert request.node.nodeid == f"test_generated.py::test_product[v{value}-{factor}]"
    assert value * factor != 8
"#,
        ),
    ]);
    assert_cmd_snapshot!(context.command().arg("test_generated.py"), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_generated::test_product(v1-3)
            PASS [TIME] test_generated::test_product(v1-4)
            PASS [TIME] test_generated::test_product(v2-3)
            FAIL [TIME] test_generated::test_product(v2-4)

    failures:

    test_generated::test_product(v2-4):

    error[test-failure]: Test `test_product` failed
     --> test_generated.py:5:5
      |
    5 | def test_product(value, factor, request):
      |     ^^^^^^^^^^^^
    info: Test ran with arguments:
    info:   `value`: `2`
    info:   `factor`: `4`
    info:   `request`: `<FixtureRequest None>`
    info: Test failed here
     --> test_generated.py:7:5
      |
    7 |     assert value * factor != 8
      |     ^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: Evaluated values:
      value * factor = 8

    ────────────
         Summary [TIME] 4 tests run: 3 passed, 1 failed, 0 skipped

    ----- stderr -----
    ");
    assert_cmd_snapshot!(context.command().arg("test_generated.py::test_product[3]"), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
            FAIL [TIME] test_generated::test_product(v2-4)

    failures:

    test_generated::test_product(v2-4):

    error[test-failure]: Test `test_product` failed
     --> test_generated.py:5:5
      |
    5 | def test_product(value, factor, request):
      |     ^^^^^^^^^^^^
    info: Test ran with arguments:
    info:   `value`: `2`
    info:   `factor`: `4`
    info:   `request`: `<FixtureRequest None>`
    info: Test failed here
     --> test_generated.py:7:5
      |
    7 |     assert value * factor != 8
      |     ^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: Evaluated values:
      value * factor = 8

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 failed, 0 skipped

    ----- stderr -----
    ");
}
