use insta::assert_snapshot;
use insta_cmd::assert_cmd_snapshot;
use rstest::rstest;

use crate::common::TestContext;

const TWO_TESTS: &str = r"
def test_alpha():
    assert True

def test_beta():
    assert True
";

const NO_TESTS: &str = r"
def helper():
    pass
";

#[test]
fn filterset_test_substring() {
    let context = TestContext::with_file("test.py", TWO_TESTS);
    assert_cmd_snapshot!(context.command_no_parallel().arg("-E").arg("test(~alpha)"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test::test_alpha
    ────────────
         Summary [TIME] 2 tests run: 1 passed, 1 skipped

    ----- stderr -----
    ");
}

#[test]
fn filterset_test_multiple_flags_or_semantics() {
    let context = TestContext::with_file("test.py", TWO_TESTS);
    assert_cmd_snapshot!(
        context
            .command_no_parallel()
            .arg("-E")
            .arg("test(~alpha)")
            .arg("-E")
            .arg("test(~beta)"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test::test_alpha
            PASS [TIME] test::test_beta
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    "
    );
}

#[test]
fn filterset_test_no_matches() {
    let context = TestContext::with_file("test.py", TWO_TESTS);
    assert_cmd_snapshot!(context.command_no_parallel().arg("-E").arg("test(~nonexistent)"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 0 workers
    ────────────
         Summary [TIME] 2 tests run: 0 passed, 2 skipped

    ----- stderr -----
    ");
}

#[test]
fn no_tests_collected_default_fails() {
    let context = TestContext::with_file("test.py", NO_TESTS);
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
}

#[test]
fn no_tests_collected_auto_with_filter_passes() {
    let context = TestContext::with_file("test.py", NO_TESTS);
    assert_cmd_snapshot!(
        context.command_no_parallel().arg("-E").arg("test(~helper)"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 0 tests run: 0 passed, 0 skipped

    ----- stderr -----
    "
    );
}

#[test]
fn no_tests_collected_pass() {
    let context = TestContext::with_file("test.py", NO_TESTS);
    assert_cmd_snapshot!(
        context.command_no_parallel().arg("--no-tests").arg("pass"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 0 tests run: 0 passed, 0 skipped

    ----- stderr -----
    "
    );
}

#[test]
fn no_tests_collected_warn() {
    let context = TestContext::with_file("test.py", NO_TESTS);
    assert_cmd_snapshot!(
        context.command_no_parallel().arg("--no-tests").arg("warn"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 0 tests run: 0 passed, 0 skipped
    warning: no tests to run

    ----- stderr -----
    "
    );
}

#[test]
fn no_tests_collected_fail_explicit() {
    let context = TestContext::with_file("test.py", NO_TESTS);
    assert_cmd_snapshot!(
        context.command_no_parallel().arg("--no-tests").arg("fail"),
        @"
    success: false
    exit_code: 1
    ----- stdout -----
    ────────────
         Summary [TIME] 0 tests run: 0 passed, 0 skipped
    error: no tests to run
    (hint: use `--no-tests` to customize)

    ----- stderr -----
    "
    );
}

#[test]
fn filterset_test_parametrize() {
    let context = TestContext::with_file(
        "test.py",
        r"
import karva

@karva.tags.parametrize('x', [1, 2, 3])
def test_param(x):
    assert x > 0

def test_other():
    assert True
        ",
    );

    assert_cmd_snapshot!(context.command_no_parallel().arg("-E").arg("test(~test_param)"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test::test_param(x=1)
            PASS [TIME] test::test_param(x=2)
            PASS [TIME] test::test_param(x=3)
    ────────────
         Summary [TIME] 4 tests run: 3 passed, 1 skipped

    ----- stderr -----
    ");
}

#[test]
fn filterset_test_regex_alternation() {
    let context = TestContext::with_file(
        "test.py",
        r"
def test_login():
    assert True

def test_logout():
    assert True

def test_signup():
    assert True
        ",
    );

    assert_cmd_snapshot!(context.command_no_parallel().arg("-E").arg("test(/login|signup/)"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 3 tests across 1 worker
            PASS [TIME] test::test_login
            PASS [TIME] test::test_signup
    ────────────
         Summary [TIME] 3 tests run: 2 passed, 1 skipped

    ----- stderr -----
    ");
}

#[test]
fn filterset_test_regex_qualified_name_prefix() {
    let context = TestContext::with_file(
        "test.py",
        r"
def test_login():
    assert True

def test_logout():
    assert True

def test_signup():
    assert True
        ",
    );

    assert_cmd_snapshot!(context.command_no_parallel().arg("-E").arg("test(/^test::test_log/)"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 3 tests across 1 worker
            PASS [TIME] test::test_login
            PASS [TIME] test::test_logout
    ────────────
         Summary [TIME] 3 tests run: 2 passed, 1 skipped

    ----- stderr -----
    ");
}

#[test]
fn filterset_test_substring_case_sensitive() {
    let context = TestContext::with_file(
        "test.py",
        r"
def test_Alpha():
    assert True

def test_alpha():
    assert True
        ",
    );

    assert_cmd_snapshot!(context.command_no_parallel().arg("-E").arg("test(~Alpha)"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test::test_Alpha
    ────────────
         Summary [TIME] 2 tests run: 1 passed, 1 skipped

    ----- stderr -----
    ");
}

#[test]
fn filterset_test_regex_case_insensitive() {
    let context = TestContext::with_file(
        "test.py",
        r"
def test_Alpha():
    assert True

def test_alpha():
    assert True
        ",
    );

    assert_cmd_snapshot!(context.command_no_parallel().arg("-E").arg("test(/(?i)alpha/)"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test::test_Alpha
            PASS [TIME] test::test_alpha
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn filterset_test_regex_dot_metacharacter() {
    let context = TestContext::with_file(
        "test.py",
        r"
def test_a1():
    assert True

def test_a2():
    assert True

def test_ab():
    assert True
        ",
    );

    assert_cmd_snapshot!(context.command_no_parallel().arg("-E").arg(r"test(/test_a\d/)"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 3 tests across 1 worker
            PASS [TIME] test::test_a1
            PASS [TIME] test::test_a2
    ────────────
         Summary [TIME] 3 tests run: 2 passed, 1 skipped

    ----- stderr -----
    ");
}

#[test]
fn filterset_test_exact_matcher() {
    let context = TestContext::with_file("test.py", TWO_TESTS);
    assert_cmd_snapshot!(
        context.command_no_parallel().arg("-E").arg("test(=test::test_alpha)"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test::test_alpha
    ────────────
         Summary [TIME] 2 tests run: 1 passed, 1 skipped

    ----- stderr -----
    "
    );
}

#[test]
fn filterset_test_glob_matcher() {
    let context = TestContext::with_file(
        "test.py",
        r"
def test_login():
    assert True

def test_logout():
    assert True

def test_signup():
    assert True
        ",
    );
    assert_cmd_snapshot!(
        context.command_no_parallel().arg("-E").arg("test(#*log*)"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 3 tests across 1 worker
            PASS [TIME] test::test_login
            PASS [TIME] test::test_logout
    ────────────
         Summary [TIME] 3 tests run: 2 passed, 1 skipped

    ----- stderr -----
    "
    );
}

#[test]
fn filterset_tag_include() {
    let context = TestContext::with_file(
        "test.py",
        r"
import karva

@karva.tags.slow
def test_slow():
    assert True

def test_fast():
    assert True
        ",
    );

    assert_cmd_snapshot!(context.command_no_parallel().arg("-E").arg("tag(slow)"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test::test_slow
    ────────────
         Summary [TIME] 2 tests run: 1 passed, 1 skipped

    ----- stderr -----
    ");
}

#[test]
fn filterset_tag_exclude() {
    let context = TestContext::with_file(
        "test.py",
        r"
import karva

@karva.tags.slow
def test_slow():
    assert True

def test_fast():
    assert True
        ",
    );

    assert_cmd_snapshot!(context.command_no_parallel().arg("-E").arg("not tag(slow)"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test::test_fast
    ────────────
         Summary [TIME] 2 tests run: 1 passed, 1 skipped

    ----- stderr -----
    ");
}

#[test]
fn filterset_tag_and() {
    let context = TestContext::with_file(
        "test.py",
        r"
import karva

@karva.tags.slow
@karva.tags.integration
def test_slow_integration():
    assert True

@karva.tags.slow
def test_slow_only():
    assert True

@karva.tags.integration
def test_integration_only():
    assert True
        ",
    );

    assert_cmd_snapshot!(
        context.command_no_parallel().arg("-E").arg("tag(slow) & tag(integration)"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 3 tests across 1 worker
            PASS [TIME] test::test_slow_integration
    ────────────
         Summary [TIME] 3 tests run: 1 passed, 2 skipped

    ----- stderr -----
    "
    );
}

#[test]
fn filterset_tag_or() {
    let context = TestContext::with_file(
        "test.py",
        r"
import karva

@karva.tags.slow
def test_slow():
    assert True

@karva.tags.integration
def test_integration():
    assert True

def test_untagged():
    assert True
        ",
    );

    assert_cmd_snapshot!(
        context.command_no_parallel().arg("-E").arg("tag(slow) | tag(integration)"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 3 tests across 1 worker
            PASS [TIME] test::test_slow
            PASS [TIME] test::test_integration
    ────────────
         Summary [TIME] 3 tests run: 2 passed, 1 skipped

    ----- stderr -----
    "
    );
}

#[test]
fn filterset_tag_multiple_flags_or_semantics() {
    let context = TestContext::with_file(
        "test.py",
        r"
import karva

@karva.tags.slow
@karva.tags.integration
def test_both():
    assert True

@karva.tags.slow
def test_slow_only():
    assert True

@karva.tags.integration
def test_integration_only():
    assert True
        ",
    );

    assert_cmd_snapshot!(
        context
            .command_no_parallel()
            .arg("-E")
            .arg("tag(slow)")
            .arg("-E")
            .arg("tag(integration)"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 3 tests across 1 worker
            PASS [TIME] test::test_both
            PASS [TIME] test::test_slow_only
            PASS [TIME] test::test_integration_only
    ────────────
         Summary [TIME] 3 tests run: 3 passed, 0 skipped

    ----- stderr -----
    "
    );
}

#[test]
fn filterset_tag_no_matches() {
    let context = TestContext::with_file(
        "test.py",
        r"
import karva

def test_untagged():
    assert True

@karva.tags.fast
def test_fast():
    assert True
        ",
    );

    assert_cmd_snapshot!(context.command_no_parallel().arg("-E").arg("tag(slow)"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
    ────────────
         Summary [TIME] 2 tests run: 0 passed, 2 skipped

    ----- stderr -----
    ");
}

#[test]
fn filterset_tag_with_parametrize() {
    let context = TestContext::with_file(
        "test.py",
        r"
import karva

@karva.tags.slow
@karva.tags.parametrize('x', [1, 2])
def test_param(x):
    assert x > 0

def test_untagged():
    assert True
        ",
    );

    assert_cmd_snapshot!(context.command_no_parallel().arg("-E").arg("tag(slow)"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test::test_param(x=1)
            PASS [TIME] test::test_param(x=2)
    ────────────
         Summary [TIME] 3 tests run: 2 passed, 1 skipped

    ----- stderr -----
    ");
}

#[test]
fn filterset_tag_and_not_via_minus() {
    let context = TestContext::with_file(
        "test.py",
        r"
import karva

@karva.tags.slow
@karva.tags.flaky
def test_slow_flaky():
    assert True

@karva.tags.slow
def test_slow_stable():
    assert True

def test_untagged():
    assert True
        ",
    );

    assert_cmd_snapshot!(
        context.command_no_parallel().arg("-E").arg("tag(slow) - tag(flaky)"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 3 tests across 1 worker
            PASS [TIME] test::test_slow_stable
    ────────────
         Summary [TIME] 3 tests run: 1 passed, 2 skipped

    ----- stderr -----
    "
    );
}

#[test]
fn filterset_tag_parenthesized_expression() {
    let context = TestContext::with_file(
        "test.py",
        r"
import karva

@karva.tags.slow
@karva.tags.linux
def test_slow_linux():
    assert True

@karva.tags.fast
@karva.tags.linux
def test_fast_linux():
    assert True

@karva.tags.slow
def test_slow_only():
    assert True

@karva.tags.linux
def test_linux_only():
    assert True
        ",
    );

    assert_cmd_snapshot!(
        context.command_no_parallel().arg("-E").arg("(tag(slow) | tag(fast)) & tag(linux)"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 4 tests across 1 worker
            PASS [TIME] test::test_slow_linux
            PASS [TIME] test::test_fast_linux
    ────────────
         Summary [TIME] 4 tests run: 2 passed, 2 skipped

    ----- stderr -----
    "
    );
}

#[test]
fn filterset_tag_pytest_marks() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import pytest

@pytest.mark.slow
def test_slow():
    assert True

@pytest.mark.slow("reason", key="value")
def test_slow_with_args():
    assert True

def test_untagged():
    assert True
        "#,
    );

    assert_cmd_snapshot!(context.command_no_parallel().arg("-E").arg("tag(slow)"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 3 tests across 1 worker
            PASS [TIME] test::test_slow
            PASS [TIME] test::test_slow_with_args
    ────────────
         Summary [TIME] 3 tests run: 2 passed, 1 skipped

    ----- stderr -----
    ");
}

#[test]
fn filterset_tag_with_skip_decorator() {
    let context = TestContext::with_file(
        "test.py",
        r"
import karva

@karva.tags.slow
@karva.tags.skip
def test_slow_skipped():
    assert False

@karva.tags.slow
def test_slow_runs():
    assert True

def test_untagged():
    assert True
        ",
    );

    assert_cmd_snapshot!(context.command_no_parallel().arg("-E").arg("tag(slow)"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 3 tests across 1 worker
            PASS [TIME] test::test_slow_runs
    ────────────
         Summary [TIME] 3 tests run: 1 passed, 2 skipped

    ----- stderr -----
    ");
}

#[test]
fn filterset_tag_pytest_param_marks() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import pytest

@pytest.mark.parametrize("x", [
    pytest.param(1),
    pytest.param(2, marks=pytest.mark.slow),
    pytest.param(3, marks=[pytest.mark.slow, pytest.mark.integration]),
])
def test_with_custom_marks(x):
    assert x > 0
"#,
    );

    assert_cmd_snapshot!(context.command_no_parallel().arg("-E").arg("tag(slow)"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_with_custom_marks(x=2)
            PASS [TIME] test::test_with_custom_marks(x=3)
    ────────────
         Summary [TIME] 3 tests run: 2 passed, 1 skipped

    ----- stderr -----
    ");
}

const MIXED: &str = r"
import karva

@karva.tags.slow
@karva.tags.integration
def test_slow_integration_login():
    assert True

@karva.tags.slow
def test_slow_logout():
    assert True

@karva.tags.integration
def test_integration_signup():
    assert True

def test_plain_login():
    assert True
";

#[test]
fn filterset_test_and_tag_combined() {
    let context = TestContext::with_file(
        "test.py",
        r"
import karva

@karva.tags.slow
def test_slow_alpha():
    assert True

@karva.tags.slow
def test_slow_beta():
    assert True

def test_fast_alpha():
    assert True
        ",
    );

    assert_cmd_snapshot!(
        context.command_no_parallel().arg("-E").arg("tag(slow) & test(~alpha)"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 3 tests across 1 worker
            PASS [TIME] test::test_slow_alpha
    ────────────
         Summary [TIME] 3 tests run: 1 passed, 2 skipped

    ----- stderr -----
    "
    );
}

#[test]
fn filterset_parenthesized_or_with_and() {
    let context = TestContext::with_file("test.py", MIXED);
    assert_cmd_snapshot!(
        context
            .command_no_parallel()
            .arg("-E")
            .arg("(tag(slow) | tag(integration)) & test(~login)"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 4 tests across 1 worker
            PASS [TIME] test::test_slow_integration_login
    ────────────
         Summary [TIME] 4 tests run: 1 passed, 3 skipped

    ----- stderr -----
    "
    );
}

#[test]
fn filterset_invalid_regex() {
    let context = TestContext::with_file("test.py", TWO_TESTS);
    assert_cmd_snapshot!(context.command_no_parallel().arg("-E").arg("test(/[invalid/)"), @"
    success: false
    exit_code: 2
    ----- stdout -----

    ----- stderr -----
    karva failed
      Cause: invalid `--filter` expression
      Cause: invalid regex `/[invalid/` in filter expression `test(/[invalid/)`: regex parse error:
        [invalid
        ^
    error: unclosed character class
    ");
}

#[test]
fn filterset_invalid_regex_bad_escape() {
    let context = TestContext::with_file("test.py", TWO_TESTS);
    assert_cmd_snapshot!(
        context.command_no_parallel().arg("-E").arg(r"test(/\p{Invalid}/)"),
        @r"
    success: false
    exit_code: 2
    ----- stdout -----

    ----- stderr -----
    karva failed
      Cause: invalid `--filter` expression
      Cause: invalid regex `/\p{Invalid}/` in filter expression `test(/\p{Invalid}/)`: regex parse error:
        \p{Invalid}
        ^^^^^^^^^^^
    error: Unicode property not found
    "
    );
}

#[test]
fn filterset_unknown_predicate() {
    let context = TestContext::with_file("test.py", "def test_x(): assert True\n");
    assert_cmd_snapshot!(
        context.command_no_parallel().arg("-E").arg("package(foo)"),
        @"
    success: false
    exit_code: 2
    ----- stdout -----

    ----- stderr -----
    karva failed
      Cause: invalid `--filter` expression
      Cause: unknown predicate `package` in filter expression `package(foo)` (expected `test` or `tag`)
    "
    );
}

#[test]
fn filterset_unclosed_paren() {
    let context = TestContext::with_file("test.py", "def test_x(): assert True\n");
    assert_cmd_snapshot!(
        context.command_no_parallel().arg("-E").arg("tag(slow"),
        @"
    success: false
    exit_code: 2
    ----- stdout -----

    ----- stderr -----
    karva failed
      Cause: invalid `--filter` expression
      Cause: expected closing `)` in filter expression `tag(slow`
    "
    );
}

#[test]
fn filterset_empty_matcher_body() {
    let context = TestContext::with_file("test.py", "def test_x(): assert True\n");
    assert_cmd_snapshot!(
        context.command_no_parallel().arg("-E").arg("tag()"),
        @"
    success: false
    exit_code: 2
    ----- stdout -----

    ----- stderr -----
    karva failed
      Cause: invalid `--filter` expression
      Cause: expected a matcher body in filter expression `tag()`
    "
    );
}

#[test]
fn filterset_empty_expression() {
    let context = TestContext::with_file("test.py", "def test_x(): assert True\n");
    assert_cmd_snapshot!(
        context.command_no_parallel().arg("-E").arg(""),
        @"
    success: false
    exit_code: 2
    ----- stdout -----

    ----- stderr -----
    karva failed
      Cause: invalid `--filter` expression
      Cause: empty filter expression ``
    "
    );
}

#[test]
fn filterset_excludes_missing_fixtures() {
    let context = TestContext::with_file(
        "test.py",
        r"
def test_pass():
    assert True

def test_filtered_out(missing_fixture):
    assert False
",
    );
    assert_cmd_snapshot!(context.command_no_parallel().arg("-E").arg("test(test_pass)"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test::test_pass
    ────────────
         Summary [TIME] 2 tests run: 1 passed, 1 skipped

    ----- stderr -----
    ");
    assert_cmd_snapshot!(context.command_no_parallel().arg("-E").arg("test(test_filtered_out)"), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 2 tests across 1 worker
           ERROR [TIME] test::test_filtered_out

    failures:

    test::test_filtered_out:

    error[missing-fixtures]: Test `test_filtered_out` has missing fixtures
     --> test.py:5:5
      |
    5 | def test_filtered_out(missing_fixture):
      |     ^^^^^^^^^^^^^^^^^
    info: Missing fixtures: `missing_fixture`

    ────────────
         Summary [TIME] 2 tests run: 0 passed, 1 error, 1 skipped

    ----- stderr -----
    ");
}

#[rstest]
fn filterset_excludes_parametrized_missing_fixtures(
    #[values("test(test_pass)", "tag(selected)")] filter: &str,
) {
    let context = TestContext::with_file(
        "test.py",
        r#"
import karva

@karva.tags.selected
def test_pass():
    assert True

@karva.tags.parametrize("value", [1, 2])
def test_filtered_out(value, missing_fixture):
    assert False
"#,
    );
    assert_cmd_snapshot!(context.command_no_parallel().arg("-E").arg(filter), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test::test_pass
    ────────────
         Summary [TIME] 3 tests run: 1 passed, 2 skipped

    ----- stderr -----
    ");
}

#[test]
fn filterset_parameter_tags_apply_before_fixture_errors() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import pytest

@pytest.mark.parametrize("value", [
    pytest.param(1, marks=pytest.mark.selected, id="selected"),
    pytest.param(2, id="excluded"),
    pytest.param(3, marks=pytest.mark.selected, id="also-selected"),
])
def test_cases(value, missing_fixture):
    assert False
"#,
    );
    assert_cmd_snapshot!(context.command_no_parallel().arg("-E").arg("tag(selected)"), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test::test_cases(selected)
           ERROR [TIME] test::test_cases(also-selected)

    failures:

    test::test_cases(also-selected):
    test::test_cases(selected):

    error[missing-fixtures]: Test `test_cases` has missing fixtures
     --> test.py:9:5
      |
    9 | def test_cases(value, missing_fixture):
      |     ^^^^^^^^^^
    info: Missing fixtures: `missing_fixture`

    ────────────
         Summary [TIME] 3 tests run: 0 passed, 2 errors, 1 skipped

    ----- stderr -----
    ");
}

const BROKEN_MODULE: &str = r"
import pytest
import missing_dependency

def test_plain():
    pass

@pytest.mark.parametrize('value', [1, 2, 3])
def test_cases(value):
    pass
";

#[test]
fn filter_does_not_load_files_that_cannot_match() {
    let context = TestContext::with_files([
        ("test_a.py", "def test_alpha(): pass\n"),
        ("test_broken.py", BROKEN_MODULE),
    ]);

    assert_cmd_snapshot!(
        context
            .command_no_parallel()
            .args(["--status-level=all", "-E", "test(=test_a::test_alpha)"]),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 3 tests across 1 worker
            SKIP [TIME] test_broken::test_cases
            SKIP [TIME] test_broken::test_cases
            SKIP [TIME] test_broken::test_cases
            SKIP [TIME] test_broken::test_plain
            PASS [TIME] test_a::test_alpha
    ────────────
         Summary [TIME] 5 tests run: 1 passed, 4 skipped

    ----- stderr -----
    "
    );
    assert_cmd_snapshot!(
        context
            .command()
            .args(["-E", "test(=test_a::missing)", "-E", "tag(slow) & test(=test_a::other)"]),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 3 tests across 0 workers
    ────────────
         Summary [TIME] 5 tests run: 0 passed, 5 skipped

    ----- stderr -----
    "
    );
}

#[rstest]
fn filter_loads_files_that_might_match(
    #[values(
        "test(~alpha)",
        "test(=test_a::test_alpha) | tag(slow)",
        "not tag(slow) & test(~test_alpha)",
        "not test(=test_broken::test_plain)"
    )]
    filter: &str,
) {
    let context = TestContext::with_files([
        ("test_a.py", "def test_alpha(): pass\n"),
        ("test_broken.py", BROKEN_MODULE),
    ]);

    assert_cmd_snapshot!(context.command_no_parallel().args(["-E", filter]), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 3 tests across 1 worker
            PASS [TIME] test_a::test_alpha

    diagnostics:

    error[failed-to-import-module]: Failed to import python module `test_broken`: No module named 'missing_dependency'

    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

/// Fixture parameters name tests whether the fixture is local, inherited, or imported.
#[rstest]
fn filter_matches_fixture_parameters_from_any_source(
    #[values(
        "test(~pg)",
        "test(/pg/)",
        "test(#*pg*)",
        "(test(~lite) | test(~pg)) - test(~lite)"
    )]
    filter: &str,
) {
    let context = fixture_parameter_context();

    assert_cmd_snapshot!(
        context
            .command_no_parallel()
            .args(["--status-level=all", "-E", filter]),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 3 tests across 1 worker
            PASS [TIME] test_imported::test_c('pg')
            SKIP [TIME] test_imported::test_c('lite')
            PASS [TIME] test_local::test_a('pg')
            SKIP [TIME] test_local::test_a('lite')
            PASS [TIME] inherited.test_inherited::test_b('pg')
            SKIP [TIME] inherited.test_inherited::test_b('lite')
    ────────────
         Summary [TIME] 6 tests run: 3 passed, 3 skipped

    ----- stderr -----
    "
    );
}

#[test]
fn filter_excludes_fixture_parameters_from_any_source() {
    let context = fixture_parameter_context();
    let run = |filter: &str| {
        let mut command = context.command_no_parallel();
        command.args(["--status-level=all", "-E", filter]);
        command
    };

    assert_cmd_snapshot!(run("test(~missing)"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 3 tests across 1 worker
            SKIP [TIME] test_imported::test_c('pg')
            SKIP [TIME] test_imported::test_c('lite')
            SKIP [TIME] test_local::test_a('pg')
            SKIP [TIME] test_local::test_a('lite')
            SKIP [TIME] inherited.test_inherited::test_b('pg')
            SKIP [TIME] inherited.test_inherited::test_b('lite')
    ────────────
         Summary [TIME] 6 tests run: 0 passed, 6 skipped

    ----- stderr -----
    ");
    assert_cmd_snapshot!(run("test(=test_imported::test_other)"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 3 tests across 1 worker
            SKIP [TIME] test_imported::test_c
            SKIP [TIME] test_local::test_a('pg')
            SKIP [TIME] test_local::test_a('lite')
            SKIP [TIME] inherited.test_inherited::test_b('pg')
            SKIP [TIME] inherited.test_inherited::test_b('lite')
    ────────────
         Summary [TIME] 5 tests run: 0 passed, 5 skipped

    ----- stderr -----
    ");
}

fn fixture_parameter_context() -> TestContext {
    let fixture = |options: &str| {
        format!(
            "import karva\n@karva.fixture(params=['pg', 'lite']{options})\n\
             def database(request): return request.param\n"
        )
    };
    let context = TestContext::with_file("plugin.py", fixture(", auto_use=True"));
    context.write_file(
        "test_local.py",
        format!("{}def test_a(database): pass\n", fixture("")),
    );
    context.write_file("inherited/conftest.py", fixture(", auto_use=True"));
    context.write_file("inherited/test_inherited.py", "def test_b(): pass\n");
    context.write_file(
        "test_imported.py",
        "from plugin import database\ndef test_c(): pass\n",
    );
    context
}

/// Test classes match by class or method name, wherever their methods are defined.
#[test]
fn filter_matches_test_classes() {
    let context = TestContext::with_files([
        (
            "plugin.py",
            "class Base:\n    def test_shared(self): pass\nclass TestPlugin(Base): pass\n",
        ),
        (
            "test_classes.py",
            r"
from plugin import Base, TestPlugin

class Shared:
    def test_shared(self): pass

class TestLocal:
    def test_own(self): pass

class TestInherited(Shared): pass

class TestImported(Base): pass
",
        ),
        ("test_plain.py", "def test_plain(): pass\n"),
    ]);

    let run = |filter: &str| {
        let mut command = context.command_no_parallel();
        command.args(["--status-level=pass", "-E", filter]);
        command
    };

    assert_cmd_snapshot!(run("test(~TestLocal)"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 5 tests across 1 worker
            PASS [TIME] test_classes::TestLocal::test_own
    ────────────
         Summary [TIME] 5 tests run: 1 passed, 4 skipped

    ----- stderr -----
    ");
    assert_cmd_snapshot!(run("test(~test_shared)"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 5 tests across 1 worker
            PASS [TIME] plugin::TestPlugin::test_shared
            PASS [TIME] test_classes::TestInherited::test_shared
            PASS [TIME] test_classes::TestImported::test_shared
    ────────────
         Summary [TIME] 5 tests run: 3 passed, 2 skipped

    ----- stderr -----
    ");
    assert_cmd_snapshot!(run("test(=test_classes::TestImported::test_shared)"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 5 tests across 1 worker
            PASS [TIME] test_classes::TestImported::test_shared
    ────────────
         Summary [TIME] 5 tests run: 1 passed, 4 skipped

    ----- stderr -----
    ");
    assert_cmd_snapshot!(run("test(~TestInherited) & test(~test_shared)"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 5 tests across 1 worker
            PASS [TIME] test_classes::TestInherited::test_shared
    ────────────
         Summary [TIME] 5 tests run: 1 passed, 4 skipped

    ----- stderr -----
    ");
    assert_cmd_snapshot!(run("test(=test_classes::TestLocal::test_missing)"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 5 tests across 1 worker
    ────────────
         Summary [TIME] 5 tests run: 0 passed, 5 skipped

    ----- stderr -----
    ");
}

/// Unseen fixtures can only extend a name, so another test's exact name still excludes.
#[test]
fn filter_loads_files_whose_parameters_are_unknown() {
    let context = TestContext::with_files([
        (
            "plugin.py",
            "import karva\n@karva.fixture(auto_use=True)\ndef resource(): pass\n",
        ),
        ("tests/conftest.py", "from plugin import resource\n"),
        ("tests/test_a.py", "def test_alpha(): pass\n"),
        (
            "tests/test_b.py",
            "print('loaded')\ndef test_beta(): pass\n",
        ),
    ]);
    let run = |filter: &str| {
        let mut command = context.command_no_parallel();
        command.args(["-s", "-E", filter]);
        command
    };

    assert_cmd_snapshot!(run("test(=tests.test_a::test_alpha)"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] tests.test_a::test_alpha
    ────────────
         Summary [TIME] 2 tests run: 1 passed, 1 skipped

    ----- stderr -----
    ");
    assert_cmd_snapshot!(run("test(~alpha)"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
    loaded
            PASS [TIME] tests.test_a::test_alpha
    ────────────
         Summary [TIME] 2 tests run: 1 passed, 1 skipped

    ----- stderr -----
    ");
}

#[rstest]
fn filter_loads_files_that_might_report_other_tests(
    #[values(
        "class TestMore:\n    value = 1",
        "from plugin import *",
        "from plugin import test_more",
        "def pytest_generate_tests(metafunc): pass",
        "globals()['test_more'] = print"
    )]
    source: &str,
) {
    let context = TestContext::with_files([
        ("test_a.py", "def test_alpha(): pass\n"),
        ("plugin.py", "def test_more(): pass\n"),
    ]);
    context.write_file("test_b.py", format!("{source}\n{BROKEN_MODULE}"));

    assert_cmd_snapshot!(
        context
            .command_no_parallel()
            .args(["-E", "test(=test_a::test_alpha)"]),
        @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 4 tests across 1 worker
            PASS [TIME] test_a::test_alpha

    diagnostics:

    error[failed-to-import-module]: Failed to import python module `test_b`: No module named 'missing_dependency'

    ────────────
         Summary [TIME] 2 tests run: 1 passed, 1 skipped

    ----- stderr -----
    "
    );
}

#[test]
fn filter_loads_every_file_for_coverage_and_strict_tags() {
    let context = TestContext::with_files([
        ("test_a.py", "def test_alpha(): pass\n"),
        ("test_b.py", "print('loaded')\ndef test_beta(): pass\n"),
    ]);
    let filter = ["-E", "test(=test_a::test_alpha)"];

    assert_cmd_snapshot!(
        context.command_no_parallel().args(filter).arg("--cov"),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test_a::test_alpha
    ────────────
         Summary [TIME] 2 tests run: 1 passed, 1 skipped

    Name        Stmts   Miss   Cover
    [LONG-LINE]
    test_a.py       1      0    100%
    test_b.py       2      0    100%
    [LONG-LINE]
    TOTAL           3      0    100%

    ----- stderr -----
    "
    );

    context.write_file(
        "test_b.py",
        "import karva\n@karva.tags.unregistered\ndef test_beta(): pass\n",
    );
    context.write_file("karva.toml", "[profile.default.test]\nstrict-tags = true\n");
    assert_cmd_snapshot!(context.command_no_parallel().args(filter), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test_a::test_alpha

    diagnostics:

    error[unknown-tag]: Tag `unregistered` is not registered
     --> test_b.py:2:13
      |
    2 | @karva.tags.unregistered
      |             ^^^^^^^^^^^^ unregistered tag
    info: Register `unregistered` in the project-wide `[tags]` table.

    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn filter_reports_skips_from_files_it_does_not_load() {
    let context = TestContext::with_file("test_broken.py", BROKEN_MODULE);

    assert_cmd_snapshot!(
        context.command_no_parallel().args([
            "-E",
            "test(=test_a::test_alpha)",
            "--result-output=results.json",
        ]),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 0 workers
    ────────────
         Summary [TIME] 4 tests run: 0 passed, 4 skipped

    ----- stderr -----
    "
    );
    assert_snapshot!(context.read_file("results.json"), @r#"
    {
      "schema_version": 2,
      "status": "passed",
      "elapsed_seconds": "[TIME]",
      "stats": {
        "total": 4,
        "passed": 0,
        "failed": 0,
        "errors": 0,
        "skipped": 4,
        "expected_failure": 0,
        "flaky": 0,
        "slow": 0
      },
      "tests": [
        {
          "module": "test_broken",
          "name": "test_cases",
          "full_name": "test_broken::test_cases",
          "status": "skipped",
          "duration_seconds": "[TIME]"
        },
        {
          "module": "test_broken",
          "name": "test_cases",
          "full_name": "test_broken::test_cases",
          "status": "skipped",
          "duration_seconds": "[TIME]"
        },
        {
          "module": "test_broken",
          "name": "test_cases",
          "full_name": "test_broken::test_cases",
          "status": "skipped",
          "duration_seconds": "[TIME]"
        },
        {
          "module": "test_broken",
          "name": "test_plain",
          "full_name": "test_broken::test_plain",
          "status": "skipped",
          "duration_seconds": "[TIME]"
        }
      ]
    }
    "#);
}

#[test]
fn filter_counts_a_module_that_skips_itself_once() {
    let context = TestContext::with_files([
        ("test_a.py", "def test_alpha(): pass\n"),
        (
            "test_b.py",
            "import karva\nkarva.skip('unsupported')\ndef test_beta(): pass\ndef test_gamma(): pass\n",
        ),
    ]);

    assert_cmd_snapshot!(
        context
            .command_no_parallel()
            .args(["--status-level=all", "-E", "test(=test_a::test_alpha)"]),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 3 tests across 1 worker
            SKIP [TIME] test_b::<module>: unsupported
            PASS [TIME] test_a::test_alpha
    ────────────
         Summary [TIME] 2 tests run: 1 passed, 1 skipped

    ----- stderr -----
    "
    );
}

#[test]
fn filter_does_not_move_tests_between_slices() {
    let context = TestContext::with_files([
        ("test_a.py", "def test_1(): pass\ndef test_2(): pass\n"),
        ("test_b.py", "def test_3(): pass\ndef test_4(): pass\n"),
    ]);
    let run = |slice: &str| {
        let mut command = context.command_no_parallel();
        command.args([
            "--status-level=all",
            "-E",
            "test(~test_4)",
            "--partition",
            slice,
        ]);
        command
    };

    assert_cmd_snapshot!(run("slice:1/2"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 0 workers
            SKIP [TIME] test_a::test_1
            SKIP [TIME] test_b::test_3
    ────────────
         Summary [TIME] 2 tests run: 0 passed, 2 skipped

    ----- stderr -----
    ");
    assert_cmd_snapshot!(run("slice:2/2"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            SKIP [TIME] test_a::test_2
            PASS [TIME] test_b::test_4
    ────────────
         Summary [TIME] 2 tests run: 1 passed, 1 skipped

    ----- stderr -----
    ");
}
