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
