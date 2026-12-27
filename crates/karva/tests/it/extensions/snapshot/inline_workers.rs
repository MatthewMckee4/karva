//! Inline snapshot updates collected from workers and written once per file.

use std::fmt::Write as _;

use insta_cmd::assert_cmd_snapshot;
use rstest::rstest;

use crate::common::TestContext;

/// Enough updates that independent writers of one file reliably overwrite each other.
const CONTENDED_UPDATES: usize = 200;

/// Tests alternating single-line and multiline values, so edits also shift lines.
fn contended_source(updated: bool) -> String {
    let mut source = String::from("import karva\n");
    for index in 0..CONTENDED_UPDATES {
        let multiline = index % 2 == 1;
        let value = if multiline {
            format!("value {index}\\nend")
        } else {
            format!("value {index}")
        };
        let inline = match (updated, multiline) {
            (false, _) => "\"\"".to_string(),
            (true, false) => format!("\"value {index}\""),
            (true, true) => {
                format!("\"\"\"\\\n        value {index}\n        end\n        \"\"\"")
            }
        };
        let _ = write!(
            source,
            "\ndef test_{index}():\n    karva.assert_snapshot(\"{value}\", inline={inline})\n"
        );
    }
    source
}

#[test]
fn updates_from_many_workers_are_all_written() {
    let context = TestContext::with_file("test.py", contended_source(false));

    assert_cmd_snapshot!(
        context.command().args(["--num-workers", "8", "--snapshot-update", "--status-level=none"]),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 200 tests run: 200 passed, 0 skipped

    ----- stderr -----
    "
    );

    assert_eq!(context.read_file("test.py"), contended_source(true));
}

#[test]
fn updates_in_helper_shared_by_test_files_are_all_written() {
    let context = TestContext::with_files([
        (
            "helper.py",
            r#"
import karva

def check_first():
    karva.assert_snapshot("first\nvalue", inline="")

def check_second():
    karva.assert_snapshot("second", inline="")
"#,
        ),
        (
            "test_a.py",
            r"
import helper

def test_first():
    helper.check_first()

def test_second():
    helper.check_second()
",
        ),
        (
            "test_b.py",
            r"
import helper

def test_second():
    helper.check_second()

def test_first():
    helper.check_first()
",
        ),
    ]);

    assert_cmd_snapshot!(
        context.command().args(["--num-workers", "4", "--snapshot-update", "--status-level=none"]),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 4 tests run: 4 passed, 0 skipped

    ----- stderr -----
    "
    );

    insta::assert_snapshot!(context.read_file("helper.py"), @r#"

    import karva

    def check_first():
        karva.assert_snapshot("first/nvalue", inline="""/
            first
            value
            """)

    def check_second():
        karva.assert_snapshot("second", inline="second")
    "#);
}

#[rstest]
fn conflicting_values_fail_without_blocking_other_updates(#[values("1", "2")] num_workers: &str) {
    let context = TestContext::with_file(
        "test.py",
        r#"
import karva

@karva.tags.parametrize("value", ["one", "two"])
def test_conflict(value):
    karva.assert_snapshot(value, inline="")

@karva.tags.parametrize("value", ["one", "two"])
def test_agree(value):
    karva.assert_snapshot("same", inline="")
"#,
    );

    assert_cmd_snapshot!(
        context.command().args([
            "--num-workers",
            num_workers,
            "--snapshot-update",
            "--status-level=none",
        ]),
        @"
    success: false
    exit_code: 1
    ----- stdout -----

    diagnostics:

    error[inline-snapshot-update]: inline snapshot at `test.py:6` was not updated because it received different values in one run; use a separate assertion for each value, or a snapshot file

    ────────────
         Summary [TIME] 4 tests run: 4 passed, 0 skipped

    ----- stderr -----
    "
    );

    insta::assert_snapshot!(context.read_file("test.py"), @r#"

    import karva

    @karva.tags.parametrize("value", ["one", "two"])
    def test_conflict(value):
        karva.assert_snapshot(value, inline="")

    @karva.tags.parametrize("value", ["one", "two"])
    def test_agree(value):
        karva.assert_snapshot("same", inline="same")
    "#);
}

#[test]
fn latest_attempt_replaces_earlier_value() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import os
import karva

def test_retried():
    attempt = os.environ["KARVA_ATTEMPT"]
    karva.assert_snapshot(f"attempt {attempt}", inline="")
    assert attempt == "2"
"#,
    );

    assert_cmd_snapshot!(
        context.command().args(["--retry", "1", "--snapshot-update"]),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
      TRY 1 FAIL [TIME] test::test_retried
      TRY 2 PASS [TIME] test::test_retried
    ────────────
         Summary [TIME] 1 test run: 1 passed (1 flaky), 0 skipped
       FLAKY 2/2 [TIME] test::test_retried

    ----- stderr -----
    "
    );

    insta::assert_snapshot!(context.read_file("test.py"), @r#"

    import os
    import karva

    def test_retried():
        attempt = os.environ["KARVA_ATTEMPT"]
        karva.assert_snapshot(f"attempt {attempt}", inline="attempt 2")
        assert attempt == "2"
    "#);
}

#[test]
fn retry_after_worker_timeout_replaces_earlier_value() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import os
import time
import karva

@karva.tags.timeout(1)
def test_timed_out():
    attempt = os.environ["KARVA_ATTEMPT"]
    karva.assert_snapshot(f"attempt {attempt}", inline="")
    if attempt == "1":
        time.sleep(60)
"#,
    );

    assert_cmd_snapshot!(
        context.command().args(["--retry", "1", "--snapshot-update"]),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
      TRY 1 FAIL [TIME] test::test_timed_out
      TRY 2 PASS [TIME] test::test_timed_out
    ────────────
         Summary [TIME] 1 test run: 1 passed (1 flaky), 0 skipped
       FLAKY 2/2 [TIME] test::test_timed_out

    ----- stderr -----
    "
    );

    insta::assert_snapshot!(context.read_file("test.py"), @r#"

    import os
    import time
    import karva

    @karva.tags.timeout(1)
    def test_timed_out():
        attempt = os.environ["KARVA_ATTEMPT"]
        karva.assert_snapshot(f"attempt {attempt}", inline="attempt 2")
        if attempt == "1":
            time.sleep(60)
    "#);
}

#[test]
fn updates_survive_worker_crash() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import os
import karva

def test_before():
    karva.assert_snapshot("before", inline="")

def test_crash():
    karva.assert_snapshot("during", inline="")
    os._exit(1)

def test_after():
    karva.assert_snapshot("after", inline="")
"#,
    );

    assert_cmd_snapshot!(
        context.command().args(["--snapshot-update", "--status-level=none"]),
        @"
    success: false
    exit_code: 1
    ----- stdout -----

    failures:

    test::test_crash:

    error[worker-crashed]: Worker terminated with exit code 1 while running `test::test_crash`

    ────────────
         Summary [TIME] 3 tests run: 2 passed, 1 error, 0 skipped

    ----- stderr -----
    ERROR Worker 0 failed with exit code 1 in [TIME]
    "
    );

    insta::assert_snapshot!(context.read_file("test.py"), @r#"

    import os
    import karva

    def test_before():
        karva.assert_snapshot("before", inline="before")

    def test_crash():
        karva.assert_snapshot("during", inline="during")
        os._exit(1)

    def test_after():
        karva.assert_snapshot("after", inline="after")
    "#);
}

#[test]
fn updates_survive_max_fail() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import karva

def test_before():
    karva.assert_snapshot("before", inline="")

def test_failure():
    assert False

def test_not_run():
    karva.assert_snapshot("not run", inline="")
"#,
    );

    assert_cmd_snapshot!(
        context.command().args(["--max-fail", "1", "--snapshot-update"]),
        @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 3 tests across 1 worker
            PASS [TIME] test::test_before
            FAIL [TIME] test::test_failure

    failures:

    test::test_failure:

    error[test-failure]: Test `test_failure` failed
     --> test.py:7:5
      |
    7 | def test_failure():
      |     ^^^^^^^^^^^^
    info: Test failed here
     --> test.py:8:5
      |
    8 |     assert False
      |     ^^^^^^^^^^^^

    ────────────
         Summary [TIME] 2 tests run: 1 passed, 1 failed, 0 skipped

    ----- stderr -----
    "
    );

    insta::assert_snapshot!(context.read_file("test.py"), @r#"

    import karva

    def test_before():
        karva.assert_snapshot("before", inline="before")

    def test_failure():
        assert False

    def test_not_run():
        karva.assert_snapshot("not run", inline="")
    "#);
}

#[test]
fn source_changed_during_run_is_reported_and_kept() {
    let context = TestContext::with_file(
        "test.py",
        r##"
from pathlib import Path
import karva

def test_update():
    karva.assert_snapshot("value", inline="")

def test_edit():
    source = Path(__file__)
    source.write_text("# edited by a test\n" + source.read_text())
"##,
    );

    assert_cmd_snapshot!(
        context.command().args(["--snapshot-update"]),
        @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test::test_update
            PASS [TIME] test::test_edit

    diagnostics:

    error[inline-snapshot-update]: failed to update inline snapshots in `test.py`: the file changed while tests were running; run `--snapshot-update` again

    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    "
    );

    insta::assert_snapshot!(context.read_file("test.py"), @r##"
    # edited by a test

    from pathlib import Path
    import karva

    def test_update():
        karva.assert_snapshot("value", inline="")

    def test_edit():
        source = Path(__file__)
        source.write_text("# edited by a test\n" + source.read_text())
    "##);
}

#[cfg(unix)]
#[test]
fn write_failure_is_reported() {
    use std::fs::{Permissions, set_permissions};
    use std::os::unix::fs::PermissionsExt;

    let context = TestContext::with_file(
        "tests/test_update.py",
        r#"
import karva

def test_update():
    karva.assert_snapshot("value", inline="")
"#,
    );
    let tests = context.root().join("tests");
    set_permissions(&tests, Permissions::from_mode(0o555)).expect("make directory read-only");
    let mut settings = insta::Settings::clone_current();
    settings.add_filter(r"\.tmp\w+", "[TEMP FILE]");
    settings.bind(|| {
        assert_cmd_snapshot!(context.command().args(["--snapshot-update"]), @r#"
        success: false
        exit_code: 1
        ----- stdout -----
            Starting 1 test across 1 worker
                PASS [TIME] tests.test_update::test_update

        diagnostics:

        error[inline-snapshot-update]: failed to update inline snapshots in `tests/test_update.py`: Permission denied (os error 13) at path "<temp_dir>/tests/[TEMP FILE]"

        ────────────
             Summary [TIME] 1 test run: 1 passed, 0 skipped

        ----- stderr -----
        "#);
    });
    set_permissions(&tests, Permissions::from_mode(0o755)).expect("restore directory");

    insta::assert_snapshot!(context.read_file("tests/test_update.py"), @r#"

    import karva

    def test_update():
        karva.assert_snapshot("value", inline="")
    "#);
}

#[cfg(unix)]
#[test]
fn updates_survive_interruption() {
    use std::process::Stdio;
    use std::time::Duration;

    use crate::cancel::{interrupt, wait_for_file};

    let context = TestContext::with_file(
        "test.py",
        r#"
from pathlib import Path
import time
import karva

def test_done():
    karva.assert_snapshot("done", inline="")

def test_slow():
    Path("started").write_text("1")
    time.sleep(60)
"#,
    );

    let mut child = context
        .command()
        .args(["--no-parallel", "--snapshot-update"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn karva");
    let started = wait_for_file(&context.root().join("started"), Duration::from_secs(20));
    interrupt(&child);
    let status = child.wait().expect("wait for karva");
    started.expect("slow test started");
    assert_eq!(status.code(), Some(1));

    insta::assert_snapshot!(context.read_file("test.py"), @r#"

    from pathlib import Path
    import time
    import karva

    def test_done():
        karva.assert_snapshot("done", inline="done")

    def test_slow():
        Path("started").write_text("1")
        time.sleep(60)
    "#);
}
