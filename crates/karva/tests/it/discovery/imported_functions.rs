//! Explicit imports retain their local test identity and original source.
use insta_cmd::assert_cmd_snapshot;

use crate::common::TestContext;

const ENABLED: &str = "[tool.pytest.ini_options]\ncollect_imported_tests = true\n";

#[test]
fn imported_functions_use_local_names_and_fixtures() {
    let context = TestContext::with_files([
        ("pyproject.toml", ENABLED),
        (
            "docs_src/tutorial.py",
            r#"
import pytest

@pytest.mark.parametrize("value", [1, 2])
def check(value, client):
    assert client == "importer"

def test_websocket():
    pass

def test_hidden():
    assert False

test_hidden.__test__ = False

@pytest.fixture
def test_fixture():
    assert False
"#,
        ),
        (
            "test_tutorial.py",
            r#"
import pytest
from docs_src.tutorial import check as test_read_main, test_websocket, test_hidden, test_fixture
from docs_src.tutorial import test_websocket as helper

@pytest.fixture
def client():
    return "importer"
"#,
        ),
    ]);
    assert_cmd_snapshot!(context.command_no_parallel().arg("test_tutorial.py"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 3 tests across 1 worker
            PASS [TIME] test_tutorial::test_read_main(value=1, client='importer')
            PASS [TIME] test_tutorial::test_read_main(value=2, client='importer')
            PASS [TIME] test_tutorial::test_websocket
    ────────────
         Summary [TIME] 3 tests run: 3 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn imported_functions_respect_shadowing() {
    let context = TestContext::with_files([
        ("pyproject.toml", ENABLED),
        ("helpers.py", "def test_case(missing):\n    assert False\n"),
        (
            "test_importer.py",
            r#"
from helpers import test_case, test_case as test_removed

test_removed = None

def test_case():
    pass
"#,
        ),
    ]);
    assert_cmd_snapshot!(context.command_no_parallel().arg("test_importer.py"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_importer::test_case
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn imported_functions_report_the_defining_source() {
    let context = TestContext::with_files([
        ("pyproject.toml", ENABLED),
        ("helpers.py", "\n\n\ndef original():\n    assert 1 == 2\n"),
        (
            "test_importer.py",
            "from helpers import original as test_alias\n",
        ),
    ]);
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
            FAIL [TIME] test_importer::test_alias

    failures:

    test_importer::test_alias:

    error[test-failure]: Test `test_alias` failed
     --> helpers.py:4:5
      |
    4 | def original():
      |     ^^^^^^^^
    info: Test failed here
     --> helpers.py:5:5
      |
    5 |     assert 1 == 2
      |     ^^^^^^^^^^^^^

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 failed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn imported_functions_disabled_avoids_duplicates() {
    let context = TestContext::with_files([
        (
            "pyproject.toml",
            "[tool.pytest.ini_options]\ncollect_imported_tests = false\n",
        ),
        ("test_base.py", "def test_case():\n    pass\n"),
        ("test_importer.py", "from test_base import test_case\n"),
    ]);
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_base::test_case
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn imported_functions_expand_anyio_backends() {
    let context = TestContext::with_files([
        ("pyproject.toml", ENABLED),
        (
            "docs_src/app/test_main.py",
            r#"
import pytest

@pytest.mark.anyio
async def test_root():
    pass
"#,
        ),
        (
            "test_tutorial.py",
            "from docs_src.app.test_main import test_root\n",
        ),
    ]);
    assert_cmd_snapshot!(context.command_no_parallel().arg("test_tutorial.py"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_tutorial::test_root(asyncio)
            PASS [TIME] test_tutorial::test_root(trio)
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}
