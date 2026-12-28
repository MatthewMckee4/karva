//! Integration coverage for pytest-style test classes.

use insta_cmd::assert_cmd_snapshot;
use rstest::rstest;

use crate::common::TestContext;

#[test]
fn class_instances_are_fresh_for_each_parameter() {
    let context = TestContext::with_file(
        "test_classes.py",
        r#"
import pytest

class TestCounter:
    @pytest.mark.parametrize("value", [1, 2, 3])
    def test_fresh_instance(self, value):
        assert not hasattr(self, "seen")
        self.seen = value
"#,
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_classes::TestCounter::test_fresh_instance(value=1)
            PASS [TIME] test_classes::TestCounter::test_fresh_instance(value=2)
            PASS [TIME] test_classes::TestCounter::test_fresh_instance(value=3)
    ────────────
         Summary [TIME] 3 tests run: 3 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn class_fixtures_bind_to_the_test_instance() {
    let context = TestContext::with_file(
        "test_classes.py",
        r#"
import pytest

class TestFixtures:
    def setup_method(self):
        self.prefix = "ready"

    def teardown_method(self):
        assert self.finished

    @pytest.fixture(autouse=True)
    def setup(self):
        assert self.prefix == "ready"

    @pytest.fixture
    def value(self, tmp_path):
        assert tmp_path.is_dir()
        return self.prefix + "!"

    def test_uses_fixture(self, value):
        assert value.startswith("ready!")
        assert self.prefix == "ready"
        self.finished = True
"#,
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_classes::TestFixtures::test_uses_fixture(value='ready!')
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[rstest]
fn non_function_class_fixtures_use_a_retained_class_instance(
    #[values("module", "class")] scope: &str,
) {
    let context = TestContext::with_file(
        "test_classes.py",
        format!(
            r#"
import pytest

owners = []

class TestModuleFixture:
    @pytest.fixture(scope="{scope}", autouse=True)
    def owner(self, request):
        owners.append((self, request.scope))
        return None

    @pytest.fixture(scope="{scope}")
    def other(self, request):
        owners.append((self, request.scope))
        return None

    def test_first(self, owner):
        assert owners[0][0] is not self
        assert owners[0][1] == "{scope}"
        assert owners[0][0].__class__ is TestModuleFixture

    def test_second(self, owner, other):
        assert owners[0][0] is not self
        assert owners[0][0] is owners[1][0]
        assert len(owners) == 2
        assert owners[0][0].__class__ is TestModuleFixture

class TestOtherModuleFixture:
    @pytest.fixture(scope="{scope}", autouse=True)
    def owner(self, request):
        owners.append((self, request.scope))
        return None

    def test_owner_is_not_shared(self, owner):
        assert len(owners) == 3
        assert owners[-1][0] is not self
        assert owners[-1][1] == "{scope}"
        assert owners[-1][0].__class__ is TestOtherModuleFixture
"#
        ),
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 3 tests across 1 worker
            PASS [TIME] test_classes::TestModuleFixture::test_first(owner=None)
            PASS [TIME] test_classes::TestModuleFixture::test_second(owner=None, other=None)
            PASS [TIME] test_classes::TestOtherModuleFixture::test_owner_is_not_shared(owner=None)
    ────────────
         Summary [TIME] 3 tests run: 3 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn class_fixture_overrides_can_use_the_module_fixture() {
    let context = TestContext::with_file(
        "test_classes.py",
        r#"
import pytest

@pytest.fixture
def value():
    return "module"

class TestFixtures:
    @pytest.fixture
    def value(self, value):
        return value + "-class"

    def test_uses_override(self, value):
        assert value == "module-class"
"#,
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_classes::TestFixtures::test_uses_override(value='module-class')
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn class_fixtures_from_imported_bases_bind_to_the_test_instance() {
    let context = TestContext::new();
    context.write_file(
        "base.py",
        r#"
import pytest

class SharedFixtures:
    @pytest.fixture(autouse=True)
    def setup(self):
        self.value = "from-imported-base"
"#,
    );
    context.write_file(
        "test_classes.py",
        r#"
from base import SharedFixtures

class TestImported(SharedFixtures):
    def test_uses_inherited_fixture(self):
        assert self.value == "from-imported-base"
"#,
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_classes::TestImported::test_uses_inherited_fixture
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn staticmethod_class_fixtures_can_run_without_an_instance_argument() {
    let context = TestContext::with_file(
        "test_classes.py",
        r#"
import pytest

class TestStaticFixture:
    @staticmethod
    @pytest.fixture(autouse=True)
    def setup():
        return "ready"

    def test_runs(self):
        assert True
"#,
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_classes::TestStaticFixture::test_runs
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn module_autouse_runs_before_class_autouse() {
    let context = TestContext::with_file(
        "test_classes.py",
        r#"
import os
import pytest

@pytest.fixture(autouse=True)
def clean_proxy_environ():
    os.environ["KARVA_ORDER"] = "module"
    yield
    assert os.environ["KARVA_ORDER"] == "class"
    os.environ.pop("KARVA_ORDER", None)

class TestProxy:
    @pytest.fixture(autouse=True)
    def no_proxy(self):
        assert os.environ["KARVA_ORDER"] == "module"
        os.environ["KARVA_ORDER"] = "class"

    def test_proxy_order(self):
        assert os.environ["KARVA_ORDER"] == "class"
"#,
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_classes::TestProxy::test_proxy_order
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn class_marks_skip_and_xfail_are_inherited() {
    let context = TestContext::with_file(
        "test_classes.py",
        r#"
import pytest

@pytest.mark.skip(reason="class is disabled")
class TestSkipped:
    def test_never_runs(self):
        assert False

@pytest.mark.xfail(reason="known class failure")
class TestExpected:
    def test_known_failure(self):
        assert False
"#,
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test_classes::TestExpected::test_known_failure
    ────────────
         Summary [TIME] 2 tests run: 1 passed, 1 skipped

    ----- stderr -----
    ");
}

#[test]
fn static_and_class_methods_are_collected() {
    let context = TestContext::with_file(
        "test_classes.py",
        r#"
class TestDescriptors:
    @staticmethod
    def test_static():
        assert True

    @classmethod
    def test_class(cls):
        assert cls.__name__ == "TestDescriptors"
"#,
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test_classes::TestDescriptors::test_static
            PASS [TIME] test_classes::TestDescriptors::test_class
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn duplicate_method_names_keep_class_qualified_ids() {
    let context = TestContext::with_file(
        "test_classes.py",
        r"
class TestAlpha:
    def test_same(self):
        assert True

class TestBeta:
    def test_same(self):
        assert True
",
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test_classes::TestAlpha::test_same
            PASS [TIME] test_classes::TestBeta::test_same
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn async_class_methods_run() {
    let context = TestContext::with_file(
        "test_classes.py",
        r"
import asyncio

class TestAsync:
    async def test_wait(self):
        await asyncio.sleep(0)
        assert True
",
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_classes::TestAsync::test_wait
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn disabled_classes_are_not_collected() {
    let context = TestContext::with_file(
        "test_classes.py",
        r"
class TestDisabled:
    __test__ = False

    def test_never_runs(self):
        assert False

def test_module_function():
    assert True
",
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_classes::test_module_function
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn class_failure_reports_qualified_selector() {
    let context = TestContext::with_file(
        "test_classes.py",
        r"
class TestFailure:
    def test_assertion(self):
        assert 1 == 2
",
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
            FAIL [TIME] test_classes::TestFailure::test_assertion

    failures:

    test_classes::TestFailure::test_assertion:

    error[test-failure]: Test `TestFailure::test_assertion` failed
     --> test_classes.py:3:9
      |
    3 |     def test_assertion(self):
      |         ^^^^^^^^^^^^^^
    info: Test failed here
     --> test_classes.py:4:9
      |
    4 |         assert 1 == 2
      |         ^^^^^^^^^^^^^

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 failed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn classes_run_across_multiple_workers() {
    let context = TestContext::with_file(
        "test_classes.py",
        r"
class TestParallel:
    def test_one(self):
        assert True

    def test_two(self):
        assert True

    def test_three(self):
        assert True

    def test_four(self):
        assert True
",
    );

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

#[test]
fn inherited_methods_and_overrides_use_the_subclass() {
    let context = TestContext::with_file(
        "test_classes.py",
        r"
class Base:
    def test_inherited(this, tmp_path):
        assert this.value == 42
        assert tmp_path.is_dir()
    def test_override(self):
        assert False

class TestChild(Base):
    value = 42
    def test_override(self):
        assert self.value == 42
",
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test_classes::TestChild::test_inherited(tmp_path)
            PASS [TIME] test_classes::TestChild::test_override
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn imported_base_methods_are_collected_and_overrides_are_stable() {
    let context = TestContext::with_files([
        (
            "base.py",
            r"
class Base:
    def test_inherited(self):
        assert True
    def test_override(self):
        assert False
",
        ),
        (
            "test_classes.py",
            r"
from base import Base

class TestChild(Base):
    def test_override(self):
        assert True
    def test_local(self):
        assert True
",
        ),
    ]);
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 3 tests across 1 worker
            PASS [TIME] test_classes::TestChild::test_inherited
            PASS [TIME] test_classes::TestChild::test_override
            PASS [TIME] test_classes::TestChild::test_local
    ────────────
         Summary [TIME] 3 tests run: 3 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn inherited_failure_with_long_base_uses_base_source() {
    let padding = "# padding\n".repeat(200);
    let base =
        format!("{padding}\nclass Base:\n    def test_inherited(self):\n        assert False\n");
    let context = TestContext::with_files([
        ("base.py", base.as_str()),
        (
            "test_classes.py",
            "from base import Base\n\nclass TestChild(Base):\n    pass\n",
        ),
    ]);

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
            FAIL [TIME] test_classes::TestChild::test_inherited

    failures:

    test_classes::TestChild::test_inherited:

    error[test-failure]: Test `TestChild::test_inherited` failed
       --> base.py:203:9
        |
    203 |     def test_inherited(self):
        |         ^^^^^^^^^^^^^^
    info: Test failed here
       --> base.py:204:9
        |
    204 |         assert False
        |         ^^^^^^^^^^^^

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 failed, 0 skipped

    ----- stderr -----
    "
    );
}

#[test]
fn explicitly_enabled_imported_test_classes_run_under_the_importing_module() {
    let context = TestContext::with_files([
        (
            "pyproject.toml",
            "[tool.pytest.ini_options]\ncollect_imported_tests = true\n",
        ),
        (
            "test_base.py",
            "class TestImported:\n    def test_case(self):\n        assert True\n",
        ),
        (
            "test_importer.py",
            "from test_base import TestImported as TestAlias\n",
        ),
    ]);

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test_base::TestImported::test_case
            PASS [TIME] test_importer::TestAlias::test_case
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn imported_test_classes_remain_opt_in() {
    let context = TestContext::with_files([
        (
            "pyproject.toml",
            "[tool.pytest.ini_options]\ncollect_imported_tests = false\n",
        ),
        (
            "test_base.py",
            "class TestImported:\n    def test_case(self):\n        assert True\n",
        ),
        ("test_importer.py", "from test_base import TestImported\n"),
    ]);

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_base::TestImported::test_case
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn setup_teardown_hooks_with_method_argument_work() {
    let context = TestContext::with_file(
        "test_classes.py",
        r#"
class TestSetup:
    def setup_method(self, method):
        self.flag = method.__name__
    def teardown_method(self, method):
        assert method.__name__ == "test_flag"
        self.torn_down = True
    def test_flag(self):
        assert self.flag == "test_flag"
"#,
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_classes::TestSetup::test_flag
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn setup_method_without_optional_method_argument_is_supported() {
    let context = TestContext::with_file(
        "test_classes.py",
        r#"
import pytest

events = []

@pytest.fixture(scope='module')
def module_value():
    events.append('module_setup')
    yield 1
    assert events[-1] == 'method_teardown'
    events.append('module_teardown')

@pytest.fixture
def function_value():
    assert events == ['module_setup', 'method_setup']
    events.append("fixture_setup")
    yield 1
    events.append("fixture_teardown")

class TestSetup:
    def setup_method(self):
        events.append("method_setup")
        self.ready = True
    def teardown_method(self):
        assert events == [
            'module_setup', 'method_setup', 'fixture_setup', 'body', 'fixture_teardown'
        ]
        events.append("method_teardown")
        self.ready = False
    def test_flag(self, module_value, function_value):
        assert self.ready
        assert module_value == 1
        assert function_value == 1
        events.append("body")
"#,
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_classes::TestSetup::test_flag(module_value=1, function_value=1)
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn method_hooks_are_between_autouse_fixture_scopes() {
    let context = TestContext::with_file(
        "test_classes.py",
        r"
import pytest

events = []

@pytest.fixture(scope='module', autouse=True)
def module_value():
    events.append('module_setup')
    yield
    assert events[-1] == 'class_teardown'
    events.append('module_teardown')

@pytest.fixture(scope='class', autouse=True)
def class_value():
    assert events == ['module_setup']
    events.append('class_setup')
    yield
    assert events[-1] == 'method_teardown'
    events.append('class_teardown')

@pytest.fixture(autouse=True)
def function_value():
    assert events[-1] == 'method_setup'
    events.append('function_setup')
    yield
    assert events[-1] == 'body'
    events.append('function_teardown')

class TestSetup:
    def setup_method(self):
        assert events == ['module_setup', 'class_setup']
        events.append('method_setup')
    def teardown_method(self):
        assert events == [
            'module_setup', 'class_setup', 'method_setup', 'function_setup', 'body',
            'function_teardown'
        ]
        events.append('method_teardown')
    def test_order(self):
        assert events == ['module_setup', 'class_setup', 'method_setup', 'function_setup']
        events.append('body')
",
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_classes::TestSetup::test_order
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn setup_method_failure_skips_test_body() {
    let context = TestContext::with_file(
        "test_classes.py",
        r"
class TestSetup:
    def setup_method(self):
        raise RuntimeError('setup failed')
    def test_flag(self):
        raise AssertionError('body must not run')
",
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test_classes::TestSetup::test_flag

    failures:

    test_classes::TestSetup::test_flag:

    error[test-failure]: Test `TestSetup::test_flag` failed
     --> test_classes.py:5:9
      |
    5 |     def test_flag(self):
      |         ^^^^^^^^^
    info: Test failed here
     --> test_classes.py:4:9
      |
    4 |         raise RuntimeError('setup failed')
      |         ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: setup failed

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn unsupported_lifecycle_is_reported() {
    let context = TestContext::with_file(
        "test_classes.py",
        r"
class TestSetup:
    def setup_class(self):
        self.flag = True
    def test_flag(self):
        assert self.flag
",
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
    diagnostics:

    error[failed-to-import-module]: Failed to import python module `test_classes`: test class `TestSetup` uses unsupported xUnit lifecycle method `setup_class`

    ────────────
         Summary [TIME] 0 tests run: 0 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn custom_constructor_is_never_invoked() {
    let context = TestContext::with_file(
        "test_classes.py",
        r#"
class TestConstructor:
    def __init__(self):
        raise RuntimeError("should not run")
    def test_example(self):
        assert False
"#,
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
    diagnostics:

    error[failed-to-import-module]: Failed to import python module `test_classes`: test class `TestConstructor` defines a custom constructor. Move setup into fixtures.

    ────────────
         Summary [TIME] 0 tests run: 0 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn retry_constructs_another_instance() {
    let context = TestContext::with_file(
        "test_classes.py",
        r#"
attempts = []
class TestRetry:
    def test_retry(self):
        assert not hasattr(self, "seen")
        self.seen = True
        attempts.append(self)
        assert len(attempts) == 2
"#,
    );
    assert_cmd_snapshot!(context.command_no_parallel().arg("--retry=1"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
      TRY 1 FAIL [TIME] test_classes::TestRetry::test_retry
      TRY 2 PASS [TIME] test_classes::TestRetry::test_retry
    ────────────
         Summary [TIME] 1 test run: 1 passed (1 flaky), 0 skipped
       FLAKY 2/2 [TIME] test_classes::TestRetry::test_retry

    ----- stderr -----
    ");
}

#[test]
fn overlapping_method_selections_preserve_case_indices() {
    let context = TestContext::with_file(
        "test_classes.py",
        r#"
import pytest

class TestSelected:
    @pytest.mark.parametrize("value", [0, 1, 2])
    def test_case(self, value):
        assert value != 1
"#,
    );
    assert_cmd_snapshot!(context.command_no_parallel().args([
        "test_classes.py::TestSelected::test_case[0]",
        "test_classes.py::TestSelected::test_case[2]",
        "test_classes.py::TestSelected::test_case[0]",
    ]), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_classes::TestSelected::test_case(value=0)
            PASS [TIME] test_classes::TestSelected::test_case(value=2)
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn combines_class_and_method_parameters_without_dropping_cases() {
    let context = TestContext::with_file(
        "test_classes.py",
        r#"
import pytest

@pytest.mark.parametrize("a", [1, 2])
class TestOuter:
    @pytest.mark.parametrize("b", [1, 2, 3])
    def test_nested(self, a, b):
        assert a * b
"#,
    );
    assert_cmd_snapshot!(context.command().args(["--num-workers=2", "--status-level=none"]), @"
    success: true
    exit_code: 0
    ----- stdout -----
    ────────────
         Summary [TIME] 6 tests run: 6 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn inherited_autouse_setup_cannot_be_silently_ignored() {
    let context = TestContext::with_file(
        "test_classes.py",
        r"
import pytest

events = []

class Base:
    @pytest.fixture(autouse=True)
    def reset(self):
        yield
        events.clear()

class TestAffected(Base):
    def test_first(self):
        events.append(1)

    def test_second(self):
        assert not events

class TestOverride(Base):
    reset = None

    def test_unaffected(self):
        assert not events
",
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 3 tests across 1 worker
            PASS [TIME] test_classes::TestAffected::test_first
            PASS [TIME] test_classes::TestAffected::test_second
            PASS [TIME] test_classes::TestOverride::test_unaffected
    ────────────
         Summary [TIME] 3 tests run: 3 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn selectors_in_one_file_keep_independent_case_sets() {
    let context = TestContext::with_file(
        "test_classes.py",
        r#"
import pytest

@pytest.mark.parametrize("value", [0, 1])
def test_function(value):
    assert value == 0

class TestSelected:
    @pytest.mark.parametrize("value", [0, 1])
    def test_case(self, value):
        assert value == 1
"#,
    );
    assert_cmd_snapshot!(context.command_no_parallel().args([
        "test_classes.py::TestSelected::test_case[1]",
        "test_classes.py::test_function[0]",
    ]), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test_classes::test_function(value=0)
            PASS [TIME] test_classes::TestSelected::test_case(value=1)
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn filter_uses_qualified_methods_and_runtime_class_cases() {
    let context = TestContext::with_file(
        "test_classes.py",
        r#"
import pytest

@pytest.mark.parametrize("value", [1, 2])
class TestIncluded:
    def test_value(self, value):
        assert value > 0

@pytest.mark.parametrize("value", [1, 2])
class TestExcluded:
    def test_value(self, value):
        assert False
"#,
    );
    assert_cmd_snapshot!(context.command_no_parallel().args(["-E", "test(~TestIncluded::test_value)"]), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test_classes::TestIncluded::test_value(value=1)
            PASS [TIME] test_classes::TestIncluded::test_value(value=2)
    ────────────
         Summary [TIME] 4 tests run: 2 passed, 2 skipped

    ----- stderr -----
    ");
}
