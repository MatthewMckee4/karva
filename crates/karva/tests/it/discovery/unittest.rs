//! End-to-end unittest discovery and worker lifecycle.

use insta_cmd::assert_cmd_snapshot;
use serde_json::Value;

use crate::common::TestContext;

#[test]
fn mixed_suite() {
    let context = TestContext::with_file(
        "test_cases.py",
        r#"
import unittest as ut
from unittest import TestCase as Case

events = []

def setUpModule():
    events.append("module")
    ut.addModuleCleanup(events.append, "done")

def tearDownModule():
    assert events[-1] == "ordinary"

class Base(Case):
    __test__ = False
    def testInherited(self):
        self.assertEqual(self._testMethodName, "testInherited")
        self.assertEqual(self.value, 42)

class Arithmetic(Base):
    __test__ = True
    @classmethod
    def setUpClass(cls):
        events.append("class")
        cls.addClassCleanup(events.append, "class cleanup")

    @classmethod
    def tearDownClass(cls):
        events.append("class teardown")

    def setUp(self):
        self.assertFalse(hasattr(self, "value"))
        self.value = 42
        self.addCleanup(events.append, "cleanup")

    def tearDown(self):
        events.append("teardown")

    def test_body(self):
        self.assertEqual(self.value, 42)

class Visibility:
    def __get__(self, obj, owner):
        return not owner.__name__.startswith("_")

class _Hidden(ut.TestCase):
    __test__ = Visibility()
    def test_hidden(self):
        self.fail("computed __test__ should exclude this class")

class HiddenChild(Base):
    pass

class Other(ut.TestCase):
    @ut.skip("disabled")
    def test_disabled(self):
        self.fail()

    def test_runtime(self):
        self.skipTest("runtime")

    @ut.expectedFailure
    def test_expected(self):
        self.fail("expected")

@ut.skip("whole class")
class Disabled(ut.TestCase):
    @classmethod
    def setUpClass(cls):
        raise AssertionError("never")
    def test_never(self):
        self.fail()

class Helper:
    def test_ignored(self):
        assert False

def test_ordinary():
    assert events == ["module", "class", "teardown", "cleanup", "teardown", "cleanup", "class teardown", "class cleanup"]
    events.append("ordinary")
"#,
    );
    assert_cmd_snapshot!(context.command_no_parallel().arg("--result-output=results.json"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 9 tests across 1 worker
            PASS [TIME] test_cases::Arithmetic::testInherited
            PASS [TIME] test_cases::Arithmetic::test_body
            PASS [TIME] test_cases::Other::test_expected
            PASS [TIME] test_cases::test_ordinary
    ────────────
         Summary [TIME] 7 tests run: 4 passed, 3 skipped

    ----- stderr -----
    ");
    let report: Value = serde_json::from_str(&context.read_file("results.json")).expect("report");
    assert_eq!(report["stats"]["expected_failure"], 1);
    assert_eq!(report["stats"]["skipped"], 3);
    let tests = report["tests"].as_array().expect("tests");
    assert!(
        tests
            .iter()
            .any(|test| test["name"] == "Other::test_runtime" && test["skip_reason"] == "runtime")
    );
}

#[test]
fn failures_and_cleanups() {
    let context = TestContext::with_file(
        "test_cases.py",
        r#"
import unittest
events = []

class Broken(unittest.TestCase):
    def setUp(self):
        self.addCleanup(events.append, self._testMethodName)
        if self._testMethodName == "test_setup":
            raise ValueError("broken setup")

    def test_setup(self):
        self.fail("never")

    def test_body(self):
        self.fail("broken body")

    def test_subtests(self):
        for number in [1, 2]:
            with self.subTest(number=number):
                self.fail(f"broken {number}")

    @unittest.expectedFailure
    def test_unexpected(self):
        pass

    def test_cleanup(self):
        self.addCleanup(self.fail, "cleanup failed")

def test_after():
    assert events == ["test_setup", "test_body", "test_subtests", "test_unexpected", "test_cleanup"]
"#,
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @r#"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 6 tests across 1 worker
            FAIL [TIME] test_cases::Broken::test_setup
            FAIL [TIME] test_cases::Broken::test_body
            FAIL [TIME] test_cases::Broken::test_subtests
            FAIL [TIME] test_cases::Broken::test_unexpected
            FAIL [TIME] test_cases::Broken::test_cleanup
            PASS [TIME] test_cases::test_after

    failures:

    test_cases::Broken::test_body:

    error[test-failure]: Test `Broken::test_body` failed
      --> test_cases.py:14:9
       |
    14 |     def test_body(self):
       |         ^^^^^^^^^
    info: Test failed here
      --> test_cases.py:15:9
       |
    15 |         self.fail("broken body")
       |         ^^^^^^^^^^^^^^^^^^^^^^^^
    info: broken body

    test_cases::Broken::test_cleanup:

    error[test-failure]: Test `Broken::test_cleanup` failed
      --> test_cases.py:26:9
       |
    26 |     def test_cleanup(self):
       |         ^^^^^^^^^^^^
    info: cleanup failed

    test_cases::Broken::test_setup:

    error[test-failure]: Test `Broken::test_setup` failed
      --> test_cases.py:11:9
       |
    11 |     def test_setup(self):
       |         ^^^^^^^^^^
    info: Test failed here
     --> test_cases.py:9:13
      |
    9 |             raise ValueError("broken setup")
      |             ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: broken setup

    test_cases::Broken::test_subtests:

    error[test-failure]: Test `Broken::test_subtests` failed
      --> test_cases.py:17:9
       |
    17 |     def test_subtests(self):
       |         ^^^^^^^^^^^^^
    info: test_subtests (test_cases.Broken.test_subtests) (number=1): AssertionError: broken 1
          test_subtests (test_cases.Broken.test_subtests) (number=2): AssertionError: broken 2

    test_cases::Broken::test_unexpected:

    error[test-failure]: Test `Broken::test_unexpected` failed
      --> test_cases.py:23:9
       |
    23 |     def test_unexpected(self):
       |         ^^^^^^^^^^^^^^^
    info: unexpected success for unittest.expectedFailure

    ────────────
         Summary [TIME] 6 tests run: 1 passed, 5 failed, 0 skipped

    ----- stderr -----
    "#);
}

#[test]
fn shared_setup_errors_and_skips() {
    let context = TestContext::with_file(
        "test_cases.py",
        r#"
from unittest import TestCase, SkipTest
events = []

class Broken(TestCase):
    @classmethod
    def setUpClass(cls):
        cls.addClassCleanup(events.append, "cleanup")
        raise RuntimeError("class setup failed")

    def test_one(self):
        self.fail("never")

    def test_two(self):
        self.fail("never")

class Skipped(TestCase):
    @classmethod
    def setUpClass(cls):
        raise SkipTest("unavailable")

    def test_skip(self):
        self.fail("never")

def test_cleanup():
    assert events == ["cleanup"]
"#,
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 4 tests across 1 worker
           ERROR [TIME] test_cases::Broken::test_one
           ERROR [TIME] test_cases::Broken::test_two
            PASS [TIME] test_cases::test_cleanup

    failures:

    test_cases::Broken::test_one:
    test_cases::Broken::test_two:

    error[unittest-lifecycle]: unittest setup failed for `<temp_dir>/test_cases.py::Broken`: RuntimeError: class setup failed

    ────────────
         Summary [TIME] 4 tests run: 1 passed, 2 errors, 1 skipped

    ----- stderr -----
    ");
}

#[test]
fn qualified_isolated_async_cases() {
    let context = TestContext::with_files([
        ("cases/__init__.py", ""),
        (
            "cases/helpers.py",
            r"
from functools import wraps
from unittest import IsolatedAsyncioTestCase

def async_wrapper(method):
    @wraps(method)
    async def wrapped(self):
        await method(self)
    return wrapped

class Base(IsolatedAsyncioTestCase):
    @async_wrapper
    async def asyncSetUp(self):
        self.ready = True
",
        ),
        (
            "cases/test_async.py",
            r"
from . import helpers
class AsyncCases(helpers.Base):
    async def test_pass(self):
        self.assertTrue(self.ready)
    async def test_fail(self):
        self.fail('async failure')
",
        ),
    ]);
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] cases.test_async::AsyncCases::test_pass
            FAIL [TIME] cases.test_async::AsyncCases::test_fail

    failures:

    cases.test_async::AsyncCases::test_fail:

    error[test-failure]: Test `AsyncCases::test_fail` failed
     --> cases/test_async.py:6:15
      |
    6 |     async def test_fail(self):
      |               ^^^^^^^^^
    info: Test failed here
     --> cases/test_async.py:7:9
      |
    7 |         self.fail('async failure')
      |         ^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: async failure

    ────────────
         Summary [TIME] 2 tests run: 1 passed, 1 failed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn unsupported_protocols() {
    let context = TestContext::with_file(
        "test_cases.py",
        r"
import unittest
from functools import wraps

def sync_wrapper(method):
    @wraps(method)
    def wrapped(self):
        return method(self)
    return wrapped

class Wrapped(unittest.IsolatedAsyncioTestCase):
    @sync_wrapper
    async def test_wrapped(self):
        self.fail('must not silently pass')

class Async(unittest.TestCase):
    async def test_async(self):
        self.fail()

class Custom(unittest.TestCase):
    def run(self, result):
        pass
    def test_never(self):
        self.fail()

class Isolated(unittest.IsolatedAsyncioTestCase):
    async def setUp(self):
        self.fail()
    async def test_never(self):
        self.fail()
",
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 4 tests across 1 worker
    diagnostics:

    error[failed-to-import-module]: Failed to import python module `test_cases`: synchronous wrapper around async unittest method: Wrapped.test_wrapped

    error[failed-to-import-module]: Failed to import python module `test_cases`: unsupported async or generator unittest method: Async.test_async

    error[failed-to-import-module]: Failed to import python module `test_cases`: unsupported async or generator unittest method: Isolated.setUp

    error[failed-to-import-module]: Failed to import python module `test_cases`: unsupported unittest override: Custom.run

    ────────────
         Summary [TIME] 0 tests run: 0 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn worker_affinity_and_module_cleanup() {
    let context = TestContext::with_files([
        ("support.py", "from unittest import TestCase"),
        (
            "test_affinity.py",
            r#"
from pathlib import Path
import unittest
from support import TestCase as Case

def setUpModule():
    Path("module").touch(exist_ok=False)
    unittest.addModuleCleanup(Path("done").touch)

def tearDownModule():
    assert Path("class_done").exists()

class Counter(Case):
    @classmethod
    def setUpClass(cls):
        Path("class").touch(exist_ok=False)
        cls.addClassCleanup(Path("class_done").touch)

    def test_one(self):
        self.assertTrue(Path("module").exists())

    def test_two(self):
        self.assertTrue(Path("class").exists())

def test_native():
    assert Path("module").exists()
"#,
        ),
    ]);
    assert_cmd_snapshot!(context.command().args(["--num-workers=2", "--status-level=none"]), @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 3 tests run: 3 passed, 0 skipped

    ----- stderr -----
    ");
    assert_eq!(context.read_file("done"), "");
}

#[test]
fn teardown_errors_are_fatal() {
    let context = TestContext::with_file(
        "test_cases.py",
        r#"
import unittest

def tearDownModule():
    raise RuntimeError("module teardown")

class Broken(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.addClassCleanup(cls.broken)
    @classmethod
    def broken(cls):
        raise RuntimeError("class cleanup")

    def test_ok(self):
        pass
"#,
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_cases::Broken::test_ok

    diagnostics:

    error[unittest-lifecycle]: unittest teardown failed for `<temp_dir>/test_cases.py::Broken`: RuntimeError: class cleanup

    error[unittest-lifecycle]: unittest teardown failed for `<temp_dir>/test_cases.py`: RuntimeError: module teardown

    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn module_skip_cleans_up_and_blocks_mixed_tests() {
    let context = TestContext::with_file(
        "test_skip.py",
        r#"
import unittest
from pathlib import Path

def setUpModule():
    unittest.addModuleCleanup(Path("clean").touch)
    raise unittest.SkipTest("module unavailable")

def tearDownModule():
    raise AssertionError("never")

class Disabled(unittest.TestCase):
    def test_case(self):
        self.fail("never")

def test_native():
    assert False
"#,
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
    ────────────
         Summary [TIME] 2 tests run: 0 passed, 2 skipped

    ----- stderr -----
    ");
    assert_eq!(context.read_file("clean"), "");
}

#[test]
fn shuffled_module_stays_in_one_worker() {
    let context = TestContext::with_file(
        "test_shuffle.py",
        r#"
from pathlib import Path
import unittest

class Counter(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        Path("once").touch(exist_ok=False)

    def test_a(self): pass
    def test_b(self): pass
    def test_c(self): pass
    def test_d(self): pass
"#,
    );
    assert_cmd_snapshot!(context.command().args(["--num-workers=2", "--shuffle", "--random-seed=42", "--status-level=none"]), @"
    success: true
    exit_code: 0
    ----- stdout -----
    Random seed: [SEED]
    ────────────
         Summary [TIME] 4 tests run: 4 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn generated_subclasses() {
    let context = TestContext::with_files([
        (
            "helpers.py",
            r#"
import unittest

class Template(unittest.TestCase):
    __test__ = False

    @classmethod
    def make(cls, value):
        bases = (cls,) if value else (object,)
        return type("Generated", bases, dict(__test__=True, value=value))

    @classmethod
    def setUpClass(cls):
        cls.ready = cls.value

    def setUp(self):
        self.assertEqual(self.ready, self.value)

    def testValue(self):
        self.assertEqual(self.value, 1)

"#,
        ),
        (
            "test_cases.py",
            r"
from helpers import Template

class Backend(Template):
    pass

working = Backend.make(1)
broken = Backend.make(2)
TestUnrelated = Backend.make(0)
",
        ),
    ]);
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 4 tests across 1 worker
            PASS [TIME] test_cases::working::testValue
            FAIL [TIME] test_cases::broken::testValue

    failures:

    test_cases::broken::testValue:

    error[test-failure]: Test `broken::testValue` failed
      --> helpers.py:19:9
       |
    19 |     def testValue(self):
       |         ^^^^^^^^^
    info: Test failed here
      --> helpers.py:20:9
       |
    20 |         self.assertEqual(self.value, 1)
       |         ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: 2 != 1

    ────────────
         Summary [TIME] 2 tests run: 1 passed, 1 failed, 0 skipped

    ----- stderr -----
    ");
    assert_cmd_snapshot!(context.command_no_parallel().arg("test_cases.py::working::testValue"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_cases::working::testValue
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}
