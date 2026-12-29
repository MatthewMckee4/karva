use indoc::indoc;
use insta_cmd::assert_cmd_snapshot;
use karva_static::EnvVars;

use crate::common::TestContext;

#[test]
fn test_single_file() {
    let context = TestContext::with_files([
        (
            "test_file1.py",
            r"
def test_1(): pass
def test_2(): pass",
        ),
        (
            "test_file2.py",
            r"
def test_3(): pass
def test_4(): pass",
        ),
    ]);

    assert_cmd_snapshot!(context.command_no_parallel().arg("test_file1.py"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test_file1::test_1
            PASS [TIME] test_file1::test_2
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_empty_file() {
    let context = TestContext::with_file("test.py", "");

    assert_cmd_snapshot!(context.command(), @"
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
fn test_empty_directory() {
    let context = TestContext::new();

    assert_cmd_snapshot!(context.command(), @"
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
fn test_single_function() {
    let context = TestContext::with_file(
        "test.py",
        r"
            def test_1(): pass
            def test_2(): pass",
    );

    assert_cmd_snapshot!(context.command().arg("test.py::test_1"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_1
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_single_function_shadowed_by_file() {
    let context = TestContext::with_file(
        "test.py",
        r"
def test_1(): pass
def test_2(): pass",
    );

    assert_cmd_snapshot!(context.command_no_parallel().args(["test.py::test_1", "test.py"]), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test::test_1
            PASS [TIME] test::test_2
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_single_function_shadowed_by_directory() {
    let context = TestContext::with_file(
        "test.py",
        r"
def test_1(): pass
def test_2(): pass",
    );

    assert_cmd_snapshot!(context.command_no_parallel().args(["test.py::test_1", "."]), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test::test_1
            PASS [TIME] test::test_2
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_interleaved_function_selectors_across_files() {
    let context = TestContext::with_files([
        (
            "test_one.py",
            "def test_a(): pass\ndef test_b(): assert False\ndef test_c(): pass\n",
        ),
        ("test_two.py", "def test_a(): pass\ndef test_b(): pass\n"),
    ]);

    assert_cmd_snapshot!(context.command_no_parallel().args([
        "test_two.py::test_b",
        "test_one.py::test_b",
        "test_two.py::test_missing",
        "./test_one.py::test_a",
        "test_one.py::test_b",
    ]), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 3 tests across 1 worker
            PASS [TIME] test_one::test_a
            FAIL [TIME] test_one::test_b
            PASS [TIME] test_two::test_b

    failures:

    test_one::test_b:

    error[test-failure]: Test `test_b` failed
     --> test_one.py:2:5
      |
    2 | def test_b(): assert False
      |     ^^^^^^
    info: Test failed here
     --> test_one.py:2:1
      |
    2 | def test_b(): assert False
      | ^^^^^^^^^^^^^^^^^^^^^^^^^^

    ────────────
         Summary [TIME] 3 tests run: 2 passed, 1 failed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_whole_file_keeps_explicitly_selected_unprefixed_function() {
    let context = TestContext::with_file(
        "test.py",
        "def check_a(): pass\ndef check_b(): pass\ndef test_1(): pass\n",
    );

    assert_cmd_snapshot!(context.command_no_parallel().args([
        "test.py::check_a",
        "test.py",
        "test.py::check_b",
    ]), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 3 tests across 1 worker
            PASS [TIME] test::check_a
            PASS [TIME] test::check_b
            PASS [TIME] test::test_1
    ────────────
         Summary [TIME] 3 tests run: 3 passed, 0 skipped

    ----- stderr -----
    ");
}

#[cfg(unix)]
#[test]
fn test_unreadable_file_with_several_selectors_reports_first_path_once() {
    let context = TestContext::with_files([
        ("test_first.py", "def test_1(): pass\n"),
        ("test_ok.py", "def test_1(): pass\n"),
        ("test_second.py", "def test_1(): pass\n"),
    ]);
    for path in ["test_first.py", "test_second.py"] {
        std::fs::write(context.root().join(path), b"\xff\n").expect("write invalid UTF-8");
    }

    assert_cmd_snapshot!(context.command_no_parallel().args([
        "test_ok.py::test_1",
        "test_second.py::test_1",
        "test_first.py::test_1",
        "test_second.py::test_2",
    ]), @"
    success: false
    exit_code: 2
    ----- stdout -----

    ----- stderr -----
    karva failed
      Cause: failed to read Python source file `<temp_dir>/test_second.py`: failed to read from file `<temp_dir>/test_second.py`: stream did not contain valid UTF-8
      Cause: failed to read from file `<temp_dir>/test_second.py`: stream did not contain valid UTF-8
    ");
}

#[test]
fn test_no_tests_found() {
    let context = TestContext::with_file("test_no_tests.py", r"");

    assert_cmd_snapshot!(context.command(), @"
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
fn test_one_test_passes() {
    let context = TestContext::with_file(
        "test_pass.py",
        r"
        def test_pass():
            assert True
        ",
    );

    assert_cmd_snapshot!(context.command(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_pass::test_pass
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_one_test_fail() {
    let context = TestContext::with_file(
        "test_fail.py",
        r"
        def test_fail():
            assert False
    ",
    );

    assert_cmd_snapshot!(context.command(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
            FAIL [TIME] test_fail::test_fail

    failures:

    test_fail::test_fail:

    error[test-failure]: Test `test_fail` failed
     --> test_fail.py:2:5
      |
    2 | def test_fail():
      |     ^^^^^^^^^
    info: Test failed here
     --> test_fail.py:3:5
      |
    3 |     assert False
      |     ^^^^^^^^^^^^

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 failed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_non_none_returns_fail() {
    let context = TestContext::with_file(
        "test_return.py",
        r#"
import functools
import karva

class LargeRepr:
    def __repr__(self):
        return "value-" + ("x" * 80)

def passthrough(func):
    @functools.wraps(func)
    def wrapper():
        return func()
    return wrapper

def test_explicit_none():
    return None

def test_returned_true():
    return True

def test_returned_false():
    return False

def test_returned_object():
    return LargeRepr()

async def test_returned_async_value():
    return True

@karva.tags.parametrize("value", [1, 2])
def test_returned_parametrized(value):
    return value

@passthrough
def test_returned_decorated():
    return "decorated"
"#,
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 7 tests across 1 worker
            PASS [TIME] test_return::test_explicit_none
            FAIL [TIME] test_return::test_returned_true
            FAIL [TIME] test_return::test_returned_false
            FAIL [TIME] test_return::test_returned_object
            FAIL [TIME] test_return::test_returned_async_value
            FAIL [TIME] test_return::test_returned_parametrized(value=1)
            FAIL [TIME] test_return::test_returned_parametrized(value=2)
            FAIL [TIME] test_return::test_returned_decorated

    failures:

    test_return::test_returned_async_value:

    error[test-returned-value]: Test `test_returned_async_value` returned `True`
      --> test_return.py:27:11
       |
    27 | async def test_returned_async_value():
       |           ^^^^^^^^^^^^^^^^^^^^^^^^^
    info: Test functions must return None. Did you mean to use `assert`?

    test_return::test_returned_decorated:

    error[test-returned-value]: Test `test_returned_decorated` returned `'decorated'`
      --> test_return.py:35:5
       |
    35 | def test_returned_decorated():
       |     ^^^^^^^^^^^^^^^^^^^^^^^
    info: Test functions must return None. Did you mean to use `assert`?

    test_return::test_returned_false:

    error[test-returned-value]: Test `test_returned_false` returned `False`
      --> test_return.py:21:5
       |
    21 | def test_returned_false():
       |     ^^^^^^^^^^^^^^^^^^^
    info: Test functions must return None. Did you mean to use `assert`?

    test_return::test_returned_object:

    error[test-returned-value]: Test `test_returned_object` returned `value-xxxxxxxxxxxxxxxxxxxxx...`
      --> test_return.py:24:5
       |
    24 | def test_returned_object():
       |     ^^^^^^^^^^^^^^^^^^^^
    info: Test functions must return None. Did you mean to use `assert`?

    test_return::test_returned_parametrized(value=1):

    error[test-returned-value]: Test `test_returned_parametrized` returned `1`
      --> test_return.py:31:5
       |
    31 | def test_returned_parametrized(value):
       |     ^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: Test functions must return None. Did you mean to use `assert`?

    test_return::test_returned_parametrized(value=2):

    error[test-returned-value]: Test `test_returned_parametrized` returned `2`
      --> test_return.py:31:5
       |
    31 | def test_returned_parametrized(value):
       |     ^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: Test functions must return None. Did you mean to use `assert`?

    test_return::test_returned_true:

    error[test-returned-value]: Test `test_returned_true` returned `True`
      --> test_return.py:18:5
       |
    18 | def test_returned_true():
       |     ^^^^^^^^^^^^^^^^^^
    info: Test functions must return None. Did you mean to use `assert`?

    ────────────
         Summary [TIME] 8 tests run: 1 passed, 7 failed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_returned_value_retries() {
    let context = TestContext::with_file(
        "test_return.py",
        r"
def test_returned_value():
    return True
",
    );

    assert_cmd_snapshot!(context.command_no_parallel().arg("--retry=1"), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
      TRY 1 FAIL [TIME] test_return::test_returned_value
      TRY 2 FAIL [TIME] test_return::test_returned_value

    failures:

    test_return::test_returned_value:

    error[test-returned-value]: Test `test_returned_value` returned `True`
     --> test_return.py:2:5
      |
    2 | def test_returned_value():
      |     ^^^^^^^^^^^^^^^^^^^
    info: Test functions must return None. Did you mean to use `assert`?

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 failed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_failure_diagnostic_uses_discovered_source_after_file_is_deleted() {
    let context = TestContext::with_file(
        "test_deleted_source.py",
        r"
        from pathlib import Path

        def test_failure_after_source_deleted():
            Path(__file__).unlink()
            assert False
    ",
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
            FAIL [TIME] test_deleted_source::test_failure_after_source_deleted

    failures:

    test_deleted_source::test_failure_after_source_deleted:

    error[test-failure]: Test `test_failure_after_source_deleted` failed
     --> test_deleted_source.py:4:5
      |
    4 | def test_failure_after_source_deleted():
      |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: Test failed here
     --> test_deleted_source.py:6:5
      |
    6 |     assert False
      |     ^^^^^^^^^^^^

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 failed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_fail_concise_output() {
    let context = TestContext::with_file(
        "test_fail.py",
        r"
        import karva

        @karva.fixture
        def fixture_1():
            yield 1
            raise ValueError('Teardown error')

        def test_1(fixture_1):
            assert fixture == 2

        @karva.fixture
        def fixture_2():
            raise ValueError('fixture error')

        def test_2(fixture_2):
            assert False

        def test_3():
            assert False
    ",
    );

    assert_cmd_snapshot!(context.command_no_parallel().arg("--output-format").arg("concise"), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 3 tests across 1 worker
            FAIL [TIME] test_fail::test_1(fixture_1=1)
           ERROR [TIME] test_fail::test_2
            FAIL [TIME] test_fail::test_3

    failures:

    test_fail::test_1(fixture_1=1):

    test_fail.py:9:5: error[test-failure] Test `test_1` failed

    test_fail.py:5:5: error[invalid-fixture-finalizer] Discovered an invalid fixture finalizer `fixture_1`

    test_fail::test_2 (requires fixture `fixture_2`):

    test_fail.py:13:5: error[fixture-failure] Fixture `fixture_2` failed

    test_fail::test_3:

    test_fail.py:19:5: error[test-failure] Test `test_3` failed

    ────────────
         Summary [TIME] 3 tests run: 0 passed, 2 failed, 1 error, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_two_test_fails() {
    let context = TestContext::with_file(
        "tests/test_fail.py",
        r"
        def test_fail():
            assert False

        def test_fail2():
            assert False, 'Test failed'
    ",
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 2 tests across 1 worker
            FAIL [TIME] tests.test_fail::test_fail
            FAIL [TIME] tests.test_fail::test_fail2

    failures:

    tests.test_fail::test_fail:

    error[test-failure]: Test `test_fail` failed
     --> tests/test_fail.py:2:5
      |
    2 | def test_fail():
      |     ^^^^^^^^^
    info: Test failed here
     --> tests/test_fail.py:3:5
      |
    3 |     assert False
      |     ^^^^^^^^^^^^

    tests.test_fail::test_fail2:

    error[test-failure]: Test `test_fail2` failed
     --> tests/test_fail.py:5:5
      |
    5 | def test_fail2():
      |     ^^^^^^^^^^
    info: Test failed here
     --> tests/test_fail.py:6:5
      |
    6 |     assert False, 'Test failed'
      |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: Test failed

    ────────────
         Summary [TIME] 2 tests run: 0 passed, 2 failed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_file_importing_another_file() {
    let context = TestContext::with_files([
        (
            "helper.py",
            r"
            def validate_data(data):
                if not data:
                    assert False, 'Data validation failed'
                return True
        ",
        ),
        (
            "test_cross_file.py",
            r"
            from helper import validate_data

            def test_with_helper():
                validate_data([])
        ",
        ),
    ]);

    assert_cmd_snapshot!(context.command(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
            FAIL [TIME] test_cross_file::test_with_helper

    failures:

    test_cross_file::test_with_helper:

    error[test-failure]: Test `test_with_helper` failed
     --> test_cross_file.py:4:5
      |
    4 | def test_with_helper():
      |     ^^^^^^^^^^^^^^^^
    info: Test failed here
     --> helper.py:4:9
      |
    4 |         assert False, 'Data validation failed'
      |         ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: Data validation failed

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 failed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_stdout() {
    let context = TestContext::with_file(
        "test_std_out_redirected.py",
        r"
        def test_std_out_redirected():
            print('Hello, world!')
        ",
    );

    assert_cmd_snapshot!(context.command_no_parallel().arg("-s"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
    Hello, world!
            PASS [TIME] test_std_out_redirected::test_std_out_redirected
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");

    assert_cmd_snapshot!(context.command().arg("-s"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
    Hello, world!
            PASS [TIME] test_std_out_redirected::test_std_out_redirected
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");

    assert_cmd_snapshot!(context.command(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_std_out_redirected::test_std_out_redirected
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_failed_output_is_captured() {
    let context = TestContext::with_file(
        "test_failed_output.py",
        r"
        import sys

        def test_pass_with_output():
            print('hidden pass output')

        def test_fail_with_output():
            print('stdout from failure')
            print('stderr from failure', file=sys.stderr)
            assert False
        ",
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test_failed_output::test_pass_with_output
            FAIL [TIME] test_failed_output::test_fail_with_output

    failures:

    test_failed_output::test_fail_with_output:

    error[test-failure]: Test `test_fail_with_output` failed
     --> test_failed_output.py:7:5
      |
    7 | def test_fail_with_output():
      |     ^^^^^^^^^^^^^^^^^^^^^
    info: Test failed here
      --> test_failed_output.py:10:5
       |
    10 |     assert False
       |     ^^^^^^^^^^^^

    captured stdout:
    stdout from failure
    captured stderr:
    stderr from failure

    ────────────
         Summary [TIME] 2 tests run: 1 passed, 1 failed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_captured_output_exposes_binary_buffers() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import os
import sys

def test_buffers():
    for stream in (sys.stdout, sys.stderr):
        stream.write("é")
        binary = stream.buffer
        assert binary.write(b" bytes") == 6
        assert stream.getvalue() == "é bytes"
        assert binary is stream.buffer
        assert binary.fileno() == stream.fileno()
        os.write(stream.fileno(), b" fd")
        assert stream.getvalue() == "é bytes fd"

def test_failure():
    sys.stdout.buffer.write(b"binary stdout\n")
    print("text stdout")
    sys.stderr.buffer.write(b"binary stderr\xff\n")
    assert False
        "#,
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test::test_buffers
            FAIL [TIME] test::test_failure

    failures:

    test::test_failure:

    error[test-failure]: Test `test_failure` failed
      --> test.py:16:5
       |
    16 | def test_failure():
       |     ^^^^^^^^^^^^
    info: Test failed here
      --> test.py:20:5
       |
    20 |     assert False
       |     ^^^^^^^^^^^^

    captured stdout:
    binary stdout
    text stdout
    captured stderr:
    binary stderr�

    ────────────
         Summary [TIME] 2 tests run: 1 passed, 1 failed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_captured_output_exposes_file_descriptors() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import faulthandler
import os
import subprocess
import sys

import karva

def write_output():
    print("before stdout")
    print("before stderr", file=sys.stderr)
    faulthandler.dump_traceback_later(30)
    faulthandler.cancel_dump_traceback_later()
    os.write(sys.stdout.fileno(), b"descriptor stdout\n")
    with subprocess.Popen(
        [sys.executable, "-c",
         "import sys; sys.stdin.buffer.read(); print('child stdout'); sys.stderr.buffer.write(b'child stderr\\n')"],
        stdin=subprocess.PIPE,
        stdout=sys.stdout,
        stderr=sys.stderr,
    ) as child:
        # A snapshot taken while the child owns the descriptor must leave its offset alone.
        writer = sys.stderr.buffer
        seek = writer.seek

        def write_at_rewound_offset(*args):
            position = seek(*args)
            child.communicate()
            return position

        writer.seek = write_at_rewound_offset
        try:
            assert sys.stderr.getvalue() == "before stderr\n"
        finally:
            writer.seek = seek
        child.communicate()
        assert child.returncode == 0
    print("after stdout")
    print("after stderr", file=sys.stderr)

@karva.tags.timeout(60)
def test_timed():
    sys.stdout.write("éx")
    sys.stdout.seek(1)
    sys.stdout.write("y")
    assert sys.stdout.getvalue() == "éy"
    sys.stdout.seek(0)
    sys.stdout.truncate()
    write_output()

def test_failure():
    write_output()
    assert False
        "#,
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test::test_timed
            FAIL [TIME] test::test_failure

    failures:

    test::test_failure:

    error[test-failure]: Test `test_failure` failed
      --> test.py:51:5
       |
    51 | def test_failure():
       |     ^^^^^^^^^^^^
    info: Test failed here
      --> test.py:53:5
       |
    53 |     assert False
       |     ^^^^^^^^^^^^

    captured stdout:
    before stdout
    descriptor stdout
    child stdout
    after stdout
    captured stderr:
    before stderr
    child stderr
    after stderr

    ────────────
         Summary [TIME] 2 tests run: 1 passed, 1 failed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_multiple_fixtures_not_found() {
    let context = TestContext::with_file(
        "test_multiple_fixtures_not_found.py",
        "def test_multiple_fixtures_not_found(a, b, c): ...",
    );

    assert_cmd_snapshot!(context.command(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test_multiple_fixtures_not_found::test_multiple_fixtures_not_found

    failures:

    test_multiple_fixtures_not_found::test_multiple_fixtures_not_found:

    error[missing-fixtures]: Test `test_multiple_fixtures_not_found` has missing fixtures
     --> test_multiple_fixtures_not_found.py:1:5
      |
    1 | def test_multiple_fixtures_not_found(a, b, c): ...
      |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: Missing fixtures: `a`, `b`, `c`

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_text_file_in_directory() {
    let context = TestContext::with_files([
        ("test_sample.py", "def test_sample(): assert True"),
        ("random.txt", "pass"),
    ]);

    assert_cmd_snapshot!(context.command(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_sample::test_sample
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_text_file() {
    let context = TestContext::with_file("random.txt", "pass");

    assert_cmd_snapshot!(
        context.command().args(["random.txt"]),
        @"
    success: false
    exit_code: 2
    ----- stdout -----

    ----- stderr -----
    karva failed
      Cause: path `<temp_dir>/random.txt` has a wrong file extension
    ");
}

#[test]
fn test_fixture_generator_two_yields_passing_test() {
    let context = TestContext::with_file(
        "test.py",
        r"
            import karva

            @karva.fixture
            def fixture_generator():
                yield 1
                yield 2

            def test_fixture_generator(fixture_generator):
                assert fixture_generator == 1
",
    );

    assert_cmd_snapshot!(context.command(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test::test_fixture_generator(fixture_generator=1)

    failures:

    test::test_fixture_generator(fixture_generator=1):

    error[invalid-fixture-finalizer]: Discovered an invalid fixture finalizer `fixture_generator`
     --> test.py:5:5
      |
    5 | def fixture_generator():
      |     ^^^^^^^^^^^^^^^^^
    info: Fixture had more than one yield statement

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_fixture_generator_two_yields_failing_test() {
    let context = TestContext::with_file(
        "test.py",
        r"
            import karva

            @karva.fixture
            def fixture_generator():
                yield 1
                yield 2

            def test_fixture_generator(fixture_generator):
                assert fixture_generator == 2
",
    );

    assert_cmd_snapshot!(context.command(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
            FAIL [TIME] test::test_fixture_generator(fixture_generator=1)

    failures:

    test::test_fixture_generator(fixture_generator=1):

    error[test-failure]: Test `test_fixture_generator` failed
     --> test.py:9:5
      |
    9 | def test_fixture_generator(fixture_generator):
      |     ^^^^^^^^^^^^^^^^^^^^^^
    info: Test ran with arguments:
    info:   `fixture_generator`: `1`
    info: Test failed here
      --> test.py:10:5
       |
    10 |     assert fixture_generator == 2
       |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: Evaluated values:
      fixture_generator = 1

    error[invalid-fixture-finalizer]: Discovered an invalid fixture finalizer `fixture_generator`
     --> test.py:5:5
      |
    5 | def fixture_generator():
      |     ^^^^^^^^^^^^^^^^^
    info: Fixture had more than one yield statement

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 failed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_fixture_generator_fail_in_teardown() {
    let context = TestContext::with_file(
        "test.py",
        r#"
        import karva

        @karva.fixture
        def fixture_generator():
            yield 1
            raise ValueError("fixture error")

        def test_fixture_generator(fixture_generator):
            assert fixture_generator == 1
"#,
    );

    assert_cmd_snapshot!(context.command(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test::test_fixture_generator(fixture_generator=1)

    failures:

    test::test_fixture_generator(fixture_generator=1):

    error[invalid-fixture-finalizer]: Discovered an invalid fixture finalizer `fixture_generator`
     --> test.py:5:5
      |
    5 | def fixture_generator():
      |     ^^^^^^^^^^^^^^^^^
    info: Failed to reset fixture: fixture error

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_fixture_generator_setup_failure_reports_arguments() {
    let context = TestContext::with_file(
        "test.py",
        r#"
        import karva

        @karva.fixture
        def dependency():
            return "prepared"

        @karva.fixture
        def broken_generator(dependency):
            raise RuntimeError("setup failed")
            yield

        def test_blocked(broken_generator):
            raise AssertionError("test body ran")
"#,
    );

    assert_cmd_snapshot!(context.command(), @r#"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test::test_blocked

    failures:

    test::test_blocked (requires fixture `broken_generator`):

    error[fixture-failure]: Fixture `broken_generator` failed
     --> test.py:9:5
      |
    9 | def broken_generator(dependency):
      |     ^^^^^^^^^^^^^^^^
    info: Fixture ran with arguments:
    info:   `dependency`: `prepared`
    info: Fixture failed here
      --> test.py:10:5
       |
    10 |     raise RuntimeError("setup failed")
       |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: setup failed

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    "#);
}

#[test]
fn test_invalid_fixture() {
    let context = TestContext::with_file(
        "test.py",
        r#"
        import karva

        @karva.fixture(scope='ssession')
        def fixture_generator():
            raise ValueError("fixture-error")

        def test_fixture_generator(fixture_generator):
            assert fixture_generator == 1
"#,
    );

    assert_cmd_snapshot!(context.command(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test::test_fixture_generator

    failures:

    test::test_fixture_generator:

    error[missing-fixtures]: Test `test_fixture_generator` has missing fixtures
     --> test.py:8:5
      |
    8 | def test_fixture_generator(fixture_generator):
      |     ^^^^^^^^^^^^^^^^^^^^^^
    info: Missing fixtures: `fixture_generator`

    diagnostics:

    error[invalid-fixture]: Discovered an invalid fixture `fixture_generator`
     --> test.py:5:5
      |
    5 | def fixture_generator():
      |     ^^^^^^^^^^^^^^^^^
    info: Invalid fixture scope `ssession`

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_failfast() {
    let context = TestContext::with_file(
        "test_failfast.py",
        r"
        def test_first_fail():
            assert False, 'First test fails'

        def test_second():
            assert True
        ",
    );

    assert_cmd_snapshot!(context.command_no_parallel().args(["--fail-fast"]), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 2 tests across 1 worker
            FAIL [TIME] test_failfast::test_first_fail

    failures:

    test_failfast::test_first_fail:

    error[test-failure]: Test `test_first_fail` failed
     --> test_failfast.py:2:5
      |
    2 | def test_first_fail():
      |     ^^^^^^^^^^^^^^^
    info: Test failed here
     --> test_failfast.py:3:5
      |
    3 |     assert False, 'First test fails'
      |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: First test fails

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 failed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_failfast_multiple_threads() {
    let context = TestContext::with_file(
        "test_a.py",
        r"
import time
from pathlib import Path

def test_fail():
    assert False

def test_1():
    while not Path('release_padding').exists():
        time.sleep(0.01)
    assert True

def test_2():
    while not Path('release_padding').exists():
        time.sleep(0.01)
    assert True

def test_3():
    while not Path('release_padding').exists():
        time.sleep(0.01)
    assert True

def test_4():
    while not Path('release_padding').exists():
        time.sleep(0.01)
    assert True

def test_5():
    while not Path('release_padding').exists():
        time.sleep(0.01)
    assert True

def test_6():
    while not Path('release_padding').exists():
        time.sleep(0.01)
    assert True

def test_7():
    while not Path('release_padding').exists():
        time.sleep(0.01)
    assert True

def test_8():
    while not Path('release_padding').exists():
        time.sleep(0.01)
    assert True

def test_9():
    while not Path('release_padding').exists():
        time.sleep(0.01)
    assert True
    ",
    );

    // Padding tests stay in flight until fail-fast terminates their worker.
    // Receipt: the failing Windows CI attempt took 15.7 seconds including
    // environment setup; a minute is a generous tripwire for broken fail-fast.
    assert_cmd_snapshot!(context.command().arg("--run-timeout=60").arg("--fail-fast").arg("--num-workers").arg("2"), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 10 tests across 2 workers
            FAIL [TIME] test_a::test_fail

    failures:

    test_a::test_fail:

    error[test-failure]: Test `test_fail` failed
     --> test_a.py:5:5
      |
    5 | def test_fail():
      |     ^^^^^^^^^
    info: Test failed here
     --> test_a.py:6:5
      |
    6 |     assert False
      |     ^^^^^^^^^^^^

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 failed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_test_prefix() {
    let context = TestContext::with_file(
        "test_fail.py",
        r"
import karva

def test_1(): ...
def tests_1(): ...

        ",
    );

    assert_cmd_snapshot!(context.command().arg("--test-prefix").arg("tests_"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_fail::tests_1
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_unused_files_are_imported() {
    let context = TestContext::with_file(
        "test_fail.py",
        r"
def test_1():
    assert True

        ",
    );

    context.write_file("foo.py", "print('hello world')");

    assert_cmd_snapshot!(context.command().arg("-s"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_fail::test_1
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_unused_files_that_fail_are_not_imported() {
    let context = TestContext::with_file(
        "test_fail.py",
        r"
def test_1():
    assert True

        ",
    );

    context.write_file(
        "foo.py",
        "
    import sys
    sys.exit(1)",
    );

    assert_cmd_snapshot!(context.command().arg("-s"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_fail::test_1
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_fixture_argument_truncated() {
    let context = TestContext::with_file(
        "test_file.py",
        r"
import karva

@karva.fixture
def fixture_very_very_very_very_very_long_name():
    return 'fixture_very_very_very_very_very_long_name'

def test_1(fixture_very_very_very_very_very_long_name):
    assert False
        ",
    );

    assert_cmd_snapshot!(context.command(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
            FAIL [TIME] test_file::test_1(fixture_very_very_very_very...='fixture_very_very_very_ve...')

    failures:

    test_file::test_1(fixture_very_very_very_very...='fixture_very_very_very_ve...'):

    error[test-failure]: Test `test_1` failed
     --> test_file.py:8:5
      |
    8 | def test_1(fixture_very_very_very_very_very_long_name):
      |     ^^^^^^
    info: Test ran with arguments:
    info:   `fixture_very_very_very_very...`: `fixture_very_very_very_very...`
    info: Test failed here
     --> test_file.py:9:5
      |
    9 |     assert False
      |     ^^^^^^^^^^^^

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 failed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_finalizer() {
    let context = TestContext::with_file(
        "test.py",
        r"
import os

def test_setenv(monkeypatch):
    monkeypatch.setenv('TEST_VAR_5', 'test_value_5')
    assert os.environ['TEST_VAR_5'] == 'test_value_5'

def test_1():
    assert 'TEST_VAR_5' not in os.environ
        ",
    );

    assert_cmd_snapshot!(context.command_no_parallel().arg("-s"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test::test_setenv(monkeypatch)
            PASS [TIME] test::test_1
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_try_import_fixtures() {
    let context = TestContext::with_files([
        (
            "foo.py",
            r"
import karva

@karva.fixture
def x():
    return 1

@karva.fixture()
def y():
    return 1
                ",
        ),
        (
            "test_file.py",
            "
from foo import x, y
def test_1(x): pass
def test_2(y): pass
                ",
        ),
    ]);

    assert_cmd_snapshot!(context.command_no_parallel().arg("--try-import-fixtures"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test_file::test_1(x=1)
            PASS [TIME] test_file::test_2(y=1)
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_try_import_fixtures_invalid_fixtures() {
    let context = TestContext::with_files([
        (
            "foo.py",
            r"
import karva

@karva.fixture
def x():
    raise ValueError('Invalid fixture')

@karva.fixture()
def y():
    return 1
                ",
        ),
        (
            "test_file.py",
            "
from foo import x, y
def test_1(x): pass
def test_2(y): pass
                ",
        ),
    ]);

    assert_cmd_snapshot!(context.command_no_parallel().arg("--try-import-fixtures"), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 2 tests across 1 worker
           ERROR [TIME] test_file::test_1
            PASS [TIME] test_file::test_2(y=1)

    failures:

    test_file::test_1 (requires fixture `x`):

    error[fixture-failure]: Fixture `x` failed
     --> foo.py:5:5
      |
    5 | def x():
      |     ^
    info: Fixture failed here
     --> foo.py:6:5
      |
    6 |     raise ValueError('Invalid fixture')
      |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: Invalid fixture

    ────────────
         Summary [TIME] 2 tests run: 1 passed, 1 error, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_retry() {
    let context = TestContext::with_file(
        "test.py",
        r"
a = 3

def test_1():
    global a
    if a == 0:
        assert True
    else:
        a -= 1
        assert False
        ",
    );

    assert_cmd_snapshot!(context.command_no_parallel().arg("--retry").arg("5"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
      TRY 1 FAIL [TIME] test::test_1
      TRY 2 FAIL [TIME] test::test_1
      TRY 3 FAIL [TIME] test::test_1
      TRY 4 PASS [TIME] test::test_1
    ────────────
         Summary [TIME] 1 test run: 1 passed (1 flaky), 0 skipped
       FLAKY 4/6 [TIME] test::test_1

    ----- stderr -----
    ");
}

#[test]
fn test_async_retry() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import asyncio
import os

async def test_flaky():
    await asyncio.sleep(0)
    assert os.environ["KARVA_ATTEMPT"] == "2"
        "#,
    );

    assert_cmd_snapshot!(context.command_no_parallel().arg("--retry=1"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
      TRY 1 FAIL [TIME] test::test_flaky
      TRY 2 PASS [TIME] test::test_flaky
    ────────────
         Summary [TIME] 1 test run: 1 passed (1 flaky), 0 skipped
       FLAKY 2/2 [TIME] test::test_flaky

    ----- stderr -----
    ");
}

#[test]
fn test_returned_value_then_none_is_flaky() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import os

def test_flaky_return():
    if os.environ["KARVA_ATTEMPT"] == "1":
        return "not none"
        "#,
    );

    assert_cmd_snapshot!(context.command_no_parallel().arg("--retry=1"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
      TRY 1 FAIL [TIME] test::test_flaky_return
      TRY 2 PASS [TIME] test::test_flaky_return
    ────────────
         Summary [TIME] 1 test run: 1 passed (1 flaky), 0 skipped
       FLAKY 2/2 [TIME] test::test_flaky_return

    ----- stderr -----
    ");
}

#[test]
fn test_max_fail_counts_final_retry_outcome() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import os

def test_flaky():
    assert os.environ["KARVA_ATTEMPT"] == "2"

def test_after():
    pass
        "#,
    );

    assert_cmd_snapshot!(
        context
            .command_no_parallel()
            .args(["--retry=1", "--max-fail=1"]),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
      TRY 1 FAIL [TIME] test::test_flaky
      TRY 2 PASS [TIME] test::test_flaky
            PASS [TIME] test::test_after
    ────────────
         Summary [TIME] 2 tests run: 2 passed (1 flaky), 0 skipped
       FLAKY 2/2 [TIME] test::test_flaky

    ----- stderr -----
    "
    );
}

/// Runs `context` with a default limit of four workers and returns the start line.
fn start_line(context: &TestContext, arguments: &[&str]) -> String {
    let output = context
        .command()
        .env(EnvVars::KARVA_MAX_PARALLELISM, "4")
        .args(arguments)
        .output()
        .expect("run karva");

    String::from_utf8_lossy(&output.stdout)
        .lines()
        .find(|line| line.contains("Starting"))
        .map(|line| line.trim().to_owned())
        .unwrap_or_default()
}

#[test]
fn default_worker_count_drops_once_a_suite_is_known_to_be_quick() {
    let context = TestContext::with_file(
        "test_quick.py",
        r"
import karva

def test_1(): pass
def test_2(): assert False
def test_3(): pass

@karva.tags.skip
def test_4(): pass
",
    );

    assert_eq!(
        start_line(&context, &[]),
        "Starting 4 tests across 4 workers"
    );
    assert_cmd_snapshot!(
        context
            .command()
            .env(EnvVars::KARVA_MAX_PARALLELISM, "4")
            .arg("--status-level=none"),
        @"
    success: false
    exit_code: 1
    ----- stdout -----

    failures:

    test_quick::test_2:

    error[test-failure]: Test `test_2` failed
     --> test_quick.py:5:5
      |
    5 | def test_2(): assert False
      |     ^^^^^^
    info: Test failed here
     --> test_quick.py:5:1
      |
    5 | def test_2(): assert False
      | ^^^^^^^^^^^^^^^^^^^^^^^^^^

    ────────────
         Summary [TIME] 4 tests run: 2 passed, 1 failed, 1 skipped

    ----- stderr -----
    "
    );
    assert_eq!(
        start_line(&context, &[]),
        "Starting 4 tests across 1 worker"
    );
    assert_eq!(
        start_line(&context, &["--num-workers=3"]),
        "Starting 4 tests across 3 workers"
    );
    assert_eq!(
        start_line(&context, &["--no-cache"]),
        "Starting 4 tests across 4 workers"
    );
}

#[test]
fn default_worker_count_stays_high_for_slow_suites() {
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

    start_line(&context, &[]);

    assert_eq!(
        start_line(&context, &[]),
        "Starting 4 tests across 4 workers"
    );
}

#[test]
fn filtered_runs_do_not_make_other_tests_look_quick() {
    let context = TestContext::with_file(
        "test_filtered.py",
        r"
def test_1(): pass
def test_2(): pass
def test_3(): pass
def test_4(): pass
",
    );

    start_line(&context, &["-E", "test(test_1)"]);

    assert_eq!(
        start_line(&context, &[]),
        "Starting 4 tests across 4 workers"
    );
}

#[test]
fn seeded_shuffle_ignores_duration_history_when_choosing_workers() {
    let context = TestContext::with_file(
        "test_shuffled.py",
        r"
def test_1(): pass
def test_2(): pass
def test_3(): pass
def test_4(): pass
",
    );
    let shuffle = ["--shuffle", "--random-seed=1"];

    let first = start_line(&context, &shuffle);

    assert_eq!(start_line(&context, &shuffle), first);
}

#[test]
fn test_parallel_worker_capping() {
    let context = TestContext::with_file(
        "test_a.py",
        r"
def test_1(): pass
def test_2(): pass
def test_3(): pass",
    );

    // Avoid idle workers without reducing useful parallelism.
    assert_cmd_snapshot!(context.command().args(["--num-workers", "8", "--status-level=fail"]), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 3 tests across 3 workers
    ────────────
         Summary [TIME] 3 tests run: 3 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_parallel_worker_capping_for_one_test() {
    let context = TestContext::with_file(
        "test_boundary.py",
        r"
def test_1(): pass
",
    );

    assert_cmd_snapshot!(
        context
            .command()
            .args(["--num-workers=2", "--status-level=none", "-v"]),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    INFO Collected all tests in [TIME]
    INFO Capped worker count to avoid underutilized workers total_tests=1 requested_workers=2 capped_workers=1
    INFO Spawning 1 workers
    INFO Worker 0 spawned with 1 tests
    INFO Waiting for 1 workers to complete (Ctrl+C to cancel)
    INFO Worker 0 completed successfully in [TIME]
    INFO All workers completed
    "
    );
}

#[test]
fn test_parallel_worker_capping_allows_two_workers_for_two_tests() {
    let context = TestContext::with_file(
        "test_boundary.py",
        r"
def test_1(): pass
def test_2(): pass
",
    );

    assert_cmd_snapshot!(
        context
            .command()
            .args(["--num-workers=2", "--status-level=fail"]),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 2 workers
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    "
    );
}

#[test]
fn test_concise_output_format_with_discovery_error() {
    let context = TestContext::with_file(
        "test.py",
        r"
import nonexistent_module_xyz

def test_pass():
    assert True
        ",
    );

    assert_cmd_snapshot!(context.command_no_parallel().arg("--output-format=concise"), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
    diagnostics:

    error[failed-to-import-module] Failed to import python module `test`: No module named 'nonexistent_module_xyz'

    ────────────
         Summary [TIME] 0 tests run: 0 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_collection_error_with_passing_tests_exits_nonzero() {
    let context = TestContext::with_files([
        (
            "test_bad.py",
            r"
import nonexistent_module_xyz

def test_unreachable():
    assert True
            ",
        ),
        (
            "test_good.py",
            r"
def test_pass():
    assert True
            ",
        ),
    ]);

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test_good::test_pass

    diagnostics:

    error[failed-to-import-module]: Failed to import python module `test_bad`: No module named 'nonexistent_module_xyz'

    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_two_failed_imports_both_reported() {
    let context = TestContext::with_files([
        (
            "test_bad_a.py",
            r"
import nonexistent_module_abc

def test_a():
    assert True
            ",
        ),
        (
            "test_bad_b.py",
            r"
import nonexistent_module_xyz

def test_b():
    assert True
            ",
        ),
    ]);

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 2 tests across 1 worker
    diagnostics:

    error[failed-to-import-module]: Failed to import python module `test_bad_a`: No module named 'nonexistent_module_abc'

    error[failed-to-import-module]: Failed to import python module `test_bad_b`: No module named 'nonexistent_module_xyz'

    ────────────
         Summary [TIME] 0 tests run: 0 passed, 0 skipped

    ----- stderr -----
    ");
}

/// `--max-fail=2` should run exactly two failing tests and then stop scheduling
/// the rest. The summary reflects only the tests that actually ran.
#[test]
fn test_max_fail_stops_after_n_failures() {
    let context = TestContext::with_file(
        "test_max_fail.py",
        r"
def test_first_fail():
    assert False, 'boom 1'

def test_second_fail():
    assert False, 'boom 2'

def test_third_fail():
    assert False, 'boom 3'

def test_fourth_skipped():
    assert True
        ",
    );

    assert_cmd_snapshot!(context.command_no_parallel().arg("--max-fail=2"), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 4 tests across 1 worker
            FAIL [TIME] test_max_fail::test_first_fail
            FAIL [TIME] test_max_fail::test_second_fail

    failures:

    test_max_fail::test_first_fail:

    error[test-failure]: Test `test_first_fail` failed
     --> test_max_fail.py:2:5
      |
    2 | def test_first_fail():
      |     ^^^^^^^^^^^^^^^
    info: Test failed here
     --> test_max_fail.py:3:5
      |
    3 |     assert False, 'boom 1'
      |     ^^^^^^^^^^^^^^^^^^^^^^
    info: boom 1

    test_max_fail::test_second_fail:

    error[test-failure]: Test `test_second_fail` failed
     --> test_max_fail.py:5:5
      |
    5 | def test_second_fail():
      |     ^^^^^^^^^^^^^^^^
    info: Test failed here
     --> test_max_fail.py:6:5
      |
    6 |     assert False, 'boom 2'
      |     ^^^^^^^^^^^^^^^^^^^^^^
    info: boom 2

    ────────────
         Summary [TIME] 2 tests run: 0 passed, 2 failed, 0 skipped

    ----- stderr -----
    ");
}

/// `--no-fail-fast` disables the limit, so every test runs even when some fail.
#[test]
fn test_no_fail_fast_runs_every_test() {
    let context = TestContext::with_file(
        "test_no_fail_fast.py",
        r"
def test_a():
    assert False, 'a boom'

def test_b():
    assert False, 'b boom'

def test_c():
    assert True
        ",
    );

    assert_cmd_snapshot!(context.command_no_parallel().arg("--no-fail-fast"), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 3 tests across 1 worker
            FAIL [TIME] test_no_fail_fast::test_a
            FAIL [TIME] test_no_fail_fast::test_b
            PASS [TIME] test_no_fail_fast::test_c

    failures:

    test_no_fail_fast::test_a:

    error[test-failure]: Test `test_a` failed
     --> test_no_fail_fast.py:2:5
      |
    2 | def test_a():
      |     ^^^^^^
    info: Test failed here
     --> test_no_fail_fast.py:3:5
      |
    3 |     assert False, 'a boom'
      |     ^^^^^^^^^^^^^^^^^^^^^^
    info: a boom

    test_no_fail_fast::test_b:

    error[test-failure]: Test `test_b` failed
     --> test_no_fail_fast.py:5:5
      |
    5 | def test_b():
      |     ^^^^^^
    info: Test failed here
     --> test_no_fail_fast.py:6:5
      |
    6 |     assert False, 'b boom'
      |     ^^^^^^^^^^^^^^^^^^^^^^
    info: b boom

    ────────────
         Summary [TIME] 3 tests run: 1 passed, 2 failed, 0 skipped

    ----- stderr -----
    ");
}

/// `--max-fail=1` is the generalized form of `--fail-fast` and should stop
/// scheduling once a single test has failed.
#[test]
fn test_max_fail_one_is_equivalent_to_fail_fast() {
    let context = TestContext::with_file(
        "test_max_fail_one.py",
        r"
def test_first():
    assert True

def test_second():
    assert False, 'stop here'

def test_third():
    assert True
        ",
    );

    assert_cmd_snapshot!(context.command_no_parallel().arg("--max-fail=1"), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 3 tests across 1 worker
            PASS [TIME] test_max_fail_one::test_first
            FAIL [TIME] test_max_fail_one::test_second

    failures:

    test_max_fail_one::test_second:

    error[test-failure]: Test `test_second` failed
     --> test_max_fail_one.py:5:5
      |
    5 | def test_second():
      |     ^^^^^^^^^^^
    info: Test failed here
     --> test_max_fail_one.py:6:5
      |
    6 |     assert False, 'stop here'
      |     ^^^^^^^^^^^^^^^^^^^^^^^^^
    info: stop here

    ────────────
         Summary [TIME] 2 tests run: 1 passed, 1 failed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_show_python_output() {
    let context = TestContext::with_file(
        "test.py",
        r#"
def test_with_print():
    print("hello from test")
    assert True
        "#,
    );

    assert_cmd_snapshot!(context.command().arg("-s"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
    hello from test
            PASS [TIME] test::test_with_print
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_no_capture() {
    let context = TestContext::with_file(
        "test.py",
        r#"
def test_with_print():
    print("hello from test")
    assert True
        "#,
    );

    assert_cmd_snapshot!(context.command().arg("--no-capture"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
    hello from test
            PASS [TIME] test::test_with_print
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_stdin_read_is_rejected_when_captured() {
    let context = TestContext::with_file(
        "test.py",
        r"
def test_reads_stdin():
    input('Continue')
        ",
    );

    let mut snapshot_settings = insta::Settings::clone_current();
    snapshot_settings.add_filter(r"(?m)^ +$", "");
    let _snapshot_settings = snapshot_settings.bind_to_scope();

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
            FAIL [TIME] test::test_reads_stdin

    failures:

    test::test_reads_stdin:

    error[test-failure]: Test `test_reads_stdin` failed
     --> test.py:2:5
      |
    2 | def test_reads_stdin():
      |     ^^^^^^^^^^^^^^^^
    info: Test failed here
     --> test.py:3:5
      |
    3 |     input('Continue')
      |     ^^^^^^^^^^^^^^^^^
    info: stdin is unavailable while test output is captured
    info: Pass input explicitly to the code under test, or use --no-capture for an intentional interactive debugging session.

    captured stdout:
    Continue

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 failed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_subprocess_stdin_is_eof_when_captured() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import subprocess
import sys

def test_subprocess_reads_eof():
    result = subprocess.run(
        [sys.executable, "-c", "import sys; print(repr(sys.stdin.read()))"],
        check=True,
        capture_output=True,
        text=True,
    )
    assert result.stdout == "''\n", repr(result.stdout)
        "#,
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_subprocess_reads_eof
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_stdin_guards_are_reinstalled_between_tests() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import io
import os
import subprocess
import sys

def test_changes_stdin():
    sys.stdin = io.StringIO("unexpected\n")
    fd = os.open(__file__, os.O_RDONLY)
    os.dup2(fd, 0)
    os.close(fd)

def test_next_test_still_sees_guards():
    try:
        input()
    except RuntimeError:
        pass
    else:
        assert False, "stdin should remain guarded"

    result = subprocess.run(
        [sys.executable, "-c", "import sys; print(repr(sys.stdin.read()))"],
        check=True,
        capture_output=True,
        text=True,
    )
    assert result.stdout == "''\n", repr(result.stdout)
        "#,
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test::test_changes_stdin
            PASS [TIME] test::test_next_test_still_sees_guards
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_stdin_remains_guarded_during_session_teardown() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import karva
import subprocess
import sys

@karva.fixture(scope="session")
def guarded_session():
    yield
    try:
        input()
    except RuntimeError:
        pass
    else:
        assert False, "stdin should remain guarded during teardown"
    result = subprocess.run(
        [sys.executable, "-c", "import sys; print(repr(sys.stdin.read()))"],
        check=True,
        capture_output=True,
        text=True,
    )
    assert result.stdout == "''\n", repr(result.stdout)

def test_session(guarded_session):
    pass
        "#,
    );

    assert_cmd_snapshot!(context.command_no_parallel().pass_stdin("unexpected\n"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_session(guarded_session=None)
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_no_capture_keeps_stdin_available() {
    let context = TestContext::with_file(
        "test.py",
        r#"
def test_reads_stdin():
    assert input() == "yes"
        "#,
    );

    assert_cmd_snapshot!(context.command_no_parallel().arg("--no-capture").pass_stdin("yes\n"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_reads_stdin
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_retry_flag() {
    let context = TestContext::with_file(
        "test.py",
        r"
counter = 0

def test_flaky():
    global counter
    counter += 1
    assert counter >= 2
        ",
    );

    assert_cmd_snapshot!(context.command_no_parallel().arg("--retry=2"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
      TRY 1 FAIL [TIME] test::test_flaky
      TRY 2 PASS [TIME] test::test_flaky
    ────────────
         Summary [TIME] 1 test run: 1 passed (1 flaky), 0 skipped
       FLAKY 2/3 [TIME] test::test_flaky

    ----- stderr -----
    ");
}

#[test]
fn flaky_result_does_not_enable_retries() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import os

def test_needs_retry():
    assert os.environ["KARVA_ATTEMPT"] == "2"
"#,
    );

    assert_cmd_snapshot!(context.command_no_parallel().arg("--flaky-result=fail"), @r#"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
            FAIL [TIME] test::test_needs_retry

    failures:

    test::test_needs_retry:

    error[test-failure]: Test `test_needs_retry` failed
     --> test.py:4:5
      |
    4 | def test_needs_retry():
      |     ^^^^^^^^^^^^^^^^
    info: Test failed here
     --> test.py:5:5
      |
    5 |     assert os.environ["KARVA_ATTEMPT"] == "2"
      |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: String difference:
      left: '1'
      right: '2'

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 failed, 0 skipped

    ----- stderr -----
    "#);
}

#[test]
fn test_extra_verbose_output() {
    let context = TestContext::with_file(
        "test.py",
        r"
def test_1(): pass
def test_2(): pass
",
    );

    assert_cmd_snapshot!(context.command_no_parallel().arg("-vv"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test::test_1
            PASS [TIME] test::test_2
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    [DATETIME] DEBUG Working directory cwd=<temp_dir>/
    [DATETIME] DEBUG Searching for a project in '<temp_dir>/'
    [DATETIME] DEBUG The ancestor directories contain no `pyproject.toml`. Falling back to a virtual project.
    [DATETIME] DEBUG Found test paths path_count=1
    [DATETIME] INFO Collected all tests in [TIME]
    [DATETIME] DEBUG Partitioning tests num_workers=1
    [DATETIME] INFO Spawning 1 workers
    [DATETIME] INFO Worker 0 spawned with 2 tests
    [DATETIME] INFO Waiting for 1 workers to complete (Ctrl+C to cancel)
    [DATETIME] DEBUG Trying to parse `benchmark` as a fixture
    [DATETIME] DEBUG Trying to parse `monkeypatch` as a fixture
    [DATETIME] DEBUG Trying to parse `mocker` as a fixture
    [DATETIME] DEBUG Trying to parse `class_mocker` as a fixture
    [DATETIME] DEBUG Trying to parse `module_mocker` as a fixture
    [DATETIME] DEBUG Trying to parse `package_mocker` as a fixture
    [DATETIME] DEBUG Trying to parse `session_mocker` as a fixture
    [DATETIME] DEBUG Trying to parse `capsys` as a fixture
    [DATETIME] DEBUG Trying to parse `capfd` as a fixture
    [DATETIME] DEBUG Trying to parse `capsysbinary` as a fixture
    [DATETIME] DEBUG Trying to parse `capfdbinary` as a fixture
    [DATETIME] DEBUG Trying to parse `caplog` as a fixture
    [DATETIME] DEBUG Trying to parse `tmp_path` as a fixture
    [DATETIME] DEBUG Trying to parse `temp_path` as a fixture
    [DATETIME] DEBUG Trying to parse `temp_dir` as a fixture
    [DATETIME] DEBUG Trying to parse `tmpdir` as a fixture
    [DATETIME] DEBUG Trying to parse `tmp_path_factory` as a fixture
    [DATETIME] DEBUG Trying to parse `tmpdir_factory` as a fixture
    [DATETIME] DEBUG Trying to parse `recwarn` as a fixture
    [DATETIME] DEBUG Trying to parse `anyio_backend` as a fixture
    [DATETIME] DEBUG Trying to parse `anyio_backend_name` as a fixture
    [DATETIME] DEBUG Trying to parse `anyio_backend_options` as a fixture
    [DATETIME] DEBUG Trying to parse `doctest_namespace` as a fixture
    [DATETIME] DEBUG Trying to parse `pytestconfig` as a fixture
    [DATETIME] DEBUG Running test `test::test_1`
    [DATETIME] DEBUG Running test `test::test_2`
    [DATETIME] INFO Worker 0 completed successfully in [TIME]
    [DATETIME] INFO All workers completed
    ");
}

#[test]
fn test_verbose_output_shows_traceback_calls() {
    let context = TestContext::with_files([
        (
            "test.py",
            r"
from middle import call_middle

def test_failure():
    call_middle()
",
        ),
        (
            "middle.py",
            r"
from bottom import fail

def call_middle():
    fail()
",
        ),
        (
            "bottom.py",
            r#"
def fail():
    raise RuntimeError("traceback context")
"#,
        ),
    ]);

    assert_cmd_snapshot!(context.command_no_parallel().arg("-v"), @r#"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
            FAIL [TIME] test::test_failure

    failures:

    test::test_failure:

    error[test-failure]: Test `test_failure` failed
     --> test.py:4:5
      |
    4 | def test_failure():
      |     ^^^^^^^^^^^^
    info: Called `call_middle` here
     --> test.py:5:5
      |
    5 |     call_middle()
      |     ^^^^^^^^^^^^^
    info: Called `fail` here
     --> middle.py:5:5
      |
    5 |     fail()
      |     ^^^^^^
    info: Test failed here
     --> bottom.py:3:5
      |
    3 |     raise RuntimeError("traceback context")
      |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: traceback context

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 failed, 0 skipped

    ----- stderr -----
    INFO Collected all tests in [TIME]
    INFO Spawning 1 workers
    INFO Worker 0 spawned with 1 tests
    INFO Waiting for 1 workers to complete (Ctrl+C to cancel)
    INFO Worker 0 completed successfully in [TIME]
    INFO All workers completed
    "#);
}

#[test]
fn test_trace_verbose_output() {
    let context = TestContext::with_file(
        "test.py",
        r"
def test_1(): pass
",
    );

    assert_cmd_snapshot!(context.command_no_parallel().arg("-vvv"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_1
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    1   [TIME] DEBUG karva::commands::test Working directory, cwd=<temp_dir>/
    1   [TIME] DEBUG karva_metadata Searching for a project in '<temp_dir>/'
    1   [TIME] DEBUG karva_metadata The ancestor directories contain no `pyproject.toml`. Falling back to a virtual project.
    1   [TIME] DEBUG karva_runner::orchestration Found test paths, path_count=1
    1   [TIME] INFO karva_runner::orchestration Collected all tests in [TIME]
    1   [TIME] DEBUG karva_runner::orchestration Partitioning tests, num_workers=1
    1   [TIME] INFO karva_runner::orchestration Spawning 1 workers
    1   [TIME] INFO karva_runner::orchestration Worker 0 spawned with 1 tests
    1   [TIME] INFO karva_runner::orchestration Waiting for 1 workers to complete (Ctrl+C to cancel)
    1   [TIME] DEBUG karva_test_semantic::extensions::fixtures Trying to parse `benchmark` as a fixture
    1   [TIME] DEBUG karva_test_semantic::extensions::fixtures Trying to parse `monkeypatch` as a fixture
    1   [TIME] DEBUG karva_test_semantic::extensions::fixtures Trying to parse `mocker` as a fixture
    1   [TIME] DEBUG karva_test_semantic::extensions::fixtures Trying to parse `class_mocker` as a fixture
    1   [TIME] DEBUG karva_test_semantic::extensions::fixtures Trying to parse `module_mocker` as a fixture
    1   [TIME] DEBUG karva_test_semantic::extensions::fixtures Trying to parse `package_mocker` as a fixture
    1   [TIME] DEBUG karva_test_semantic::extensions::fixtures Trying to parse `session_mocker` as a fixture
    1   [TIME] DEBUG karva_test_semantic::extensions::fixtures Trying to parse `capsys` as a fixture
    1   [TIME] DEBUG karva_test_semantic::extensions::fixtures Trying to parse `capfd` as a fixture
    1   [TIME] DEBUG karva_test_semantic::extensions::fixtures Trying to parse `capsysbinary` as a fixture
    1   [TIME] DEBUG karva_test_semantic::extensions::fixtures Trying to parse `capfdbinary` as a fixture
    1   [TIME] DEBUG karva_test_semantic::extensions::fixtures Trying to parse `caplog` as a fixture
    1   [TIME] DEBUG karva_test_semantic::extensions::fixtures Trying to parse `tmp_path` as a fixture
    1   [TIME] DEBUG karva_test_semantic::extensions::fixtures Trying to parse `temp_path` as a fixture
    1   [TIME] DEBUG karva_test_semantic::extensions::fixtures Trying to parse `temp_dir` as a fixture
    1   [TIME] DEBUG karva_test_semantic::extensions::fixtures Trying to parse `tmpdir` as a fixture
    1   [TIME] DEBUG karva_test_semantic::extensions::fixtures Trying to parse `tmp_path_factory` as a fixture
    1   [TIME] DEBUG karva_test_semantic::extensions::fixtures Trying to parse `tmpdir_factory` as a fixture
    1   [TIME] DEBUG karva_test_semantic::extensions::fixtures Trying to parse `recwarn` as a fixture
    1   [TIME] DEBUG karva_test_semantic::extensions::fixtures Trying to parse `anyio_backend` as a fixture
    1   [TIME] DEBUG karva_test_semantic::extensions::fixtures Trying to parse `anyio_backend_name` as a fixture
    1   [TIME] DEBUG karva_test_semantic::extensions::fixtures Trying to parse `anyio_backend_options` as a fixture
    1   [TIME] DEBUG karva_test_semantic::extensions::fixtures Trying to parse `doctest_namespace` as a fixture
    1   [TIME] DEBUG karva_test_semantic::extensions::fixtures Trying to parse `pytestconfig` as a fixture
    1   [TIME] DEBUG karva_test_semantic::runner::package_runner::variant Running test `test::test_1`
    1   [TIME] INFO karva_runner::orchestration Worker 0 completed successfully in [TIME]
    1   [TIME] INFO karva_runner::orchestration All workers completed
    ");
}

/// `-qq` is silent: even the summary line emitted by `-q` must be suppressed,
/// so a failing run under `-qq` produces no stdout at all.
#[test]
fn qq_is_silent_not_quiet() {
    let context = TestContext::with_file(
        "test.py",
        r"
def test_pass(): pass
def test_fail(): assert False
",
    );

    assert_cmd_snapshot!(context.command_no_parallel().args(["--status-level=none", "--final-status-level=none"]), @"
    success: false
    exit_code: 1
    ----- stdout -----

    ----- stderr -----
    ");
}

#[test]
fn test_color_never_strips_ansi() {
    let context = TestContext::with_file("test.py", "def test_1(): pass");

    assert_cmd_snapshot!(context.command_no_parallel().args(["--color", "never"]), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_1
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_color_invalid_value() {
    let context = TestContext::with_file("test.py", "def test_1(): pass");

    assert_cmd_snapshot!(context.command().args(["--color", "rainbow"]), @r"
    success: false
    exit_code: 2
    ----- stdout -----

    ----- stderr -----
    error: invalid value 'rainbow' for '--color <COLOR>'
      [possible values: auto, always, never]

    For more information, try '--help'.
    ");
}

/// `--no-cache` disables reading duration history but the run should still succeed.
#[test]
fn test_no_progress_hides_per_test_lines() {
    let context = TestContext::with_file(
        "test.py",
        r"
def test_1(): pass
def test_2(): pass
def test_3(): pass
",
    );

    assert_cmd_snapshot!(context.command_no_parallel().arg("--status-level=none"), @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 3 tests run: 3 passed, 0 skipped

    ----- stderr -----
    ");
}

/// `--no-progress` still emits diagnostics for failing tests.
#[test]
fn test_no_progress_with_failure_shows_diagnostics() {
    let context = TestContext::with_file(
        "test.py",
        r"
def test_1(): pass
def test_2(): assert False
",
    );

    assert_cmd_snapshot!(context.command_no_parallel().arg("--status-level=none"), @"
    success: false
    exit_code: 1
    ----- stdout -----

    failures:

    test::test_2:

    error[test-failure]: Test `test_2` failed
     --> test.py:3:5
      |
    3 | def test_2(): assert False
      |     ^^^^^^
    info: Test failed here
     --> test.py:3:1
      |
    3 | def test_2(): assert False
      | ^^^^^^^^^^^^^^^^^^^^^^^^^^

    ────────────
         Summary [TIME] 2 tests run: 1 passed, 1 failed, 0 skipped

    ----- stderr -----
    ");
}

/// `--retry 0` is a no-op — failing tests still fail and are not re-run.
#[test]
fn test_retry_zero_is_noop() {
    let context = TestContext::with_file(
        "test.py",
        r"
def test_fail(): assert False
",
    );

    assert_cmd_snapshot!(context.command_no_parallel().arg("--retry").arg("0"), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
            FAIL [TIME] test::test_fail

    failures:

    test::test_fail:

    error[test-failure]: Test `test_fail` failed
     --> test.py:2:5
      |
    2 | def test_fail(): assert False
      |     ^^^^^^^^^
    info: Test failed here
     --> test.py:2:1
      |
    2 | def test_fail(): assert False
      | ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 failed, 0 skipped

    ----- stderr -----
    ");
}

/// A test that always fails exhausts retries and ends up reported as failed.
#[test]
fn test_retry_exhausts_on_always_failing_test() {
    let context = TestContext::with_file(
        "test.py",
        r"
def test_always_fails(): assert False
",
    );

    assert_cmd_snapshot!(context.command_no_parallel().arg("--retry").arg("2"), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
      TRY 1 FAIL [TIME] test::test_always_fails
      TRY 2 FAIL [TIME] test::test_always_fails
      TRY 3 FAIL [TIME] test::test_always_fails

    failures:

    test::test_always_fails:

    error[test-failure]: Test `test_always_fails` failed
     --> test.py:2:5
      |
    2 | def test_always_fails(): assert False
      |     ^^^^^^^^^^^^^^^^^
    info: Test failed here
     --> test.py:2:1
      |
    2 | def test_always_fails(): assert False
      | ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 failed, 0 skipped

    ----- stderr -----
    ");
}

/// `--status-level=fail` suppresses per-attempt `TRY N FAIL` lines because
/// retry attempts only show at level `retry` or higher.
#[test]
fn test_retry_attempts_hidden_below_retry_status_level() {
    let context = TestContext::with_file(
        "test.py",
        r"
counter = 0

def test_flaky():
    global counter
    counter += 1
    assert counter >= 2
        ",
    );

    assert_cmd_snapshot!(
        context
            .command_no_parallel()
            .args(["--retry=2", "--status-level=fail"]),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
    ────────────
         Summary [TIME] 1 test run: 1 passed (1 flaky), 0 skipped
       FLAKY 2/3 [TIME] test::test_flaky

    ----- stderr -----
    "
    );
}

/// `--final-status-level=retry` elevates the summary so it shows when any
/// test was retried, even if everything ultimately passed.
#[test]
fn test_final_status_level_retry_shows_summary_on_retried_success() {
    let context = TestContext::with_file(
        "test.py",
        r"
counter = 0

def test_flaky():
    global counter
    counter += 1
    assert counter >= 2
        ",
    );

    assert_cmd_snapshot!(
        context.command_no_parallel().args([
            "--retry=2",
            "--status-level=none",
            "--final-status-level=retry",
        ]),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed (1 flaky), 0 skipped
       FLAKY 2/3 [TIME] test::test_flaky

    ----- stderr -----
    "
    );
}

/// `--final-status-level=fail` does not show the summary on a successful
/// retried run — the elevation is specific to `retry` and above.
#[test]
fn test_final_status_level_fail_hides_summary_on_retried_success() {
    let context = TestContext::with_file(
        "test.py",
        r"
counter = 0

def test_flaky():
    global counter
    counter += 1
    assert counter >= 2
        ",
    );

    assert_cmd_snapshot!(
        context.command_no_parallel().args([
            "--retry=2",
            "--status-level=none",
            "--final-status-level=fail",
        ]),
        @r"
    success: true
    exit_code: 0
    ----- stdout -----

    ----- stderr -----
    "
    );
}

/// Multiple flaky tests in a single run produce a summary count of `(N flaky)`
/// and one `FLAKY` line per test in the post-summary block.
#[test]
fn test_multiple_flaky_tests_summary_and_block() {
    let context = TestContext::with_file(
        "test.py",
        r"
counter_a = 0
counter_b = 0

def test_flaky_a():
    global counter_a
    counter_a += 1
    assert counter_a >= 2

def test_flaky_b():
    global counter_b
    counter_b += 1
    assert counter_b >= 2
        ",
    );

    assert_cmd_snapshot!(context.command_no_parallel().args(["--retry=2"]), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
      TRY 1 FAIL [TIME] test::test_flaky_a
      TRY 2 PASS [TIME] test::test_flaky_a
      TRY 1 FAIL [TIME] test::test_flaky_b
      TRY 2 PASS [TIME] test::test_flaky_b
    ────────────
         Summary [TIME] 2 tests run: 2 passed (2 flaky), 0 skipped
       FLAKY 2/3 [TIME] test::test_flaky_a
       FLAKY 2/3 [TIME] test::test_flaky_b

    ----- stderr -----
    ");
}

/// A run mixing a clean pass, a flaky-then-pass, and an outright failure
/// reports each component correctly: `passed` includes the flaky one,
/// `failed` is the outright failure, and the FLAKY block lists only the
/// retried-then-passed test.
#[test]
fn test_mixed_pass_flaky_fail_summary() {
    let context = TestContext::with_file(
        "test.py",
        r"
counter = 0

def test_clean_pass(): pass

def test_flaky():
    global counter
    counter += 1
    assert counter >= 2

def test_always_fails(): assert False
        ",
    );

    assert_cmd_snapshot!(
        context
            .command_no_parallel()
            .args(["--retry=2", "--status-level=retry", "--no-fail-fast"]),
        @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 3 tests across 1 worker
      TRY 1 FAIL [TIME] test::test_flaky
      TRY 2 PASS [TIME] test::test_flaky
      TRY 1 FAIL [TIME] test::test_always_fails
      TRY 2 FAIL [TIME] test::test_always_fails
      TRY 3 FAIL [TIME] test::test_always_fails

    failures:

    test::test_always_fails:

    error[test-failure]: Test `test_always_fails` failed
      --> test.py:11:5
       |
    11 | def test_always_fails(): assert False
       |     ^^^^^^^^^^^^^^^^^
    info: Test failed here
      --> test.py:11:1
       |
    11 | def test_always_fails(): assert False
       | ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^

    ────────────
         Summary [TIME] 3 tests run: 2 passed (1 flaky), 1 failed, 0 skipped
       FLAKY 2/3 [TIME] test::test_flaky

    ----- stderr -----
    "
    );
}

/// A run with no retries triggered must produce no `TRY` lines, no `FLAKY`
/// block, and no `(0 flaky)` text in the summary — guards against the new
/// machinery accidentally firing on non-retried tests.
#[test]
fn test_no_retry_run_unchanged_output() {
    let context = TestContext::with_file(
        "test.py",
        indoc! {r"
            def test_a(): pass
            def test_b(): pass
        "},
    );

    assert_cmd_snapshot!(context.command_no_parallel().args(["--retry=2"]), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test::test_a
            PASS [TIME] test::test_b
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}

/// `--status-level=none` suppresses both the regular result lines AND the
/// per-attempt `TRY` lines.
#[test]
fn test_status_level_none_suppresses_try_lines() {
    let context = TestContext::with_file(
        "test.py",
        r"
counter = 0

def test_flaky():
    global counter
    counter += 1
    assert counter >= 2
        ",
    );

    assert_cmd_snapshot!(
        context
            .command_no_parallel()
            .args(["--retry=2", "--status-level=none"]),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 1 test run: 1 passed (1 flaky), 0 skipped
       FLAKY 2/3 [TIME] test::test_flaky

    ----- stderr -----
    "
    );
}

/// At `--status-level=fail` the per-attempt `TRY` lines stay hidden, but a
/// final FAIL line for an exhausted-retry test does still display.
#[test]
fn test_status_level_fail_hides_try_but_shows_final_fail() {
    let context = TestContext::with_file(
        "test.py",
        r"
def test_always_fails(): assert False
        ",
    );

    assert_cmd_snapshot!(
        context
            .command_no_parallel()
            .args(["--retry=1", "--status-level=fail"]),
        @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker

    failures:

    test::test_always_fails:

    error[test-failure]: Test `test_always_fails` failed
     --> test.py:2:5
      |
    2 | def test_always_fails(): assert False
      |     ^^^^^^^^^^^^^^^^^
    info: Test failed here
     --> test.py:2:1
      |
    2 | def test_always_fails(): assert False
      | ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 failed, 0 skipped

    ----- stderr -----
    "
    );
}

/// `KARVA`, `KARVA_WORKER_ID`, `KARVA_RUN_ID`, `KARVA_WORKSPACE_ROOT`,
/// `KARVA_PROFILE`, `KARVA_TEST_THREADS`, and `KARVA_VERSION` are exposed to
/// the test process. The values come from the worker spawn (not from the
/// test's own `os.environ` writes), so a single passing test is enough to
/// exercise all of them.
#[test]
fn test_karva_static_env_vars() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import os
import re

def test_static_env():
    assert os.environ["KARVA"] == "1"
    assert os.environ["KARVA_WORKER_ID"] == "0"
    assert re.fullmatch(
        r"\d+-[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}",
        os.environ["KARVA_RUN_ID"],
    ), os.environ["KARVA_RUN_ID"]
    assert os.environ["KARVA_WORKSPACE_ROOT"] == os.getcwd()
    assert os.environ["KARVA_PROFILE"] == "default"
    assert os.environ["KARVA_TEST_THREADS"] == "1"
    assert re.fullmatch(r"\d+\.\d+\.\d+(-[A-Za-z0-9.]+)?", os.environ["KARVA_VERSION"]), \
        os.environ["KARVA_VERSION"]
        "#,
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_static_env
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

/// `KARVA_PROFILE` reflects the active profile when `--profile` is passed,
/// rather than always being `"default"`.
#[test]
fn test_karva_profile_env_reflects_active_profile() {
    let context = TestContext::with_files([
        (
            "karva.toml",
            r"
[profile.fast.test]
",
        ),
        (
            "test.py",
            r#"
import os

def test_profile_env():
    assert os.environ["KARVA_PROFILE"] == "fast"
        "#,
        ),
    ]);

    assert_cmd_snapshot!(context.command_no_parallel().arg("--profile=fast"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_profile_env
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

/// `KARVA_TEST_NAME` is set to the qualified test name before each attempt,
/// including the parametrize-arg suffix.
#[test]
fn test_karva_test_name_env() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import os
import karva
import pytest

class NullString:
    def __str__(self):
        return "\x00"

def test_plain():
    assert os.environ["KARVA_TEST_NAME"] == "test::test_plain"

@karva.tags.parametrize("value", [1, 2])
def test_param(value):
    assert os.environ["KARVA_TEST_NAME"] == f"test::test_param(value={value})"

@pytest.mark.parametrize(("input_value", "expected"), [(b"\x00", "\x00")])
def test_null_byte(input_value, expected):
    assert os.environ["KARVA_TEST_NAME"] == r"test::test_null_byte(input_value=b'\x00', expected='\x00')"
    assert input_value.decode() == expected

@karva.tags.parametrize("value", [NullString()])
def test_value_derived_null_byte(value):
    assert os.environ["KARVA_TEST_NAME"] == r"test::test_value_derived_null_byte(value=\x00)"
        "#,
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 4 tests across 1 worker
            PASS [TIME] test::test_plain
            PASS [TIME] test::test_param(value=1)
            PASS [TIME] test::test_param(value=2)
            PASS [TIME] test::test_null_byte(input_value=b'/x00', expected='/x00')
            PASS [TIME] test::test_value_derived_null_byte(value=/x00)
    ────────────
         Summary [TIME] 5 tests run: 5 passed, 0 skipped

    ----- stderr -----
    ");
}

/// `KARVA_ATTEMPT` and `KARVA_TOTAL_ATTEMPTS` are exposed to the test process.
/// Without `--retry`, both are `"1"`.
#[test]
fn test_karva_attempt_env_default() {
    let context = TestContext::with_file(
        "test.py",
        r"
import os

def test_default_attempt():
    assert os.environ['KARVA_ATTEMPT'] == '1'
    assert os.environ['KARVA_TOTAL_ATTEMPTS'] == '1'
        ",
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_default_attempt
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

/// With `--retry=N`, `KARVA_TOTAL_ATTEMPTS` is `N+1` and `KARVA_ATTEMPT`
/// increments on each retry. The test below asserts the attempt number and
/// only passes on attempt 3, exercising both env vars across the retry loop.
#[test]
fn test_karva_attempt_env_increments_on_retry() {
    let context = TestContext::with_file(
        "test.py",
        r"
import os

def test_attempt_env():
    assert os.environ['KARVA_TOTAL_ATTEMPTS'] == '5'
    assert int(os.environ['KARVA_ATTEMPT']) == 3
        ",
    );

    assert_cmd_snapshot!(context.command_no_parallel().arg("--retry=4"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
      TRY 1 FAIL [TIME] test::test_attempt_env
      TRY 2 FAIL [TIME] test::test_attempt_env
      TRY 3 PASS [TIME] test::test_attempt_env
    ────────────
         Summary [TIME] 1 test run: 1 passed (1 flaky), 0 skipped
       FLAKY 3/5 [TIME] test::test_attempt_env

    ----- stderr -----
    ");
}

/// `--max-fail` must reject zero because the underlying type is `NonZeroU32`.
#[test]
fn test_max_fail_zero_is_rejected() {
    let context = TestContext::with_file("test.py", "def test_1(): pass");

    assert_cmd_snapshot!(context.command().args(["--max-fail", "0"]), @r"
    success: false
    exit_code: 2
    ----- stdout -----

    ----- stderr -----
    error: invalid value '0' for '--max-fail <N>': number would be zero for non-zero type

    For more information, try '--help'.
    ");
}

/// `--num-workers` followed by a non-numeric value should trigger clap's parser.
#[test]
fn test_num_workers_invalid_value() {
    let context = TestContext::with_file("test.py", "def test_1(): pass");

    assert_cmd_snapshot!(context.command().args(["--num-workers", "abc"]), @r"
    success: false
    exit_code: 2
    ----- stdout -----

    ----- stderr -----
    error: invalid value 'abc' for '--num-workers <NUM_WORKERS>': invalid digit found in string

    For more information, try '--help'.
    ");
}

/// `--num-workers` must reject zero before the runner starts.
#[test]
fn test_num_workers_zero_is_rejected() {
    let context = TestContext::with_file("test.py", "def test_1(): pass");

    assert_cmd_snapshot!(context.command().args(["--num-workers", "0"]), @r"
    success: false
    exit_code: 2
    ----- stdout -----

    ----- stderr -----
    error: invalid value '0' for '--num-workers <NUM_WORKERS>': number would be zero for non-zero type

    For more information, try '--help'.
    ");
}

#[test]
fn test_max_parallelism_env_invalid_value() {
    let context = TestContext::with_file("test.py", "def test_1(): pass");

    assert_cmd_snapshot!(context.command().env(EnvVars::KARVA_MAX_PARALLELISM, "0"), @"
    success: false
    exit_code: 2
    ----- stdout -----

    ----- stderr -----
    karva failed
      Cause: Failed to determine default worker count
      Cause: invalid KARVA_MAX_PARALLELISM value `0`; expected a positive integer
      Cause: number would be zero for non-zero type
    ");
}

/// `--num-workers 1` behaves like `--no-parallel`: one worker handles every test.
#[test]
fn test_num_workers_one_matches_no_parallel() {
    let context = TestContext::with_file(
        "test.py",
        r"
def test_1(): pass
def test_2(): pass
",
    );

    assert_cmd_snapshot!(context.command().args(["--num-workers", "1"]), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test::test_1
            PASS [TIME] test::test_2
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}

/// `--durations` requires a numeric argument.
#[test]
fn test_durations_invalid_value() {
    let context = TestContext::with_file("test.py", "def test_1(): pass");

    assert_cmd_snapshot!(context.command().args(["--durations", "abc"]), @r"
    success: false
    exit_code: 2
    ----- stdout -----

    ----- stderr -----
    error: invalid value 'abc' for '--durations <N>': invalid digit found in string

    For more information, try '--help'.
    ");
}

/// When `--fail-fast` and `--no-fail-fast` are mixed, clap's `overrides_with`
/// wires them so that whichever flag appears last wins.
#[test]
fn test_no_fail_fast_after_fail_fast_wins() {
    let context = TestContext::with_file(
        "test.py",
        r"
def test_1(): assert False
def test_2(): assert False
def test_3(): pass
",
    );

    assert_cmd_snapshot!(
        context
            .command_no_parallel()
            .args(["--fail-fast", "--no-fail-fast", "--status-level=none"]),
        @"
    success: false
    exit_code: 1
    ----- stdout -----

    failures:

    test::test_1:

    error[test-failure]: Test `test_1` failed
     --> test.py:2:5
      |
    2 | def test_1(): assert False
      |     ^^^^^^
    info: Test failed here
     --> test.py:2:1
      |
    2 | def test_1(): assert False
      | ^^^^^^^^^^^^^^^^^^^^^^^^^^

    test::test_2:

    error[test-failure]: Test `test_2` failed
     --> test.py:3:5
      |
    3 | def test_2(): assert False
      |     ^^^^^^
    info: Test failed here
     --> test.py:3:1
      |
    3 | def test_2(): assert False
      | ^^^^^^^^^^^^^^^^^^^^^^^^^^

    ────────────
         Summary [TIME] 3 tests run: 1 passed, 2 failed, 0 skipped

    ----- stderr -----
    "
    );
}

#[test]
fn test_fail_fast_after_no_fail_fast_wins() {
    let context = TestContext::with_file(
        "test.py",
        r"
def test_1(): assert False
def test_2(): assert False
def test_3(): pass
",
    );

    assert_cmd_snapshot!(
        context
            .command_no_parallel()
            .args(["--no-fail-fast", "--fail-fast", "--status-level=none"]),
        @"
    success: false
    exit_code: 1
    ----- stdout -----

    failures:

    test::test_1:

    error[test-failure]: Test `test_1` failed
     --> test.py:2:5
      |
    2 | def test_1(): assert False
      |     ^^^^^^
    info: Test failed here
     --> test.py:2:1
      |
    2 | def test_1(): assert False
      | ^^^^^^^^^^^^^^^^^^^^^^^^^^

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 failed, 0 skipped

    ----- stderr -----
    "
    );
}

/// `--max-fail` wins over `--no-fail-fast` regardless of order.
#[test]
fn test_max_fail_beats_no_fail_fast() {
    let context = TestContext::with_file(
        "test.py",
        r"
def test_1(): assert False
def test_2(): assert False
def test_3(): assert False
",
    );

    assert_cmd_snapshot!(
        context
            .command_no_parallel()
            .args(["--no-fail-fast", "--max-fail=2", "--status-level=none"]),
        @"
    success: false
    exit_code: 1
    ----- stdout -----

    failures:

    test::test_1:

    error[test-failure]: Test `test_1` failed
     --> test.py:2:5
      |
    2 | def test_1(): assert False
      |     ^^^^^^
    info: Test failed here
     --> test.py:2:1
      |
    2 | def test_1(): assert False
      | ^^^^^^^^^^^^^^^^^^^^^^^^^^

    test::test_2:

    error[test-failure]: Test `test_2` failed
     --> test.py:3:5
      |
    3 | def test_2(): assert False
      |     ^^^^^^
    info: Test failed here
     --> test.py:3:1
      |
    3 | def test_2(): assert False
      | ^^^^^^^^^^^^^^^^^^^^^^^^^^

    ────────────
         Summary [TIME] 2 tests run: 0 passed, 2 failed, 0 skipped

    ----- stderr -----
    "
    );
}

/// `karva test nonexistent.py` should exit with code 2 and an error message
/// that points at the missing path.
#[test]
fn test_nonexistent_path_exits_nonzero() {
    let context = TestContext::new();

    assert_cmd_snapshot!(context.command().arg("missing.py"), @"
    success: false
    exit_code: 2
    ----- stdout -----

    ----- stderr -----
    karva failed
      Cause: path `<temp_dir>/missing.py` could not be found
    ");
}

/// `karva` with no subcommand is a clap error: exit code 2, help on stderr.
#[test]
fn test_no_subcommand_prints_help() {
    let context = TestContext::new();

    assert_cmd_snapshot!(context.karva_command_in(context.root()), @"
    success: false
    exit_code: 2
    ----- stdout -----

    ----- stderr -----
    A Python test runner.

    Usage: karva <COMMAND>

    Commands:
      check        Check a test suite for compatibility issues
      test         Run tests
      mutate       Test the strength of a Python suite with source mutations
      migrate      Preview or apply safe migrations from pytest APIs to Karva APIs
      snapshot     Manage snapshots created by `karva.assert_snapshot()`
      coverage     Read and report native Karva coverage data
      cache        Manage the karva cache
      show-config  Print the resolved configuration karva would run with
      server       Run the language server
      version      Display Karva's version
      help         Print this message or the help of the given subcommand(s)

    Options:
      -h, --help     Print help
      -V, --version  Print version
    ");
}

#[test]
fn test_server_subcommand_prints_help() {
    let context = TestContext::new();
    let mut command = context.karva_command_in(context.root());
    command.args(["server", "--help"]);

    assert_cmd_snapshot!(command, @"
    success: true
    exit_code: 0
    ----- stdout -----
    Run the language server

    Usage: karva server

    Options:
      -h, --help  Print help

    ----- stderr -----
    ");
}

/// `karva testx` (typo of `test`) should suggest the closest subcommand.
#[test]
fn test_unknown_subcommand_suggests_correction() {
    let context = TestContext::new();

    let mut command = context.karva_command_in(context.root());
    command.arg("testx");

    assert_cmd_snapshot!(command, @r"
    success: false
    exit_code: 2
    ----- stdout -----

    ----- stderr -----
    error: unrecognized subcommand 'testx'

      tip: a similar subcommand exists: 'test'

    Usage: karva <COMMAND>

    For more information, try '--help'.
    ");
}

/// `--test-prefix` requires a value.
#[test]
fn test_test_prefix_requires_value() {
    let context = TestContext::with_file("test.py", "def test_1(): pass");

    assert_cmd_snapshot!(context.command().arg("--test-prefix"), @r"
    success: false
    exit_code: 2
    ----- stdout -----

    ----- stderr -----
    error: a value is required for '--test-prefix <TEST_PREFIX>' but none was supplied

    For more information, try '--help'.
    ");
}

/// `--slow-timeout` flags tests whose total duration exceeds the threshold.
/// At `--status-level=slow` the SLOW line precedes the PASS line and the
/// summary picks up a `1 slow` counter.
#[test]
fn test_slow_timeout_emits_slow_line_and_counter() {
    let context = TestContext::with_file(
        "test.py",
        r"
import time

def test_slow():
    time.sleep(0.3)

def test_fast():
    pass
",
    );

    assert_cmd_snapshot!(
        context.command_no_parallel().args([
            "--slow-timeout=0.1",
            "--status-level=slow",
        ]),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            SLOW [TIME] test::test_slow
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped, 1 slow

    ----- stderr -----
    "
    );
}

/// Below `--status-level=slow` the SLOW line is suppressed, but the slow
/// counter still appears in the summary so `--final-status-level=slow` users
/// can elevate the summary independently.
#[test]
fn test_slow_timeout_counter_visible_below_slow_status_level() {
    let context = TestContext::with_file(
        "test.py",
        r"
import time

def test_slow():
    time.sleep(0.3)
",
    );

    assert_cmd_snapshot!(
        context.command_no_parallel().args([
            "--slow-timeout=0.1",
            "--status-level=fail",
        ]),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped, 1 slow

    ----- stderr -----
    "
    );
}

/// A test that completes well under the threshold is not reported as slow
/// and does not bump the counter.
#[test]
fn test_slow_timeout_does_not_flag_fast_tests() {
    let context = TestContext::with_file(
        "test.py",
        r"
def test_fast(): pass
",
    );

    assert_cmd_snapshot!(
        context.command_no_parallel().args([
            "--slow-timeout=60",
            "--status-level=slow",
        ]),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    "
    );
}

#[test]
fn test_slow_timeout_counts_all_retry_attempts() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import os
import time

def test_slow_flaky():
    time.sleep(0.1)
    assert os.environ["KARVA_ATTEMPT"] == "2"
"#,
    );

    assert_cmd_snapshot!(
        context.command_no_parallel().args([
            "--retry=1",
            "--slow-timeout=0.15",
            "--status-level=slow",
        ]),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
      TRY 1 FAIL [TIME] test::test_slow_flaky
      TRY 2 PASS [TIME] test::test_slow_flaky
            SLOW [TIME] test::test_slow_flaky
    ────────────
         Summary [TIME] 1 test run: 1 passed (1 flaky), 0 skipped, 1 slow
       FLAKY 2/2 [TIME] test::test_slow_flaky

    ----- stderr -----
    "
    );
}

#[test]
fn test_body_errors_are_not_missing_fixtures() {
    let context = TestContext::with_file(
        "test.py",
        r#"
def helper_test_helper_call(value):
    pass

def requires_fixture(function):
    def test_missing(value):
        pass
    return test_missing

@requires_fixture
def test_missing():
    pass

def test_helper_call():
    helper_test_helper_call()

def test_valueerror():
    raise ValueError("test_valueerror() missing 1 required positional argument: 'value'")

def test_typeerror():
    raise TypeError("test_typeerror() missing 1 required positional argument: 'value'")
"#,
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @r#"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 4 tests across 1 worker
           ERROR [TIME] test::test_missing
            FAIL [TIME] test::test_helper_call
            FAIL [TIME] test::test_valueerror
            FAIL [TIME] test::test_typeerror

    failures:

    test::test_helper_call:

    error[test-failure]: Test `test_helper_call` failed
      --> test.py:14:5
       |
    14 | def test_helper_call():
       |     ^^^^^^^^^^^^^^^^
    info: Test failed here
      --> test.py:15:5
       |
    15 |     helper_test_helper_call()
       |     ^^^^^^^^^^^^^^^^^^^^^^^^^
    info: helper_test_helper_call() missing 1 required positional argument: 'value'

    test::test_missing:

    error[missing-fixtures]: Test `test_missing` has missing fixtures
      --> test.py:11:5
       |
    11 | def test_missing():
       |     ^^^^^^^^^^^^
    info: Missing fixtures: `value`

    test::test_typeerror:

    error[test-failure]: Test `test_typeerror` failed
      --> test.py:20:5
       |
    20 | def test_typeerror():
       |     ^^^^^^^^^^^^^^
    info: Test failed here
      --> test.py:21:5
       |
    21 |     raise TypeError("test_typeerror() missing 1 required positional argument: 'value'")
       |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: test_typeerror() missing 1 required positional argument: 'value'

    test::test_valueerror:

    error[test-failure]: Test `test_valueerror` failed
      --> test.py:17:5
       |
    17 | def test_valueerror():
       |     ^^^^^^^^^^^^^^^
    info: Test failed here
      --> test.py:18:5
       |
    18 |     raise ValueError("test_valueerror() missing 1 required positional argument: 'value'")
       |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: test_valueerror() missing 1 required positional argument: 'value'

    ────────────
         Summary [TIME] 4 tests run: 0 passed, 3 failed, 1 error, 0 skipped

    ----- stderr -----
    "#);
}

#[test]
fn runs_pytest_style_classes_with_fixtures_and_parameters() {
    let context = TestContext::with_file(
        "test.py",
        indoc! {r#"
            import karva

            @karva.fixture
            def value():
                return 41

            class TestCheckout:
                def test_total(self, value):
                    assert value + 1 == 42

                @karva.tags.parametrize("number", [1, 2])
                def test_positive(self, number):
                    assert number > 0

            def test_module_level():
                assert True
        "#},
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 3 tests across 1 worker
            PASS [TIME] test::TestCheckout::test_total(value=41)
            PASS [TIME] test::TestCheckout::test_positive(number=1)
            PASS [TIME] test::TestCheckout::test_positive(number=2)
            PASS [TIME] test::test_module_level
    ────────────
         Summary [TIME] 4 tests run: 4 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn selects_a_class_method_and_parameter_case() {
    let context = TestContext::with_file(
        "test.py",
        indoc! {r#"
            import karva

            class TestCheckout:
                @karva.tags.parametrize("number", [1, 2])
                def test_positive(self, number):
                    assert number > 0
        "#},
    );
    assert_cmd_snapshot!(context.command_no_parallel().args(["test.py::TestCheckout::test_positive[1]"]), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::TestCheckout::test_positive(number=2)
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_package_import_defers_fixture_and_assertion_helpers() {
    let context = TestContext::with_files([
        (
            "check_imports.py",
            r#"
import sys
import karva

assert set(karva.__all__) <= set(dir(karva))
for module in ("_builtins", "_approx", "_fixtures.monkeypatch", "_fixtures.recwarn", "_benchmark"):
    assert f"karva.{module}" not in sys.modules

from karva import MockEnv, approx, deprecated_call, warns
from karva import _approx, _builtins
from karva._fixtures import recwarn

assert MockEnv is _builtins.MockEnv
assert approx is _approx.approx
assert deprecated_call is recwarn.deprecated_call
assert warns is recwarn.warns
"#,
        ),
        (
            "test_imports.py",
            r#"
import subprocess
import sys

def test_fresh_import():
    subprocess.run(
        ["uv", "run", "--no-project", "--python", sys.executable, "check_imports.py"],
        check=True,
    )
"#,
        ),
    ]);
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_imports::test_fresh_import
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}
