use insta_cmd::assert_cmd_snapshot;

use crate::common::TestContext;

#[test]
fn package_absolute_imports_work_without_a_collection_root_init() {
    let context = TestContext::with_files([
        ("tests/test_itsdangerous/__init__.py", ""),
        (
            "tests/test_itsdangerous/test_signer.py",
            "import builtins\n\nbuiltins._karva_package_import_count = getattr(builtins, '_karva_package_import_count', 0) + 1\nVALUE = 'package signer'\nIMPORTS = builtins._karva_package_import_count\n\ndef test_signer_module_was_loaded_once():\n    assert IMPORTS == 1\n",
        ),
        (
            "tests/test_itsdangerous/test_timed.py",
            "from test_itsdangerous.test_signer import VALUE, IMPORTS\n\ndef test_absolute_import():\n    assert VALUE == 'package signer'\n    assert IMPORTS == 1\n",
        ),
        (
            "tests/test_itsdangerous/test_relative.py",
            "from .test_signer import VALUE\n\ndef test_relative_import():\n    assert VALUE == 'package signer'\n",
        ),
        ("other/test_signer.py", "VALUE = 'wrong basename'\n"),
    ]);

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 3 tests across 1 worker
            PASS [TIME] tests.test_itsdangerous.test_relative::test_relative_import
            PASS [TIME] tests.test_itsdangerous.test_signer::test_signer_module_was_loaded_once
            PASS [TIME] tests.test_itsdangerous.test_timed::test_absolute_import
    ────────────
         Summary [TIME] 3 tests run: 3 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn package_import_collision_is_reported() {
    let context = TestContext::with_files([
        (
            "conftest.py",
            "import sys\nsys.path.insert(0, 'other')\nimport test_itsdangerous\n",
        ),
        ("tests/test_itsdangerous/__init__.py", ""),
        (
            "tests/test_itsdangerous/test_timed.py",
            "def test_package_collision():\n    pass\n",
        ),
        ("other/test_itsdangerous/__init__.py", ""),
    ]);

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
    diagnostics:

    error[failed-to-import-module]: Failed to import python module `tests.test_itsdangerous.test_timed`: Package `test_itsdangerous` is already imported from another path

    ────────────
         Summary [TIME] 0 tests run: 0 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn ordinary_root_module_import_behavior_is_unchanged() {
    let context = TestContext::with_files([
        ("helper.py", "VALUE = 42\n"),
        (
            "test_root.py",
            "from helper import VALUE\n\ndef test_root_import():\n    assert VALUE == 42\n",
        ),
    ]);

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_root::test_root_import
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn standalone_test_modules_import_siblings_by_basename() {
    let context = TestContext::with_files([
        (
            "tests/test_standalone.py",
            r"
import sys

def test_standalone_import():
    from test_utils import VALUE
    assert VALUE == 42
    assert __name__ == 'test_standalone'
    assert sys.modules[__name__].test_standalone_import is test_standalone_import
    assert 'tests.test_standalone' not in sys.modules
",
        ),
        ("tests/test_utils.py", "VALUE = 42\n"),
    ]);

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] tests.test_standalone::test_standalone_import
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn standalone_module_basename_collision_is_reported() {
    let context = TestContext::with_files([
        (
            "conftest.py",
            "import sys\nsys.path.insert(0, 'one')\nimport test_shared\n",
        ),
        ("one/test_shared.py", "VALUE = 1\n"),
        ("two/test_shared.py", "def test_two(): pass\n"),
    ]);

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
    diagnostics:

    error[failed-to-import-module]: Failed to import python module `two.test_shared`: Module `test_shared` is already imported from another path

    ────────────
         Summary [TIME] 0 tests run: 0 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn standalone_conftests_keep_project_relative_names() {
    let context = TestContext::with_files([
        (
            "one/conftest.py",
            "import pytest\n\n@pytest.fixture\ndef data():\n    return 'one'\n",
        ),
        (
            "one/test_one.py",
            "def test_one(data):\n    assert data == 'one'\n",
        ),
        (
            "two/conftest.py",
            "import pytest\n\n@pytest.fixture\ndef data():\n    return 'two'\n",
        ),
        (
            "two/test_two.py",
            "def test_two(data):\n    assert data == 'two'\n",
        ),
    ]);

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] one.test_one::test_one(data='one')
            PASS [TIME] two.test_two::test_two(data='two')
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn explicit_pythonpath_order_survives_package_imports() {
    let context = TestContext::with_files([
        ("widget/__init__.py", ""),
        ("installed/widget/__init__.py", ""),
        ("installed/widget/backend.py", "VALUE = 42\n"),
        ("suite/widget/__init__.py", ""),
        ("suite/tests/__init__.py", ""),
        (
            "suite/tests/test_widget.py",
            "from widget.backend import VALUE\n\ndef test_backend():\n    assert VALUE == 42\n",
        ),
    ]);
    let root = context.root();
    let python_path = std::env::join_paths([root.join("installed"), root.join("suite"), root])
        .expect("valid Python path");

    assert_cmd_snapshot!(context.command_no_parallel().env("PYTHONPATH", python_path), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] suite.tests.test_widget::test_backend
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn missing_project_root_still_takes_precedence() {
    let context = TestContext::with_files([
        ("widget/__init__.py", "VALUE = 'local'\n"),
        ("installed/widget/__init__.py", "VALUE = 'installed'\n"),
        (
            "test_widget.py",
            "from widget import VALUE\n\ndef test_local():\n    assert VALUE == 'local'\n",
        ),
    ]);

    assert_cmd_snapshot!(
        context.command_no_parallel().env("PYTHONPATH", context.root().join("installed")),
        @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_widget::test_local
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    "
    );
}
