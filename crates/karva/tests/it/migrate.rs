use insta_cmd::assert_cmd_snapshot;

use crate::common::TestContext;

#[test]
fn previews_and_applies_safe_parametrize_migration() {
    let context = TestContext::with_file(
        "test_migrate.py",
        r#"
import pytest

@pytest.mark.parametrize("value", [1, 2])
def test_value(value):
    assert value > 0
"#,
    );

    assert_cmd_snapshot!(
        context
            .karva_command_in(context.root())
            .args(["migrate", "--diff", "test_migrate.py"]),
        @r#"
    success: true
    exit_code: 0
    ----- stdout -----
    --- test_migrate.py
    +++ test_migrate.py
    @@ -1,6 +1,7 @@
     
     import pytest
    +import karva
     
    -@pytest.mark.parametrize("value", [1, 2])
    +@karva.tags.parametrize("value", [1, 2])
     def test_value(value):
         assert value > 0

    ----- stderr -----
    "#
    );
    assert!(
        context
            .read_file("test_migrate.py")
            .contains("@pytest.mark.parametrize")
    );

    assert_cmd_snapshot!(
        context
            .karva_command_in(context.root())
            .args(["migrate", "--fix", "test_migrate.py"]),
        @r###"
    success: true
    exit_code: 0
    ----- stdout -----
    updated test_migrate.py

    ----- stderr -----
    "###
    );
    let migrated = context.read_file("test_migrate.py");
    assert!(migrated.contains("import karva"));
    assert!(migrated.contains("@karva.tags.parametrize"));
    assert!(!migrated.contains("@pytest.mark.parametrize"));

    assert_cmd_snapshot!(
        context
            .karva_command_in(context.root())
            .args(["migrate", "--diff", "test_migrate.py"]),
        @r###"
    success: true
    exit_code: 0
    ----- stdout -----
    no safe migrations found

    ----- stderr -----
    "###
    );

    assert_cmd_snapshot!(
        context
            .karva_command_in(context.root())
            .args(["test", "--num-workers", "1", "test_migrate.py"]),
        @r###"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_migrate::test_value(value=1)
            PASS [TIME] test_migrate::test_value(value=2)
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    "###
    );
}
