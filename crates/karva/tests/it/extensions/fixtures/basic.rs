use indoc::{formatdoc, indoc};
use insta::allow_duplicates;
use insta_cmd::assert_cmd_snapshot;
use rstest::rstest;

use crate::common::TestContext;
use crate::extensions::{get_auto_use_kw, get_parametrize_function};

#[rstest]
fn test_shared_dependency_is_initialized_once(#[values("pytest", "karva")] framework: &str) {
    let context = TestContext::with_file(
        "test.py",
        format!(
            r#"
import {framework}

calls = []

@{framework}.fixture
def shared():
    calls.append("setup")
    return []

@{framework}.fixture
def left(shared):
    return shared

@{framework}.fixture
def right(shared):
    return shared

def test_diamond(left, right, shared):
    assert left is right is shared
    assert calls == ["setup"]
"#
        ),
    );

    allow_duplicates! {
        assert_cmd_snapshot!(context.command_no_parallel(), @"
        success: true
        exit_code: 0
        ----- stdout -----
            Starting 1 test across 1 worker
                PASS [TIME] test::test_diamond(left=[], right=[], shared=[])
        ────────────
             Summary [TIME] 1 test run: 1 passed, 0 skipped

        ----- stderr -----
        ");
    }
}

#[test]
fn test_module_fixture_from_root_conftest() {
    let context = TestContext::with_files([
        (
            "conftest.py",
            r"
import karva
@karva.fixture(scope='module')
def x():
    return 1
            ",
        ),
        ("test.py", "def test_1(x): pass"),
    ]);

    assert_cmd_snapshot!(context.command(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_1(x=1)
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_fixture_from_explicit_pytest_plugin_and_local_wrapper() {
    let context = TestContext::with_files([
        (
            "plugin.py",
            r#"
import pytest

@pytest.fixture
def source():
    return "plugin"
"#,
        ),
        (
            "conftest.py",
            r#"
import karva

pytest_plugins = ["plugin"]

@karva.fixture
def source(source):
    return source + "-wrapped"
"#,
        ),
        (
            "test.py",
            r#"
def test_source(source):
    assert source == "plugin-wrapped"
"#,
        ),
    ]);

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_source(source='plugin-wrapped')
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    "
    );
}

#[test]
fn test_pytest_plugin_is_not_loaded_without_explicit_declaration() {
    let context = TestContext::with_files([
        (
            "plugin.py",
            r#"
import pytest

@pytest.fixture
def source():
    return "plugin"
"#,
        ),
        (
            "test.py",
            r#"
def test_source(source):
    assert source == "plugin"
"#,
        ),
    ]);

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test::test_source

    failures:

    test::test_source:

    error[missing-fixtures]: Test `test_source` has missing fixtures
     --> test.py:2:5
      |
    2 | def test_source(source):
      |     ^^^^^^^^^^^
    info: Missing fixtures: `source`

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    "
    );
}

#[test]
fn test_child_conftest_overrides_parent_plugin_fixture() {
    let context = TestContext::with_files([
        (
            "plugin.py",
            r#"
import pytest

@pytest.fixture
def source():
    return "plugin"
"#,
        ),
        (
            "conftest.py",
            r#"
pytest_plugins = ["plugin"]
"#,
        ),
        (
            "child/conftest.py",
            r#"
import karva

@karva.fixture
def source():
    return "child"
"#,
        ),
        (
            "child/test.py",
            r#"
def test_source(source):
    assert source == "child"
"#,
        ),
    ]);

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] child.test::test_source(source='child')
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    "
    );
}

#[test]
fn test_same_name_parent_wrapper_keeps_different_name_dependency() {
    let context = TestContext::with_files([
        (
            "conftest.py",
            r#"
import karva

@karva.fixture
def tmp_path(tmp_path_factory):
    return tmp_path_factory.mktemp("parent")
"#,
        ),
        (
            "child/conftest.py",
            r#"
import karva

@karva.fixture
def tmp_path(tmp_path):
    assert tmp_path.is_dir()
    return "child"
"#,
        ),
        (
            "child/test.py",
            r#"
def test_tmp_path(tmp_path):
    assert tmp_path == "child"
"#,
        ),
    ]);

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] child.test::test_tmp_path(tmp_path='child')
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    "
    );
}

#[test]
fn test_fixture_with_name_parameter() {
    let context = TestContext::with_file(
        "test.py",
        r#"import karva

@karva.fixture(name="fixture_name")
def fixture_1():
    return 1

def test_fixture_with_name_parameter(fixture_name):
    assert fixture_name == 1
"#,
    );

    assert_cmd_snapshot!(context.command(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_fixture_with_name_parameter(fixture_name=1)
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_parent_package_fixture_lives_through_descendant_packages() {
    let context = TestContext::with_files([
        (
            "parent/conftest.py",
            r#"
from pathlib import Path

import karva

LOG = Path("lifecycle.log")
LOG.write_text("")

@karva.fixture(scope="package")
def parent_fixture():
    with LOG.open("a") as stream:
        stream.write("setup\n")
    yield "parent"
    with LOG.open("a") as stream:
        stream.write("teardown\n")
"#,
        ),
        (
            "parent/first/test_first.py",
            r#"
from pathlib import Path

def test_first(parent_fixture):
    assert parent_fixture == "parent"
    assert Path("lifecycle.log").read_text() == "setup\n"
"#,
        ),
        (
            "parent/second/test_second.py",
            r#"
from pathlib import Path

def test_second(parent_fixture):
    assert parent_fixture == "parent"
    assert Path("lifecycle.log").read_text() == "setup\n"
"#,
        ),
    ]);

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] parent.first.test_first::test_first(parent_fixture='parent')
            PASS [TIME] parent.second.test_second::test_second(parent_fixture='parent')
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
    let lifecycle = std::fs::read_to_string(context.root().join("lifecycle.log"))
        .expect("read fixture lifecycle log");
    assert_eq!(lifecycle.lines().collect::<Vec<_>>(), ["setup", "teardown"]);
}

#[test]
fn test_fixture_is_different_in_different_functions() {
    let context = TestContext::with_file(
        "test.py",
        r"import karva

class Testcontext:
    def __init__(self):
        self.x = 1

@karva.fixture
def fixture():
    return Testcontext()

def test_fixture(fixture):
    assert fixture.x == 1
    fixture.x = 2

def test_fixture_2(fixture):
    assert fixture.x == 1
    fixture.x = 2
",
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test::test_fixture(fixture=<test.Testcontext object at...)
            PASS [TIME] test::test_fixture_2(fixture=<test.Testcontext object at...)
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_fixture_from_current_package_session_scope() {
    let context = TestContext::with_files([
        (
            "tests/conftest.py",
            r"
import karva

@karva.fixture(scope='session')
def x():
    return 1
            ",
        ),
        ("tests/test.py", "def test_1(x): pass"),
    ]);

    assert_cmd_snapshot!(context.command(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] tests.test::test_1(x=1)
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_fixture_from_current_package_function_scope() {
    let context = TestContext::with_files([
        (
            "tests/conftest.py",
            r"
import karva
@karva.fixture
def x():
    return 1
            ",
        ),
        ("tests/test.py", "def test_1(x): pass"),
    ]);

    assert_cmd_snapshot!(context.command(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] tests.test::test_1(x=1)
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_finalizer_from_current_package_session_scope() {
    let context = TestContext::with_files([
        (
            "tests/conftest.py",
            r"
import karva

arr = []

@karva.fixture(scope='session')
def x():
    yield 1
    arr.append(1)
            ",
        ),
        (
            "tests/test.py",
            r"
from .conftest import arr

def test_1(x):
    assert len(arr) == 0

def test_2(x):
    assert len(arr) == 0
",
        ),
    ]);

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] tests.test::test_1(x=1)
            PASS [TIME] tests.test::test_2(x=1)
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_finalizer_from_current_package_function_scope() {
    let context = TestContext::with_files([
        (
            "tests/conftest.py",
            r"
import karva

arr = []

@karva.fixture
def x():
    yield 1
    arr.append(1)
            ",
        ),
        (
            "tests/test.py",
            r"
from .conftest import arr

def test_1(x):
    assert len(arr) == 0

def test_2(x):
    assert len(arr) == 1
",
        ),
    ]);

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] tests.test::test_1(x=1)
            PASS [TIME] tests.test::test_2(x=1)
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_discover_pytest_fixture() {
    let context = TestContext::with_files([
        (
            "tests/conftest.py",
            r"
import pytest

@pytest.fixture
def x():
    return 1
",
        ),
        ("tests/test.py", "def test_1(x): pass"),
    ]);

    assert_cmd_snapshot!(context.command(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] tests.test::test_1(x=1)
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[rstest]
fn test_dynamic_fixture_scope_session_scope(#[values("pytest", "karva")] framework: &str) {
    let context = TestContext::with_file(
        "test.py",
        format!(
            r#"
from {framework} import fixture

def dynamic_scope(fixture_name, config):
    assert fixture_name == "x_session"
    assert config is None
    return "session"

@fixture(scope=dynamic_scope)
def x_session():
    return []

def test_1(x_session):
    x_session.append(1)
    assert x_session == [1]

def test_2(x_session):
    x_session.append(2)
    assert x_session == [1, 2]
    "#,
        ),
    );

    allow_duplicates! {
        assert_cmd_snapshot!(context.command_no_parallel(), @"
        success: true
        exit_code: 0
        ----- stdout -----
            Starting 2 tests across 1 worker
                PASS [TIME] test::test_1(x_session=[])
                PASS [TIME] test::test_2(x_session=[1])
        ────────────
             Summary [TIME] 2 tests run: 2 passed, 0 skipped

        ----- stderr -----
        ")
    };
}

#[rstest]
fn test_dynamic_fixture_scope_function_scope(#[values("pytest", "karva")] framework: &str) {
    let context = TestContext::with_file(
        "test.py",
        format!(
            r#"
from {framework} import fixture

def dynamic_scope(fixture_name, config):
    assert fixture_name == "x_function"
    assert config is None
    return "function"

@fixture(scope=dynamic_scope)
def x_function():
    return []

def test_1(x_function):
    x_function.append(1)
    assert x_function == [1]

def test_2(x_function):
    x_function.append(2)
    assert x_function == [2]
    "#,
        ),
    );

    allow_duplicates! {
        assert_cmd_snapshot!(context.command_no_parallel(), @"
        success: true
        exit_code: 0
        ----- stdout -----
            Starting 2 tests across 1 worker
                PASS [TIME] test::test_1(x_function=[])
                PASS [TIME] test::test_2(x_function=[])
        ────────────
             Summary [TIME] 2 tests run: 2 passed, 0 skipped

        ----- stderr -----
        ");
    }
}

#[test]
fn test_fixture_override_in_test_modules() {
    let context = TestContext::with_files([
        (
            "tests/conftest.py",
            r"
import karva

@karva.fixture
def username():
    return 'username'
",
        ),
        (
            "tests/test_1.py",
            r"
import karva

@karva.fixture
def username(username):
    return 'overridden-' + username

def test_username(username):
    assert username == 'overridden-username'
",
        ),
        (
            "tests/test_2.py",
            r"
import karva

@karva.fixture
def username(username):
    return 'overridden-else-' + username

def test_username(username):
    assert username == 'overridden-else-username'
",
        ),
    ]);

    assert_cmd_snapshot!(context.command().arg("--status-level=none"), @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_nearest_conftest_fixture_shadows_outer_fixture() {
    let context = TestContext::with_files([
        (
            "conftest.py",
            r#"
import karva

@karva.fixture
def database():
    return "outer"
"#,
        ),
        (
            "nested/conftest.py",
            r#"
import karva

@karva.fixture
def database(database):
    return "inner-" + database
"#,
        ),
        (
            "nested/test_example.py",
            r#"
def test_database(database):
    assert database == "inner-outer"
"#,
        ),
    ]);

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] nested.test_example::test_database(database='inner-outer')
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[rstest]
fn test_same_name_fixture_overrides_continue_outward(
    #[values("pytest", "karva")] framework: &str,
    #[values("function", "module", "package", "session")] scope: &str,
) {
    let context = TestContext::with_files([
        (
            "conftest.py",
            formatdoc! {r#"
                from {framework} import fixture

                @fixture(scope={scope:?})
                def database():
                    return "root"
            "#},
        ),
        (
            "nested/conftest.py",
            formatdoc! {r#"
                from {framework} import fixture

                @fixture(scope={scope:?})
                def database(database):
                    return "parent-" + database
            "#},
        ),
        (
            "nested/inner/conftest.py",
            formatdoc! {r#"
                from {framework} import fixture

                @fixture(scope={scope:?})
                def database(database):
                    return "inner-" + database
            "#},
        ),
        (
            "nested/inner/test_local.py",
            formatdoc! {r#"
                from {framework} import fixture

                @fixture(scope={scope:?})
                def database(database):
                    return "local-" + database

                def test_database(database):
                    assert database == "local-inner-parent-root"
            "#},
        ),
    ]);
    context.write_file(
        "nested/inner/test_inherited.py",
        indoc! {r#"
            def test_database(database):
                assert database == "inner-parent-root"
        "#},
    );

    assert_cmd_snapshot!(context.command_no_parallel().arg("--status-level=none"), @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_same_named_session_fixtures_do_not_share_values() {
    let context = TestContext::with_files([
        (
            "test_alpha.py",
            r#"
import karva

@karva.fixture(scope="session")
def value():
    return "alpha"

def test_value(value):
    assert value == "alpha"
"#,
        ),
        (
            "test_beta.py",
            r#"
import karva

@karva.fixture(scope="session")
def value():
    return "beta"

def test_value(value):
    assert value == "beta"
"#,
        ),
    ]);

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test_alpha::test_value(value='alpha')
            PASS [TIME] test_beta::test_value(value='beta')
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_test_keyword_default_is_not_a_fixture_request() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import karva

@karva.fixture
def value():
    raise AssertionError("defaulted parameter was resolved as a fixture")

def test_default(value="default"):
    assert value == "default"
"#,
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_default
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_test_positional_only_default_is_not_a_fixture_request() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import karva

@karva.fixture
def value():
    raise AssertionError("defaulted parameter was resolved as a fixture")

def test_default(value="default", /):
    assert value == "default"
"#,
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_default
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_fixture_keyword_default_is_not_a_fixture_request() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import karva

@karva.fixture
def value():
    raise AssertionError("defaulted parameter was resolved as a fixture")

@karva.fixture
def configured(value="default"):
    return value

def test_default(configured):
    assert configured == "default"
"#,
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_default(configured='default')
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_fixture_positional_only_default_is_not_a_fixture_request() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import karva

@karva.fixture
def value():
    raise AssertionError("defaulted parameter was resolved as a fixture")

@karva.fixture
def configured(value="default", /):
    return value

def test_default(configured):
    assert configured == "default"
"#,
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_default(configured='default')
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[rstest]
fn test_fixture_initialization_order(#[values("pytest", "karva")] framework: &str) {
    let context = TestContext::with_file(
        "test.py",
        format!(
            r#"
                    from {framework} import fixture

                    arr = []

                    @fixture(scope="session")
                    def session_fixture() -> int:
                        assert arr == []
                        arr.append(1)
                        return 1

                    @fixture(scope="module")
                    def module_fixture() -> int:
                        assert arr == [1]
                        arr.append(2)
                        return 2

                    @fixture(scope="package")
                    def package_fixture() -> int:
                        assert arr == [1, 2]
                        arr.append(3)
                        return 3

                    @fixture
                    def function_fixture() -> int:
                        assert arr == [1, 2, 3]
                        arr.append(4)
                        return 4

                    def test_all_scopes(
                        session_fixture: int,
                        module_fixture: int,
                        package_fixture: int,
                        function_fixture: int,
                    ) -> None:
                        assert session_fixture == 1
                        assert module_fixture == 2
                        assert package_fixture == 3
                        assert function_fixture == 4
                    "#,
        ),
    );

    allow_duplicates! {
        assert_cmd_snapshot!(context.command(), @"
        success: true
        exit_code: 0
        ----- stdout -----
            Starting 1 test across 1 worker
                PASS [TIME] test::test_all_scopes(session_fixture=1, module_fixture=2, package_fixture=3, function_fixture=4)
        ────────────
             Summary [TIME] 1 test run: 1 passed, 0 skipped

        ----- stderr -----
        ");
    }
}

#[rstest]
fn test_nested_generator_fixture(#[values("pytest", "karva")] framework: &str) {
    let context = TestContext::with_file(
        "test.py",
        format!(
            r"
                from {framework} import fixture

                class Calculator:
                    def add(self, a: int, b: int) -> int:
                        return a + b

                @fixture
                def calculator() -> Calculator:
                    if 1:
                        yield Calculator()
                    else:
                        yield Calculator()

                def test_calculator(calculator: Calculator) -> None:
                    assert calculator.add(1, 2) == 3
                "
        ),
    );

    allow_duplicates! {
        assert_cmd_snapshot!(context.command(), @"
        success: true
        exit_code: 0
        ----- stdout -----
            Starting 1 test across 1 worker
                PASS [TIME] test::test_calculator(calculator=<test.Calculator object at ...)
        ────────────
             Summary [TIME] 1 test run: 1 passed, 0 skipped

        ----- stderr -----
        ");
    }
}

#[rstest]
fn test_fixture_order_respects_scope(
    #[values("pytest", "karva")] framework: &str,
    #[values(false, true)] indirect: bool,
) {
    let auto_use_kw = get_auto_use_kw(framework);
    let (reset_fixture, function_fixture) = if indirect {
        (
            "reset_data",
            "\n@fixture\ndef clean_data(reset_data):\n    return reset_data\n",
        )
    } else {
        ("clean_data", "")
    };
    let context = TestContext::with_file(
        "test.py",
        formatdoc!(
            r"
                from {framework} import fixture

                data = {{}}

                @fixture(scope='module')
                def {reset_fixture}():
                    data.clear()

                @fixture({auto_use_kw}=True)
                def add_data():
                    data.update(value=True)

                def test_value(clean_data):
                    assert data.get('value')
                {function_fixture}
                "
        ),
    );

    allow_duplicates! {
        assert_cmd_snapshot!(context.command(), @"
        success: true
        exit_code: 0
        ----- stdout -----
            Starting 1 test across 1 worker
                PASS [TIME] test::test_value(clean_data=None)
        ────────────
             Summary [TIME] 1 test run: 1 passed, 0 skipped

        ----- stderr -----
        ");
    }
}

#[test]
fn test_fixture_depends_on_fixture_with_finalizer() {
    let context = TestContext::with_file(
        "test_file.py",
        r"
import karva

arr = []

@karva.fixture
def x():
    yield len(arr)
    arr.append(1)

@karva.fixture
def y(x):
    yield x

def test_z(y):
    assert y == len(arr)
            ",
    );

    assert_cmd_snapshot!(context.command(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_file::test_z(y=0)
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_pytest_named_fixture() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import pytest

@pytest.fixture(name="custom_name")
def original_name():
    return 42

def test_named_fixture(custom_name):
    assert custom_name == 42
"#,
    );

    assert_cmd_snapshot!(context.command(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_named_fixture(custom_name=42)
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_function_scoped_fixture_isolated_per_test() {
    let context = TestContext::with_file(
        "test.py",
        r"
import karva

@karva.fixture
def make_subdir(tmp_path):
    def _make(name):
        d = tmp_path / name
        d.mkdir()
        return d
    return _make

def test_first(make_subdir):
    d = make_subdir('subdir')
    assert d.exists()

def test_second(make_subdir):
    # Fresh tmp_path per test — mkdir on same name must not raise FileExistsError
    d = make_subdir('subdir')
    assert d.exists()

def test_third(make_subdir):
    d = make_subdir('subdir')
    assert d.exists()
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

#[test]
fn test_pytest_fixture_imported_into_conftest() {
    let context = TestContext::with_files([
        ("mypackage/__init__.py", ""),
        (
            "mypackage/fixtures.py",
            r"
import pytest

@pytest.fixture
def invoke():
    return 'invoked'
",
        ),
        ("conftest.py", "from mypackage.fixtures import invoke"),
        (
            "test_invoke.py",
            "def test_invoke(invoke): assert invoke == 'invoked'",
        ),
    ]);

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_invoke::test_invoke(invoke='invoked')
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[rstest]
fn test_module_fixture_bindings(#[values("pytest", "karva")] framework: &str) {
    let context = TestContext::with_files([
        (
            "suite/shared.py",
            format!(
                r#"
import {framework}

def fixture_value():
    return 0

@{framework}.fixture
def fixture_value():
    yield 42

scope_calls = 0

def named_scope(*, fixture_name, config):
    global scope_calls
    scope_calls += 1
    assert scope_calls == 1
    return "function"

@{framework}.fixture(name="explicit", scope=named_scope)
def named_value():
    return 7
"#
            ),
        ),
        (
            "suite/test_direct.py",
            "
from shared import fixture_value, named_value as renamed

same_fixture = renamed
probes = []

class Helper:
    def __call__(self):
        pass

    def __getattr__(self, name):
        probes.append(name)
        raise AttributeError(name)

helper = Helper()

def test_direct(fixture_value, explicit):
    assert fixture_value == 42
    assert explicit == 7
    assert probes == []
"
            .to_string(),
        ),
        (
            "suite/test_assignment.py",
            format!(
                "
import {framework}
from shared import fixture_value as imported

@{framework}.fixture
def fixture_value():
    return 0

fixture_value = imported
alias = imported

@{framework}.fixture
def local():
    return 0

if True:
    def local():
        yield 8

local = {framework}.fixture(local)

def test_assignment(fixture_value, alias, local):
    assert fixture_value == alias == 42
    assert local == 8
"
            ),
        ),
        (
            "external.py",
            format!(
                r#"
import sys
import {framework}

def scope(*, fixture_name, config):
    sys.modules["test_attribute"].scope_seen = True
    return "function"

@{framework}.fixture(scope=scope)
def external_value():
    return 42
"#
            ),
        ),
        (
            "suite/test_attribute.py",
            "
import external

alias = external.external_value

def test_attribute(alias):
    assert scope_seen
    assert alias == 42
"
            .to_string(),
        ),
        (
            "suite/test_shadowed.py",
            "
from shared import fixture_value

fixture_value = 42

def test_shadowed(fixture_value):
    pass
"
            .to_string(),
        ),
    ]);

    let mut command = context.command_no_parallel();
    command
        .current_dir(context.root().join("suite"))
        .env("PYTHONPATH", context.root());

    allow_duplicates! {
        assert_cmd_snapshot!(command, @"
        success: false
        exit_code: 1
        ----- stdout -----
            Starting 4 tests across 1 worker
                PASS [TIME] test_assignment::test_assignment(fixture_value=42, alias=42, local=8)
                PASS [TIME] test_attribute::test_attribute(alias=42)
                PASS [TIME] test_direct::test_direct(fixture_value=42, explicit=7)
               ERROR [TIME] test_shadowed::test_shadowed

        failures:

        test_shadowed::test_shadowed:

        error[missing-fixtures]: Test `test_shadowed` has missing fixtures
         --> test_shadowed.py:6:5
          |
        6 | def test_shadowed(fixture_value):
          |     ^^^^^^^^^^^^^
        info: Missing fixtures: `fixture_value`

        ────────────
             Summary [TIME] 4 tests run: 3 passed, 1 error, 0 skipped

        ----- stderr -----
        ");
    }
}

#[test]
fn test_fixture_wrapped_by_callable_does_not_probe_wrapper_metadata() {
    let context = TestContext::with_file(
        "test_wrapped.py",
        r#"
import karva

probes = []

class Wrapper:
    __name__ = "value"

    def __init__(self, function):
        self.function = function

    def __call__(self):
        return self.function()

    def __getattribute__(self, name):
        if name in ("__module__", "__name__", "__qualname__", "__code__"):
            probes.append(name)
        return super().__getattribute__(name)

@karva.fixture
@Wrapper
def value():
    return 42

probes.clear()

def test_value(value):
    assert value == 42
    assert probes == []
"#,
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_wrapped::test_value(value=42)
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn test_config_try_import_fixtures() {
    let context = TestContext::with_files([
        (
            "pyproject.toml",
            r"
[tool.karva.profile.default.test]
try-import-fixtures = true
",
        ),
        (
            "fixtures.py",
            r#"
import karva

@karva.fixture
def imported_fixture():
    return "imported"
"#,
        ),
        (
            "test_imported_fixture.py",
            r#"
from fixtures import imported_fixture

def test_uses_imported_fixture(imported_fixture):
    assert imported_fixture == "imported"
"#,
        ),
    ]);

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_imported_fixture::test_uses_imported_fixture(imported_fixture='imported')
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
#[cfg(unix)]
fn test_imported_fixture_missing_source_is_reported() {
    let context = TestContext::with_files([
        ("mypackage/__init__.py", ""),
        (
            "mypackage/fixtures.py",
            r"
import pytest

@pytest.fixture
def invoke():
    return 'invoked'
",
        ),
        (
            "conftest.py",
            r"from pathlib import Path

from mypackage.fixtures import invoke

Path(__file__).with_name('mypackage').joinpath('fixtures.py').unlink()
",
        ),
        (
            "test_invoke.py",
            "def test_invoke(invoke): assert invoke == 'invoked'",
        ),
    ]);

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test_invoke::test_invoke

    failures:

    test_invoke::test_invoke:

    error[missing-fixtures]: Test `test_invoke` has missing fixtures
     --> test_invoke.py:1:5
      |
    1 | def test_invoke(invoke): assert invoke == 'invoked'
      |     ^^^^^^^^^^^
    info: Missing fixtures: `invoke`

    diagnostics:

    error[failed-to-discover-imported-fixture]: Failed to discover imported fixture `invoke` from `<temp_dir>/mypackage/fixtures.py`: failed to open file `<temp_dir>/mypackage/fixtures.py`: No such file or directory (os error 2)

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    ");
}

/// Fixtures from one provider keep their own source locations, including repeated names.
#[test]
fn test_fixtures_imported_from_one_module_report_their_own_locations() {
    let context = TestContext::with_files([
        (
            "shared.py",
            r"
import karva

@karva.fixture
def first():
    raise ValueError('first')

@karva.fixture
def repeated():
    raise ValueError('unused')

@karva.fixture
def repeated():
    raise ValueError('repeated')
",
        ),
        ("conftest.py", "from shared import *"),
        (
            "test_shared.py",
            r"
def test_first(first): pass

def test_repeated(repeated): pass
",
        ),
        (
            "test_direct.py",
            r"
from shared import first as renamed

def test_renamed(renamed): pass
",
        ),
    ]);

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 3 tests across 1 worker
           ERROR [TIME] test_direct::test_renamed
           ERROR [TIME] test_shared::test_first
           ERROR [TIME] test_shared::test_repeated

    failures:

    test_direct::test_renamed (requires fixture `renamed`):

    error[fixture-failure]: Fixture `renamed` failed
     --> shared.py:5:5
      |
    5 | def first():
      |     ^^^^^
    info: Fixture failed here
     --> shared.py:6:5
      |
    6 |     raise ValueError('first')
      |     ^^^^^^^^^^^^^^^^^^^^^^^^^
    info: first

    test_shared::test_first (requires fixture `first`):

    error[fixture-failure]: Fixture `first` failed
     --> shared.py:5:5
      |
    5 | def first():
      |     ^^^^^
    info: Fixture failed here
     --> shared.py:6:5
      |
    6 |     raise ValueError('first')
      |     ^^^^^^^^^^^^^^^^^^^^^^^^^
    info: first

    test_shared::test_repeated (requires fixture `repeated`):

    error[fixture-failure]: Fixture `repeated` failed
      --> shared.py:13:5
       |
    13 | def repeated():
       |     ^^^^^^^^
    info: Fixture failed here
      --> shared.py:14:5
       |
    14 |     raise ValueError('repeated')
       |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: repeated

    ────────────
         Summary [TIME] 3 tests run: 0 passed, 3 errors, 0 skipped

    ----- stderr -----
    ");
}

/// A provider rewritten between imports is located in its new source, not the earlier parse.
#[test]
fn test_imported_fixture_provider_rewritten_during_discovery() {
    let context = TestContext::with_files([
        (
            "shared.py",
            r"
import karva

@karva.fixture
def value():
    return 'original'
",
        ),
        ("conftest.py", "from shared import value"),
        (
            "test_rewrite.py",
            r"
import importlib
from pathlib import Path

import shared

Path(shared.__file__).write_text('''
import karva

# This provider has moved.

@karva.fixture
def replacement():
    raise ValueError('replacement')
''')
importlib.invalidate_caches()
importlib.reload(shared)

from shared import replacement

def test_original(value): assert value == 'original'

def test_replacement(replacement): pass
",
        ),
    ]);

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test_rewrite::test_original(value='original')
           ERROR [TIME] test_rewrite::test_replacement

    failures:

    test_rewrite::test_replacement (requires fixture `replacement`):

    error[fixture-failure]: Fixture `replacement` failed
     --> shared.py:7:5
      |
    7 | def replacement():
      |     ^^^^^^^^^^^
    info: Fixture failed here
     --> shared.py:8:5
      |
    8 |     raise ValueError('replacement')
      |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: replacement

    ────────────
         Summary [TIME] 2 tests run: 1 passed, 1 error, 0 skipped

    ----- stderr -----
    ");
}

#[rstest]
fn test_fixture_basic(#[values("pytest", "karva")] framework: &str) {
    let context = TestContext::with_file(
        "test.py",
        format!(
            r"
                import {framework}

                @{framework}.fixture
                def my_fixture():
                    return 'value'

                def test_with_fixture(my_fixture):
                    assert my_fixture == 'value'
"
        ),
    );

    allow_duplicates! {
        assert_cmd_snapshot!(context.command(), @"
        success: true
        exit_code: 0
        ----- stdout -----
            Starting 1 test across 1 worker
                PASS [TIME] test::test_with_fixture(my_fixture='value')
        ────────────
             Summary [TIME] 1 test run: 1 passed, 0 skipped

        ----- stderr -----
        ");
    }
}

#[rstest]
fn test_fixture_in_conftest(#[values("pytest", "karva")] framework: &str) {
    let context = TestContext::with_files([
        (
            "conftest.py",
            format!(
                r"
                    import {framework}

                    @{framework}.fixture
                    def number_fixture():
                        return 42
                "
            )
            .as_str(),
        ),
        (
            "test.py",
            r"
                    def test_with_number(number_fixture):
                        assert number_fixture == 42
                ",
        ),
    ]);

    allow_duplicates! {
        assert_cmd_snapshot!(context.command(), @"
        success: true
        exit_code: 0
        ----- stdout -----
            Starting 1 test across 1 worker
                PASS [TIME] test::test_with_number(number_fixture=42)
        ────────────
             Summary [TIME] 1 test run: 1 passed, 0 skipped

        ----- stderr -----
        ");
    }
}

#[rstest]
fn test_fixture_with_multiple_fixtures(#[values("pytest", "karva")] framework: &str) {
    let context = TestContext::with_file(
        "test.py",
        format!(
            r"
                import {framework}

                @{framework}.fixture
                def number():
                    return 100

                @{framework}.fixture
                def letter():
                    return 'X'

                def test_combination(number, letter):
                    assert number == 100
                    assert letter == 'X'
"
        ),
    );

    allow_duplicates! {
        assert_cmd_snapshot!(context.command(), @"
        success: true
        exit_code: 0
        ----- stdout -----
            Starting 1 test across 1 worker
                PASS [TIME] test::test_combination(number=100, letter='X')
        ────────────
             Summary [TIME] 1 test run: 1 passed, 0 skipped

        ----- stderr -----
        ");
    }
}

#[rstest]
fn test_fixture_with_test_parametrize(#[values("pytest", "karva")] framework: &str) {
    let parametrize = get_parametrize_function(framework);
    let context = TestContext::with_file(
        "test.py",
        format!(
            r"
                import {framework}

                @{framework}.fixture
                def fixture_value():
                    return 'fixture_value'

                @{parametrize}('test_param', [10, 20])
                def test_both(fixture_value, test_param):
                    assert fixture_value == 'fixture_value'
                    assert test_param in [10, 20]
"
        ),
    );

    allow_duplicates! {
        assert_cmd_snapshot!(context.command(), @"
        success: true
        exit_code: 0
        ----- stdout -----
            Starting 1 test across 1 worker
                PASS [TIME] test::test_both(fixture_value='fixture_value', test_param=10)
                PASS [TIME] test::test_both(fixture_value='fixture_value', test_param=20)
        ────────────
             Summary [TIME] 2 tests run: 2 passed, 0 skipped

        ----- stderr -----
        ");
    }
}

#[rstest]
fn test_fixture_with_dependency(#[values("pytest", "karva")] framework: &str) {
    let context = TestContext::with_file(
        "test.py",
        format!(
            r"
                import {framework}

                @{framework}.fixture
                def base_fixture():
                    return 10

                @{framework}.fixture
                def dependent_fixture(base_fixture):
                    return base_fixture * 100

                def test_dependent(dependent_fixture):
                    assert dependent_fixture == 1000
"
        ),
    );

    allow_duplicates! {
        assert_cmd_snapshot!(context.command(), @"
        success: true
        exit_code: 0
        ----- stdout -----
            Starting 1 test across 1 worker
                PASS [TIME] test::test_dependent(dependent_fixture=1000)
        ────────────
             Summary [TIME] 1 test run: 1 passed, 0 skipped

        ----- stderr -----
        ");
    }
}

/// Large builtin values are only partly rendered, without changing the name,
/// `KARVA_TEST_NAME`, or failure diagnostics.
#[test]
fn test_large_fixture_values_in_names_and_diagnostics() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import os

import karva

@karva.fixture(scope="session")
def rows():
    return []

@karva.fixture(scope="session")
def payload():
    return {"it's": [{"id": i} for i in range(10_000)]}

def test_empty(rows):
    assert os.environ["KARVA_TEST_NAME"] == "test::test_empty(rows=[])"
    rows.append(1)

def test_mutated(rows):
    assert os.environ["KARVA_TEST_NAME"] == "test::test_mutated(rows=[1])"
    rows.extend(range(2, 10_000))

def test_large(rows):
    assert os.environ["KARVA_TEST_NAME"] == "test::test_large(rows=[1, 2, 3, 4, 5, 6, 7, 8, 9,...)"

def test_fails(payload):
    assert False
        "#,
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @r#"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 4 tests across 1 worker
            PASS [TIME] test::test_empty(rows=[])
            PASS [TIME] test::test_mutated(rows=[1])
            PASS [TIME] test::test_large(rows=[1, 2, 3, 4, 5, 6, 7, 8, 9,...)
            FAIL [TIME] test::test_fails(payload={"it's": [{'id': 0}, {'id':...)

    failures:

    test::test_fails(payload={"it's": [{'id': 0}, {'id':...):

    error[test-failure]: Test `test_fails` failed
      --> test.py:25:5
       |
    25 | def test_fails(payload):
       |     ^^^^^^^^^^
    info: Test ran with arguments:
    info:   `payload`: `{"it's": [{'id': 0}, {'id':...`
    info: Test failed here
      --> test.py:26:5
       |
    26 |     assert False
       |     ^^^^^^^^^^^^

    ────────────
         Summary [TIME] 4 tests run: 3 passed, 1 failed, 0 skipped

    ----- stderr -----
    "#);
}

/// Names do not render elements past the cut, so those elements cannot fail a
/// test or change its snapshot filename. Parametrization still renders its
/// default ids completely, which reports the run diagnostic.
#[test]
fn test_unprintable_element_past_name_cut() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import os

import karva

class Unprintable:
    def __repr__(self):
        raise ValueError("no repr")

ROWS = [*range(100), Unprintable()]

@karva.fixture
def rows():
    return ROWS

def test_fixture(rows):
    assert os.environ["KARVA_TEST_NAME"] == "test::test_fixture(rows=[0, 1, 2, 3, 4, 5, 6, 7, 8,...)"

@karva.tags.parametrize("value", [ROWS])
def test_parameter(value):
    karva.assert_snapshot("text")

@karva.tags.parametrize("value", [[Unprintable(), *range(100)]])
def test_before_cut(value):
    pass
        "#,
    );

    assert_cmd_snapshot!(context.command_no_parallel().arg("--snapshot-update"), @r#"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 3 tests across 1 worker
            PASS [TIME] test::test_fixture(rows=[0, 1, 2, 3, 4, 5, 6, 7, 8,...)
            PASS [TIME] test::test_parameter(value=[0, 1, 2, 3, 4, 5, 6, 7, 8,...)
           ERROR [TIME] test::test_before_cut(value=<unprintable list object>)

    failures:

    test::test_before_cut(value=<unprintable list object>):

    error[unraisable-exception]: Unraisable exception `ValueError`
      --> test.py:24:5
       |
    24 | def test_before_cut(value):
       |     ^^^^^^^^^^^^^^^
    info: Object: `<list object>`
    info: Exception raised here
     --> test.py:8:9
      |
    8 |         raise ValueError("no repr")
      |         ^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: ValueError: no repr

    diagnostics:

    error[unraisable-exception]: Unraisable exception `ValueError`
    info: Object: `<list object>`
    info: Exception raised here
     --> test.py:8:9
      |
    8 |         raise ValueError("no repr")
      |         ^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: ValueError: no repr

    ────────────
         Summary [TIME] 3 tests run: 2 passed, 1 error, 0 skipped

    ----- stderr -----
    "#);

    let snapshots = std::fs::read_dir(context.root().join("snapshots"))
        .expect("read snapshots")
        .map(|entry| entry.expect("read snapshot").file_name())
        .collect::<Vec<_>>();
    assert_eq!(
        snapshots,
        ["test__test_parameter(value=[0, 1, 2, 3, 4, 5, 6, 7, 8,...).snap"]
    );
}

#[test]
fn class_wrapper_continues_through_module_to_conftest() {
    let context = TestContext::with_files([
        (
            "conftest.py",
            indoc! {r#"
            import pytest

            @pytest.fixture
            def value():
                return "base"
        "#},
        ),
        (
            "test_wrapper.py",
            indoc! {r#"
            import pytest

            @pytest.fixture
            def value(value):
                return value + "-module"

            class TestWrapper:
                @pytest.fixture
                def value(self, value):
                    return value + "-class"

                def test_value(self, value):
                    assert value == "base-module-class"
        "#},
        ),
    ]);
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_wrapper::TestWrapper::test_value(value='base-module-class')
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn explicit_fixture_provider_supports_nested_pytest_wrappers() {
    let installed = TestContext::with_files([
        (
            "unrelated-1.dist-info/entry_points.txt",
            "[pytest11]\nunrelated = unrelated\n",
        ),
        (
            "unrelated.py",
            "from pathlib import Path\nPath('unrelated-loaded').touch()",
        ),
        ("servers/__init__.py", ""),
        (
            "servers/plugin.py",
            r#"
import pytest

@pytest.fixture(scope="session")
def httpbin(request):
    yield "server"

@pytest.fixture
def local():
    return "provider"
"#,
        ),
    ]);
    let context = TestContext::with_files([
        (
            "karva.toml",
            "[profile.default.test]\nfixture-providers = ['absent_provider']\n",
        ),
        (
            "tests/conftest.py",
            r#"
import pytest

@pytest.fixture
def httpbin(httpbin):
    return httpbin + "/"

@pytest.fixture
def local():
    return "local"
"#,
        ),
        (
            "tests/test_urls.py",
            r#"
def test_url(httpbin, local):
    assert httpbin == "server/"
    assert local == "local"
"#,
        ),
    ]);

    let mut command = context.command();
    command
        .env("PYTHONPATH", installed.root())
        .args(["--fixture-provider", "servers.plugin"]);
    assert_cmd_snapshot!(command, @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] tests.test_urls::test_url(httpbin='server/', local='local')
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
    assert!(!context.root().join("unrelated-loaded").exists());
}

#[test]
fn configured_fixture_provider_preserves_dependency_cycles() {
    let context = TestContext::with_files([
        (
            "karva.toml",
            "[profile.default.test]\nfixture-providers = ['provider']\n",
        ),
        (
            "provider.py",
            r"
import pytest

@pytest.fixture
def first(second):
    return second

@pytest.fixture
def second(first):
    return first
",
        ),
        ("test.py", "def test_cycle(first): pass"),
    ]);
    assert_cmd_snapshot!(context.command(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test::test_cycle

    failures:

    test::test_cycle:

    error[fixture-cycle]: Fixture dependency cycle detected
     --> provider.py:5:5
      |
    5 | def first(second):
      |     ^^^^^
    info: Fixture `second` requires `first`
     --> provider.py:9:5
      |
    9 | def second(first):
      |     ^^^^^^
    info: first -> second -> first

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn missing_fixture_provider_reports_import_error() {
    let context = TestContext::with_file("test.py", "def test_ok(): pass");
    assert_cmd_snapshot!(context.command().args(["--fixture-provider", "absent_provider"]), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test::test_ok

    diagnostics:

    error[failed-to-import-module]: Failed to import python module `absent_provider`: ModuleNotFoundError: No module named 'absent_provider'

    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn pytest_addopts_supplies_wrapped_fixture() {
    let context = TestContext::with_files([
        (
            "pyproject.toml",
            "[tool.pytest.ini_options]\naddopts = ['-ra', '-p', 'helpers.provider']\n",
        ),
        ("helpers/__init__.py", ""),
        (
            "helpers/provider.py",
            "import pytest\n@pytest.fixture\ndef value(): return 'base'\n",
        ),
        (
            "test_wrapper.py",
            indoc! {r#"
            import pytest

            @pytest.fixture
            def value(value):
                return value + "-wrapped"

            def test_value(value):
                assert value == "base-wrapped"
        "#},
        ),
    ]);
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_wrapper::test_value(value='base-wrapped')
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn pytest_addopts_reports_missing_provider() {
    let context = TestContext::with_files([
        (
            "pyproject.toml",
            "[tool.pytest]\naddopts = ['-p', 'absent_package.provider']\n",
        ),
        ("test_example.py", "def test_example(): pass"),
    ]);
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_example::test_example

    diagnostics:

    error[failed-to-import-module]: Failed to import python module `absent_package.provider`: ModuleNotFoundError: No module named 'absent_package'

    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}
