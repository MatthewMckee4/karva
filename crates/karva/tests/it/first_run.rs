//! Default worker counts when no test durations are recorded.

use insta::allow_duplicates;
use insta_cmd::assert_cmd_snapshot;
use karva_static::EnvVars;
use rstest::rstest;

use crate::common::TestContext;

/// A first run that may use four workers and does not list passing tests.
fn first_run(context: &TestContext) -> std::process::Command {
    let mut command = context.command();
    command
        .env(EnvVars::KARVA_MAX_PARALLELISM, "4")
        .args(["--no-cache", "--status-level=fail"]);
    command
}

#[test]
fn quick_suite_keeps_one_worker() {
    let context = TestContext::with_file(
        "test_quick.py",
        r"
def test_1(): pass
def test_2(): pass
def test_3(): pass
",
    );

    assert_cmd_snapshot!(first_run(&context), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 3 tests across 1 worker
    ────────────
         Summary [TIME] 3 tests run: 3 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn slow_suite_adds_workers() {
    let context = TestContext::with_file(
        "test_slow.py",
        r"
import time

import karva

@karva.tags.parametrize('value', [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11])
def test_slow(value): time.sleep(0.4)
",
    );

    assert_cmd_snapshot!(first_run(&context), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
          Adding 3 workers
    ────────────
         Summary [TIME] 12 tests run: 12 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn slow_shared_import_does_not_add_workers() {
    let tests = "import time\ndef test_1(): time.sleep(0.1)\ndef test_2(): time.sleep(0.1)\n";
    let context = TestContext::with_files([
        ("conftest.py", "import time; time.sleep(1)\n"),
        ("test_a.py", tests),
        ("test_b.py", tests),
    ]);

    assert_cmd_snapshot!(first_run(&context), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 4 tests across 1 worker
    ────────────
         Summary [TIME] 4 tests run: 4 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn requested_worker_count_is_never_changed() {
    let context = TestContext::with_file(
        "test_slow.py",
        r"
import time

def test_1(): time.sleep(0.2)
def test_2(): time.sleep(0.2)
def test_3(): time.sleep(0.2)
def test_4(): time.sleep(0.2)
",
    );

    assert_cmd_snapshot!(first_run(&context).arg("--num-workers=2"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 4 tests across 2 workers
    ────────────
         Summary [TIME] 4 tests run: 4 passed, 0 skipped

    ----- stderr -----
    ");
}

/// Tests that must stay together or are generated in rounds still run exactly once.
#[test]
fn shared_scopes_run_every_test_once() {
    let unittest = r"
import time
import unittest

starts = 0

def setUpModule():
    global starts
    starts += 1

class TestShared(unittest.TestCase):
    @classmethod
    def setUpClass(cls): time.sleep(0.05)
    def test_1(self): time.sleep(0.2); self.assertEqual(starts, 1)
    def test_2(self): time.sleep(0.2); self.assertEqual(starts, 1)
    def test_3(self): time.sleep(0.2); self.assertEqual(starts, 1)
";
    let interleaved = r"
import time

import karva

@karva.fixture(scope='module', params=['a', 'b'])
def shared(request): return request.param

@karva.tags.parametrize('value', [1, 2, 3])
def test_cases(shared, value): time.sleep(0.1)

def test_plain(shared): time.sleep(0.1)
";
    let context = TestContext::with_files([
        ("test_a.py", interleaved),
        ("test_b.py", unittest),
        ("test_c.py", interleaved),
        ("test_d.py", unittest),
        ("test_e.py", interleaved),
        ("test_f.py", unittest),
    ]);

    assert_cmd_snapshot!(first_run(&context), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 15 tests across 1 worker
          Adding 3 workers
    ────────────
         Summary [TIME] 33 tests run: 33 passed, 0 skipped

    ----- stderr -----
    ");
}

/// Errors found while importing are reported by one worker only.
#[test]
fn import_problems_are_reported_once() {
    let slow = r"
import time

def test_1(): time.sleep(0.4)
def test_2(): time.sleep(0.4)
def test_3(): time.sleep(0.4)
def test_4(): time.sleep(0.4)
";
    let context = TestContext::with_files([
        ("test_a.py", slow),
        ("test_b.py", slow),
        (
            "test_broken.py",
            "import missing_module\ndef test_never(): pass\n",
        ),
        (
            "test_skipped.py",
            "import karva\nkarva.skip('not here')\ndef test_never(): pass\n",
        ),
    ]);

    assert_cmd_snapshot!(first_run(&context), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 10 tests across 1 worker
          Adding 3 workers

    diagnostics:

    error[failed-to-import-module]: Failed to import python module `test_broken`: No module named 'missing_module'

    ────────────
         Summary [TIME] 9 tests run: 8 passed, 1 skipped

    ----- stderr -----
    ");
}

/// The replacement for a crashed worker can also add workers.
#[rstest]
fn crashed_first_worker_is_replaced(#[values("test_a.py", "test_z.py")] crashing: &str) {
    let slow = r"
import time

def test_1(): time.sleep(0.4)
def test_2(): time.sleep(0.4)
def test_3(): time.sleep(0.4)
def test_4(): time.sleep(0.4)
";
    let context = TestContext::with_files([
        (crashing, "import os\ndef test_crash(): os._exit(7)\n"),
        ("test_m.py", slow),
        ("test_n.py", slow),
        ("test_o.py", slow),
    ]);

    let output = first_run(&context).output().expect("run karva");
    let stdout = String::from_utf8_lossy(&output.stdout);

    allow_duplicates! {
        insta::assert_snapshot!(
            stdout.lines().filter(|line| line.contains("Adding") || line.contains("Summary")).collect::<Vec<_>>().join("\n"),
            @"
         Adding 3 workers
        Summary [TIME] 13 tests run: 12 passed, 1 error, 0 skipped
        "
        );
    }
}
