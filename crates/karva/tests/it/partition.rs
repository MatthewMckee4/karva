use indoc::indoc;
use insta_cmd::assert_cmd_snapshot;
use rstest::rstest;

use crate::common::TestContext;

const SIX_TESTS: &str = "
def test_a(): pass
def test_b(): pass
def test_c(): pass
def test_d(): pass
def test_e(): pass
def test_f(): pass
";

#[test]
fn slice_first_of_three() {
    let context = TestContext::with_file("test_mod.py", SIX_TESTS);

    assert_cmd_snapshot!(
        context.command_no_parallel().arg("--partition=slice:1/3"),
        @r"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test_mod::test_a
            PASS [TIME] test_mod::test_d
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    "
    );
}

#[test]
fn slice_second_of_three() {
    let context = TestContext::with_file("test_mod.py", SIX_TESTS);

    assert_cmd_snapshot!(
        context.command_no_parallel().arg("--partition=slice:2/3"),
        @r"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test_mod::test_b
            PASS [TIME] test_mod::test_e
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    "
    );
}

#[test]
fn slice_third_of_three() {
    let context = TestContext::with_file("test_mod.py", SIX_TESTS);

    assert_cmd_snapshot!(
        context.command_no_parallel().arg("--partition=slice:3/3"),
        @r"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test_mod::test_c
            PASS [TIME] test_mod::test_f
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    "
    );
}

#[test]
fn slice_one_of_one_runs_everything() {
    let context = TestContext::with_file("test_mod.py", SIX_TESTS);

    assert_cmd_snapshot!(
        context.command_no_parallel().arg("--partition=slice:1/1"),
        @r"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 6 tests across 1 worker
            PASS [TIME] test_mod::test_a
            PASS [TIME] test_mod::test_b
            PASS [TIME] test_mod::test_c
            PASS [TIME] test_mod::test_d
            PASS [TIME] test_mod::test_e
            PASS [TIME] test_mod::test_f
    ────────────
         Summary [TIME] 6 tests run: 6 passed, 0 skipped

    ----- stderr -----
    "
    );
}

#[test]
fn hash_first_of_three() {
    let context = TestContext::with_file("test_mod.py", SIX_TESTS);

    assert_cmd_snapshot!(
        context.command_no_parallel().arg("--partition=hash:1/3"),
        @r"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test_mod::test_c
            PASS [TIME] test_mod::test_e
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    "
    );
}

#[test]
fn hash_second_of_three() {
    let context = TestContext::with_file("test_mod.py", SIX_TESTS);

    assert_cmd_snapshot!(
        context.command_no_parallel().arg("--partition=hash:2/3"),
        @r"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test_mod::test_b
            PASS [TIME] test_mod::test_d
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    "
    );
}

#[test]
fn hash_third_of_three() {
    let context = TestContext::with_file("test_mod.py", SIX_TESTS);

    assert_cmd_snapshot!(
        context.command_no_parallel().arg("--partition=hash:3/3"),
        @r"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test_mod::test_a
            PASS [TIME] test_mod::test_f
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    "
    );
}

#[test]
fn invalid_partition_index_above_total_errors() {
    let context = TestContext::with_file("test_mod.py", SIX_TESTS);

    assert_cmd_snapshot!(
        context.command_no_parallel().arg("--partition=slice:4/3"),
        @r"
    success: false
    exit_code: 2
    ----- stdout -----

    ----- stderr -----
    error: invalid value 'slice:4/3' for '--partition <STRATEGY:M/N>': partition index `M` (4) must not exceed partition count `N` (3)

    For more information, try '--help'.
    "
    );
}

#[test]
fn invalid_partition_strategy_errors() {
    let context = TestContext::with_file("test_mod.py", SIX_TESTS);

    assert_cmd_snapshot!(
        context.command_no_parallel().arg("--partition=random:1/3"),
        @r"
    success: false
    exit_code: 2
    ----- stdout -----

    ----- stderr -----
    error: invalid value 'random:1/3' for '--partition <STRATEGY:M/N>': unknown partition strategy `random`; supported strategies: `slice`, `hash`

    For more information, try '--help'.
    "
    );
}

#[test]
fn partitioned_parametrized_variants_retry_independently() {
    let context = TestContext::with_file(
        "test_mod.py",
        r#"
import os
import karva

@karva.tags.parametrize("value", [1, 2])
def test_a(value):
    assert os.environ["KARVA_ATTEMPT"] == "2"

@karva.tags.parametrize("value", [3, 4])
def test_b(value):
    assert os.environ["KARVA_ATTEMPT"] == "2"
"#,
    );

    assert_cmd_snapshot!(
        context
            .command_no_parallel()
            .args(["--partition=slice:1/2", "--retry=1"]),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
      TRY 1 FAIL [TIME] test_mod::test_a(value=1)
      TRY 2 PASS [TIME] test_mod::test_a(value=1)
      TRY 1 FAIL [TIME] test_mod::test_b(value=3)
      TRY 2 PASS [TIME] test_mod::test_b(value=3)
    ────────────
         Summary [TIME] 2 tests run: 2 passed (2 flaky), 0 skipped
       FLAKY 2/2 [TIME] test_mod::test_a(value=1)
       FLAKY 2/2 [TIME] test_mod::test_b(value=3)

    ----- stderr -----
    "
    );
}

#[test]
fn cached_parametrize_cases_partition_across_workers() {
    let context = TestContext::with_file(
        "test_mod.py",
        r#"
import os
import time
import karva

@karva.tags.parametrize("value", [0, 1, 2, 3, 4, 5, 6, 7, 8, 9])
def test_value(value):
    time.sleep(value / 1000)
    if os.environ.get("RECORD_WORKERS") == "1":
        worker = os.environ["KARVA_WORKER_ID"]
        with open(f"worker-{worker}.txt", "a", encoding="utf-8") as output:
            output.write(f"{value}\n")
"#,
    );

    assert_cmd_snapshot!(context
        .command_no_parallel()
        .arg("--status-level=none"), @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 10 tests run: 10 passed, 0 skipped

    ----- stderr -----
    ");

    assert_cmd_snapshot!(context
        .command()
        .args(["--num-workers=2", "--status-level=none"])
        .env("RECORD_WORKERS", "1"), @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 10 tests run: 10 passed, 0 skipped

    ----- stderr -----
    ");

    let mut first_worker = context
        .read_file("worker-0.txt")
        .lines()
        .map(str::parse::<usize>)
        .collect::<Result<Vec<_>, _>>()
        .expect("worker 0 case indices");
    let second_worker = context
        .read_file("worker-1.txt")
        .lines()
        .map(str::parse::<usize>)
        .collect::<Result<Vec<_>, _>>()
        .expect("worker 1 case indices");
    assert_ne!(first_worker, [] as [usize; 0]);
    assert_ne!(second_worker, [] as [usize; 0]);
    first_worker.extend(second_worker);
    first_worker.sort_unstable();
    assert_eq!(first_worker, (0..10).collect::<Vec<_>>());
}

#[test]
fn dynamic_parametrize_cases_remain_atomic() {
    let context = TestContext::with_file(
        "test_mod.py",
        r#"
import karva

@karva.tags.parametrize("value", range(10))
def test_value(value):
    pass
"#,
    );

    assert_cmd_snapshot!(
        context
            .command()
            .args(["--num-workers=2", "--status-level=none"]),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 10 tests run: 10 passed, 0 skipped

    ----- stderr -----
    "
    );
}

#[test]
fn last_failed_selects_one_parametrize_case() {
    let context = TestContext::with_file(
        "test_mod.py",
        r#"
from pathlib import Path
import karva

@karva.tags.parametrize("value", [0, 1, 2])
def test_value(value):
    if Path("fixed").exists():
        Path("executed").write_text(str(value), encoding="utf-8")
    assert value != 1 or Path("fixed").exists()
"#,
    );

    assert_cmd_snapshot!(context
        .command_no_parallel()
        .arg("--status-level=none"), @r#"
    success: false
    exit_code: 1
    ----- stdout -----

    failures:

    test_mod::test_value(value=1):

    error[test-failure]: Test `test_value` failed
     --> test_mod.py:6:5
      |
    6 | def test_value(value):
      |     ^^^^^^^^^^
    info: Test ran with arguments:
    info:   `value`: `1`
    info: Test failed here
     --> test_mod.py:9:5
      |
    9 |     assert value != 1 or Path("fixed").exists()
      |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: Evaluated values:
      value = 1
      Path("fixed").exists() = False

    ────────────
         Summary [TIME] 3 tests run: 2 passed, 1 failed, 0 skipped

    ----- stderr -----
    "#);

    context.write_file("fixed", "");
    assert_cmd_snapshot!(context
        .command_no_parallel()
        .args(["--last-failed", "--status-level=none"]), @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
    assert_eq!(context.read_file("executed"), "1");
}

#[rstest]
fn unpacked_parametrize_cases_are_not_dropped(
    #[values(
        "'value', [*values]",
        "'value', (*values,)",
        "*names, [*values]",
        "*(), names, values",
        "*(), ['value'], [1, 2, 3]"
    )]
    arguments: &str,
) {
    let context = TestContext::with_file(
        "test_mod.py",
        format!(
            r#"
from karva import tags as kt

values = [1, 2, 3]
names = ["value"]

@kt.parametrize({arguments})
def test_value(value):
    assert value in values
"#,
        ),
    );

    assert_cmd_snapshot!(
        context.command().args(["--num-workers=2", "--status-level=none"]),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 3 tests run: 3 passed, 0 skipped

    ----- stderr -----
    "
    );
}

#[rstest]
fn partitioning_combines_case_counts_for_selectors_from_one_file(
    #[values(
        ["test_mod.py::test_a", "test_mod.py::test_b"],
        ["test_mod.py::test_b", "test_mod.py::test_a"]
    )]
    selectors: [&str; 2],
) {
    let context = TestContext::with_file(
        "test_mod.py",
        indoc! {r"
            import karva

            @karva.tags.parametrize('value', [1, 2, 3])
            def test_a(value): pass

            @karva.tags.parametrize('value', [4, 5, 6])
            def test_b(value): pass
        "},
    );
    insta::allow_duplicates! {
        assert_cmd_snapshot!(context.command_no_parallel().arg("--partition=slice:1/2").args(selectors), @"
        success: true
        exit_code: 0
        ----- stdout -----
            Starting 2 tests across 1 worker
                PASS [TIME] test_mod::test_a(value=1)
                PASS [TIME] test_mod::test_a(value=3)
                PASS [TIME] test_mod::test_b(value=5)
        ────────────
             Summary [TIME] 3 tests run: 3 passed, 0 skipped

        ----- stderr -----
        ");
    }
}

#[rstest]
fn module_and_function_parametrize_cases_are_not_dropped(
    #[values(
        "pytestmark = pytest.mark.parametrize('module_value', [1, 2, 3])",
        "karva_tag = karva.tags.parametrize('module_value', [1, 2, 3])",
        "if True:\n    pytestmark = pytest.mark.parametrize('module_value', [1, 2, 3])",
        "from marks import pytestmark"
    )]
    module_mark: &str,
) {
    let context = TestContext::with_files([
        (
            "marks.py",
            indoc! {r"
                import pytest
                pytestmark = pytest.mark.parametrize('module_value', [1, 2, 3])
            "},
        ),
        (
            "test_mod.py",
            &format!(
                r#"
import karva
import pytest

{module_mark}

@pytest.mark.parametrize("function_value", [4, 5])
def test_values(module_value, function_value):
    assert module_value in [1, 2, 3]
    assert function_value in [4, 5]
"#,
            ),
        ),
    ]);

    assert_cmd_snapshot!(
        context.command().args(["--num-workers=2", "--status-level=none"]),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 6 tests run: 6 passed, 0 skipped

    ----- stderr -----
    "
    );
}

/// Sorted lines that every worker appended to `cases.txt`.
fn recorded_cases(context: &TestContext) -> Vec<String> {
    let mut cases = context
        .read_file("cases.txt")
        .lines()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    cases.sort_unstable();
    cases
}

/// Records each case with its worker, so a missed or repeated case is visible.
const RECORDING_TEST: &str = r#"

@pytest.mark.parametrize("value", VALUES)
def test_value(value):
    with open("cases.txt", "a", encoding="utf-8") as output:
        output.write(f"{value}\n")
    with open(f"worker-{os.environ['KARVA_WORKER_ID']}.txt", "a", encoding="utf-8"):
        pass
"#;

#[test]
fn named_constant_cases_run_once_across_workers() {
    let context = TestContext::with_file(
        "test_mod.py",
        format!("import os\nimport pytest\n\nVALUES = [0, 1, 2, 3, 4, 5]\n{RECORDING_TEST}"),
    );

    assert_cmd_snapshot!(
        context.command().args(["--num-workers=2", "--status-level=none"]),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 6 tests run: 6 passed, 0 skipped

    ----- stderr -----
    "
    );
    assert_eq!(recorded_cases(&context), ["0", "1", "2", "3", "4", "5"]);
    assert!(context.root().join("worker-0.txt").exists());
    assert!(context.root().join("worker-1.txt").exists());
}

#[rstest]
#[case::method("VALUES.append(3)")]
#[case::augmented_assignment("VALUES += [3]")]
#[case::rebinding("VALUES = [*VALUES, 3]")]
#[case::namespace("globals()['VALUES'].append(3)")]
#[case::dynamic_code("exec('VALUES' + '.append(3)')")]
#[case::alias("OTHER = VALUES\nOTHER.append(3)")]
#[case::helper("def extend(values): values.append(3)\nextend(VALUES)")]
#[case::decorator("@pytest.mark.parametrize('value', [VALUES.append(3)])\ndef helper(value): pass")]
fn changed_constant_cases_run_once_across_workers(#[case] change: &str) {
    let context = TestContext::with_file(
        "test_mod.py",
        format!("import os\nimport pytest\n\nVALUES = [0, 1, 2]\n{change}\n{RECORDING_TEST}"),
    );

    insta::allow_duplicates! {
        assert_cmd_snapshot!(
            context.command().args(["--num-workers=2", "--status-level=none"]),
            @"
        success: true
        exit_code: 0
        ----- stdout -----
        ────────────
             Summary [TIME] 4 tests run: 4 passed, 0 skipped

        ----- stderr -----
        "
        );
    }
    assert_eq!(recorded_cases(&context), ["0", "1", "2", "3"]);
}

/// An imported class reads its own module's constant, whatever the importer calls its own.
#[test]
fn imported_class_cases_ignore_the_importing_modules_constants() {
    let context = TestContext::with_files([
        (
            "pyproject.toml",
            "[tool.pytest.ini_options]\ncollect_imported_tests = true\n",
        ),
        (
            "shared.py",
            r#"
import pytest

VALUES = [0, 1, 2, 3]

class TestShared:
    @pytest.mark.parametrize("value", VALUES)
    def test_value(self, value):
        with open("cases.txt", "a", encoding="utf-8") as output:
            output.write(f"{value}\n")
"#,
        ),
        (
            "test_mod.py",
            "import pytest\nfrom shared import TestShared\n\nVALUES = [0, 1]\n",
        ),
    ]);

    assert_cmd_snapshot!(
        context
            .command()
            .args(["test_mod.py", "--num-workers=2", "--status-level=none"]),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 4 tests run: 4 passed, 0 skipped

    ----- stderr -----
    "
    );
    assert_eq!(recorded_cases(&context), ["0", "1", "2", "3"]);
}

#[test]
fn constant_resized_by_another_module_fails_before_running_cases() {
    let context = TestContext::with_files([
        (
            "helper.py",
            r#"
import sys

def extend():
    sys._getframe(1).f_globals["VALUES"].append(3)
"#,
        ),
        (
            "test_mod.py",
            &format!(
                "import os\nimport helper\nimport pytest\n\nVALUES = [0, 1, 2]\nhelper.extend()\n{RECORDING_TEST}"
            ),
        ),
    ]);

    assert_cmd_snapshot!(
        context.command_no_parallel().arg("--status-level=none"),
        @"
    success: false
    exit_code: 1
    ----- stdout -----

    failures:

    test_mod::test_value:

    error[invalid-parametrize]: Expected 3 parameter cases from the source, but the module defined 4
      --> test_mod.py:10:5
       |
    10 | def test_value(value):
       |     ^^^^^^^^^^

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    "
    );
    assert!(!context.root().join("cases.txt").exists());
}
