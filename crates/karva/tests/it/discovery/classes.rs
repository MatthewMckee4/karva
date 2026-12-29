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
fn class_hooks_run_once_around_all_methods_and_support_inheritance() {
    let context = TestContext::with_file(
        "test_classes.py",
        r#"
events = []

class Base:
    def setup_class(cls):
        events.append("setup:" + cls.__name__)

    def teardown_class(cls):
        events.append("teardown:" + cls.__name__)

class TestHooks(Base):
    def test_first(self):
        events.append("first")

    def test_second(self):
        events.append("second")

def test_hook_order():
    assert events == ["setup:TestHooks", "first", "second", "teardown:TestHooks"]
"#,
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 3 tests across 1 worker
            PASS [TIME] test_classes::TestHooks::test_first
            PASS [TIME] test_classes::TestHooks::test_second
            PASS [TIME] test_classes::test_hook_order
    ────────────
         Summary [TIME] 3 tests run: 3 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn class_hooks_are_not_repeated_for_retries() {
    let context = TestContext::with_file(
        "test_classes.py",
        r#"
import os

setups = 0
teardowns = 0

class TestRetryHooks:
    @classmethod
    def setup_class(cls):
        global setups
        setups += 1

    @classmethod
    def teardown_class(cls):
        global teardowns
        teardowns += 1

    def test_flaky(self):
        assert setups == 1
        if os.environ["KARVA_ATTEMPT"] == "1":
            assert False

def test_after_class():
    assert teardowns == 1
"#,
    );

    assert_cmd_snapshot!(context.command_no_parallel().arg("--retry=1"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
      TRY 1 FAIL [TIME] test_classes::TestRetryHooks::test_flaky
      TRY 2 PASS [TIME] test_classes::TestRetryHooks::test_flaky
            PASS [TIME] test_classes::test_after_class
    ────────────
         Summary [TIME] 2 tests run: 2 passed (1 flaky), 0 skipped
       FLAKY 2/2 [TIME] test_classes::TestRetryHooks::test_flaky

    ----- stderr -----
    ");
}

#[test]
fn skipped_class_does_not_run_class_hooks() {
    let context = TestContext::with_file(
        "test_classes.py",
        r#"
import pytest

events = []

@pytest.mark.skip(reason="disabled")
class TestSkipped:
    @classmethod
    def setup_class(cls):
        events.append("setup")

    @classmethod
    def teardown_class(cls):
        events.append("teardown")

    def test_never_runs(self):
        assert False

def test_hooks_were_not_called():
    assert events == []
"#,
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test_classes::test_hooks_were_not_called
    ────────────
         Summary [TIME] 2 tests run: 1 passed, 1 skipped

    ----- stderr -----
    ");
}

#[test]
fn class_setup_failure_blocks_methods_and_skips_teardown() {
    let context = TestContext::with_file(
        "test_classes.py",
        r#"
class TestBroken:
    @classmethod
    def setup_class(cls):
        raise RuntimeError("class setup failed")

    @classmethod
    def teardown_class(cls):
        raise AssertionError("must not run")

    def test_first(self):
        assert False

    def test_second(self):
        assert False
"#,
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 2 tests across 1 worker
           ERROR [TIME] test_classes::TestBroken::test_first
           ERROR [TIME] test_classes::TestBroken::test_second

    failures:

    test_classes::TestBroken::test_first:
    test_classes::TestBroken::test_second:

    error[class-lifecycle]: Class `<temp_dir>/test_classes.py::TestBroken` setup_class failed: RuntimeError: class setup failed

    ────────────
         Summary [TIME] 2 tests run: 0 passed, 2 errors, 0 skipped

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

    @pytest.fixture(scope="class")
    @staticmethod
    def config():
        return "ready"

    def test_runs(self, config):
        assert config == "ready"
"#,
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
            PASS [TIME] test_classes::TestStaticFixture::test_runs(config='ready')
    ────────────
         Summary [TIME] 1 test run: 1 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn classmethod_class_fixtures_bind_the_class_in_both_decorator_orders() {
    let context = TestContext::with_file(
        "test_classes.py",
        r#"
import pytest

@pytest.fixture(scope="class")
def dep():
    return "dependency"

class TestFixtureFirst:
    @pytest.fixture(scope="class")
    @classmethod
    def owner(cls):
        return cls.__name__

    def test_owner(self, owner):
        assert owner == "TestFixtureFirst"

class TestClassmethodFirst:
    @classmethod
    @pytest.fixture(scope="class")
    def owner(klass, dep):
        return klass.__name__ + ":" + dep

    def test_owner(self, owner):
        assert owner == "TestClassmethodFirst:dependency"
"#,
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test_classes::TestFixtureFirst::test_owner(owner='TestFixtureFirst')
            PASS [TIME] test_classes::TestClassmethodFirst::test_owner(owner='TestClassmethodFirst:depe...')
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn classmethod_class_fixture_failures_report_the_fixture_diagnostic() {
    let context = TestContext::with_file(
        "test_classes.py",
        r#"
import pytest

class TestFailure:
    @pytest.fixture(scope="class")
    @classmethod
    def owner(cls):
        raise RuntimeError("class fixture failed")

    def test_owner(self, owner):
        assert False
"#,
    );

    assert_cmd_snapshot!(context.command_no_parallel(), @r#"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test_classes::TestFailure::test_owner

    failures:

    test_classes::TestFailure::test_owner (requires fixture `owner`):

    error[fixture-failure]: Fixture `owner` failed
     --> test_classes.py:7:9
      |
    7 |     def owner(cls):
      |         ^^^^^
    info: Fixture failed here
     --> test_classes.py:8:9
      |
    8 |         raise RuntimeError("class fixture failed")
      |         ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: class fixture failed

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    "#);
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

#[rstest]
fn imported_test_classes_run_under_the_importing_module(
    #[values(
        "[tool.pytest.ini_options]\ncollect_imported_tests = true\n",
        "[tool.pytest.ini_options]\ntestpaths = ['tests']\n"
    )]
    pyproject: &str,
) {
    let context = TestContext::with_files([
        ("pyproject.toml", pyproject),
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
fn teardown_method_failure_fails_a_passing_test() {
    let context = TestContext::with_file(
        "test_classes.py",
        r"
class TestTeardown:
    def teardown_method(self):
        raise RuntimeError('teardown failed')
    def test_passes(self):
        assert True
",
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test_classes::TestTeardown::test_passes

    failures:

    test_classes::TestTeardown::test_passes:

    error[test-failure]: Test `TestTeardown::test_passes` failed
     --> test_classes.py:5:9
      |
    5 |     def test_passes(self):
      |         ^^^^^^^^^^^
    info: Test failed here
     --> test_classes.py:4:9
      |
    4 |         raise RuntimeError('teardown failed')
      |         ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: teardown failed

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn body_and_teardown_failures_are_both_reported() {
    let context = TestContext::with_file(
        "test_classes.py",
        r"
class TestTeardown:
    def teardown_method(self):
        raise RuntimeError('teardown failed')
    def test_fails(self):
        raise AssertionError('body failed')
",
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
            FAIL [TIME] test_classes::TestTeardown::test_fails

    failures:

    test_classes::TestTeardown::test_fails:

    error[test-failure]: Test `TestTeardown::test_fails` failed
     --> test_classes.py:5:9
      |
    5 |     def test_fails(self):
      |         ^^^^^^^^^^
    info: Test failed here
     --> test_classes.py:6:9
      |
    6 |         raise AssertionError('body failed')
      |         ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: body failed

    error[test-failure]: Test `TestTeardown::test_fails` failed
     --> test_classes.py:5:9
      |
    5 |     def test_fails(self):
      |         ^^^^^^^^^^
    info: Test failed here
     --> test_classes.py:4:9
      |
    4 |         raise RuntimeError('teardown failed')
      |         ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: teardown failed

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 failed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn skipped_class_tests_do_not_run_method_hooks() {
    let context = TestContext::with_file(
        "test_classes.py",
        r"
import pytest

class TestSkipped:
    @pytest.mark.skip(reason='disabled')
    def test_skipped(self):
        raise AssertionError('body must not run')
    def setup_method(self):
        raise AssertionError('setup must not run')
    def teardown_method(self):
        raise AssertionError('teardown must not run')
",
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 skipped

    ----- stderr -----
    ");
}

#[test]
fn pytest_skip_from_setup_method_skips_the_test() {
    let context = TestContext::with_file(
        "test_classes.py",
        r"
import pytest

class TestSkipped:
    def setup_method(self):
        pytest.skip('environment unavailable')
    def teardown_method(self):
        raise AssertionError('teardown must not run')
    def test_skipped(self):
        raise AssertionError('body must not run')
",
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 skipped

    ----- stderr -----
    ");
}

#[test]
fn broader_fixture_failure_skips_method_hooks() {
    let context = TestContext::with_file(
        "test_classes.py",
        r"
import pytest

@pytest.fixture(scope='module')
def module_value():
    raise RuntimeError('module failed')

class TestFailure:
    def setup_method(self):
        raise AssertionError('setup must not run')
    def teardown_method(self):
        raise AssertionError('teardown must not run')
    def test_value(self, module_value):
        raise AssertionError('body must not run')
",
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test_classes::TestFailure::test_value

    failures:

    test_classes::TestFailure::test_value (requires fixture `module_value`):

    error[fixture-failure]: Fixture `module_value` failed
     --> test_classes.py:5:5
      |
    5 | def module_value():
      |     ^^^^^^^^^^^^
    info: Fixture failed here
     --> test_classes.py:6:5
      |
    6 |     raise RuntimeError('module failed')
      |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: module failed

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn function_fixture_failure_still_runs_method_teardown() {
    let context = TestContext::with_file(
        "test_classes.py",
        r"
import pytest

@pytest.fixture
def function_value():
    raise RuntimeError('function failed')

class TestFailure:
    def setup_method(self):
        self.ready = True
    def teardown_method(self):
        assert self.ready
        raise RuntimeError('teardown ran')
    def test_value(self, function_value):
        raise AssertionError('body must not run')
",
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: false
    exit_code: 1
    ----- stdout -----
        Starting 1 test across 1 worker
           ERROR [TIME] test_classes::TestFailure::test_value

    failures:

    test_classes::TestFailure::test_value (requires fixture `function_value`):

    error[fixture-failure]: Fixture `function_value` failed
     --> test_classes.py:5:5
      |
    5 | def function_value():
      |     ^^^^^^^^^^^^^^
    info: Fixture failed here
     --> test_classes.py:6:5
      |
    6 |     raise RuntimeError('function failed')
      |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: function failed

    error[test-failure]: Test `TestFailure::test_value` failed
      --> test_classes.py:14:9
       |
    14 |     def test_value(self, function_value):
       |         ^^^^^^^^^^
    info: Test failed here
      --> test_classes.py:13:9
       |
    13 |         raise RuntimeError('teardown ran')
       |         ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    info: teardown ran

    ────────────
         Summary [TIME] 1 test run: 0 passed, 1 error, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn inherited_and_overridden_method_hooks_use_the_selected_class() {
    let context = TestContext::with_file(
        "test_classes.py",
        r"
class Base:
    def setup_method(self):
        self.value = 'base'
    def teardown_method(self):
        assert self.value in ('base', 'child')
    def test_inherited_hook(self):
        expected = 'base' if type(self).__name__ == 'TestInherited' else 'child'
        assert self.value == expected

class TestInherited(Base):
    pass

class TestChild(Base):
    def setup_method(self):
        self.value = 'child'
    def test_overridden_hook(self):
        assert self.value == 'child'
",
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 3 tests across 1 worker
            PASS [TIME] test_classes::TestInherited::test_inherited_hook
            PASS [TIME] test_classes::TestChild::test_inherited_hook
            PASS [TIME] test_classes::TestChild::test_overridden_hook
    ────────────
         Summary [TIME] 3 tests run: 3 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn method_hooks_run_for_parameter_cases_and_retries() {
    let context = TestContext::with_file(
        "test_classes.py",
        r"
import pytest

attempts = {}

class TestRetry:
    def setup_method(self):
        self.ready = True
    def teardown_method(self):
        self.ready = False
    @pytest.mark.parametrize('value', [1, 2])
    def test_case(self, value):
        assert self.ready
        attempts[value] = attempts.get(value, 0) + 1
        assert attempts[value] == 2
",
    );
    assert_cmd_snapshot!(context.command_no_parallel().arg("--retry=1"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 1 test across 1 worker
      TRY 1 FAIL [TIME] test_classes::TestRetry::test_case(value=1)
      TRY 2 PASS [TIME] test_classes::TestRetry::test_case(value=1)
      TRY 1 FAIL [TIME] test_classes::TestRetry::test_case(value=2)
      TRY 2 PASS [TIME] test_classes::TestRetry::test_case(value=2)
    ────────────
         Summary [TIME] 2 tests run: 2 passed (2 flaky), 0 skipped
       FLAKY 2/2 [TIME] test_classes::TestRetry::test_case(value=1)
       FLAKY 2/2 [TIME] test_classes::TestRetry::test_case(value=2)

    ----- stderr -----
    ");
}

#[test]
fn class_and_method_hooks_run_in_pytest_order() {
    let context = TestContext::with_file(
        "test_classes.py",
        r#"
import pytest

events = []

class TestSetup:
    @classmethod
    def setup_class(cls):
        events.append("class_setup")

    @pytest.fixture(scope="class", autouse=True)
    def shared(self):
        events.append("fixture_setup")
        yield
        events.append("fixture_teardown")

    def setup_method(self):
        events.append("method_setup")

    def test_flag(self):
        assert events == ["class_setup", "fixture_setup", "method_setup"]
        events.append("body")

    def teardown_method(self):
        assert events[-1] == "body"
        events.append("method_teardown")

    @classmethod
    def teardown_class(cls):
        assert events[-1] == "fixture_teardown"
        events.append("class_teardown")

def test_hooks_were_ordered():
    assert events == ["class_setup", "fixture_setup", "method_setup", "body", "method_teardown", "fixture_teardown", "class_teardown"]
"#,
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test_classes::TestSetup::test_flag
            PASS [TIME] test_classes::test_hooks_were_ordered
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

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

#[rstest]
fn configured_class_patterns(
    #[values(
        "[tool.pytest.ini_options]\npython_files = ['test/*test_*.py']\npython_classes = ['*Test', 'Spec']",
        "[tool.pytest]\npython_classes = '*Test Spec'",
        "[tool.pytest.ini_options]\npython_classes = []\n[tool.karva.profile.default.test]\npython-classes = ['*Test', 'Spec']"
    )]
    config: &str,
) {
    let context = TestContext::with_files([
        ("pyproject.toml", config),
        (
            "test/ext/test_classes.py",
            r"
class Base:
    def test_inherited(self): pass

class ParserTest(Base): pass

class SpecParser:
    def test_failure(self): assert False

class TestIgnored:
    def test_default(self): assert False
",
        ),
    ]);
    insta::allow_duplicates! {
        assert_cmd_snapshot!(context.command_no_parallel().arg("."), @"
        success: false
        exit_code: 1
        ----- stdout -----
            Starting 2 tests across 1 worker
                PASS [TIME] test.ext.test_classes::ParserTest::test_inherited
                FAIL [TIME] test.ext.test_classes::SpecParser::test_failure

        failures:

        test.ext.test_classes::SpecParser::test_failure:

        error[test-failure]: Test `SpecParser::test_failure` failed
         --> test/ext/test_classes.py:8:9
          |
        8 |     def test_failure(self): assert False
          |         ^^^^^^^^^^^^
        info: Test failed here
         --> test/ext/test_classes.py:8:5
          |
        8 |     def test_failure(self): assert False
          |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^

        ────────────
             Summary [TIME] 2 tests run: 1 passed, 1 failed, 0 skipped

        ----- stderr -----
        ");
    }
}

#[test]
fn empty_class_patterns_keep_unittest_and_functions() {
    let context = TestContext::with_files([
        (
            "pyproject.toml",
            "[tool.pytest.ini_options]\npython_classes = []",
        ),
        (
            "test_classes.py",
            r"
import unittest

class TestIgnored:
    def test_default(self): assert False

class Parser(unittest.TestCase):
    def test_case(self): pass

def test_function(): pass
",
        ),
    ]);
    assert_cmd_snapshot!(context.command_no_parallel().arg("."), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 2 tests across 1 worker
            PASS [TIME] test_classes::Parser::test_case
            PASS [TIME] test_classes::test_function
    ────────────
         Summary [TIME] 2 tests run: 2 passed, 0 skipped

    ----- stderr -----
    ");
}

#[test]
fn inherited_methods_keep_class_lifetimes_disjoint() {
    let context = TestContext::with_file(
        "test_classes.py",
        r"
events = []

class TestBase:
    @classmethod
    def setup_class(cls):
        assert not events or events[-1] == 'released'
        events.append(cls.__name__)

    def test_first(self):
        assert events[-1] == type(self).__name__

    def test_second(self):
        assert events[-1] == type(self).__name__

    @classmethod
    def teardown_class(cls):
        events.append('released')

class TestZulu(TestBase):
    pass

def documented():
    '''
    >>> 1 + 1
    2
    '''

def test_between_classes():
    assert events == ['TestBase', 'released', 'TestZulu', 'released']

class TestAlpha(TestBase):
    pass
",
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 7 tests across 1 worker
            PASS [TIME] test_classes::TestBase::test_first
            PASS [TIME] test_classes::TestBase::test_second
            PASS [TIME] test_classes::TestZulu::test_first
            PASS [TIME] test_classes::TestZulu::test_second
            PASS [TIME] test_classes::test_between_classes
            PASS [TIME] test_classes::TestAlpha::test_first
            PASS [TIME] test_classes::TestAlpha::test_second
    ────────────
         Summary [TIME] 7 tests run: 7 passed, 0 skipped

    ----- stderr -----
    ");
    assert_cmd_snapshot!(context.command_no_parallel().arg("--doctest-modules"), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 8 tests across 1 worker
            PASS [TIME] test_classes::TestBase::test_first
            PASS [TIME] test_classes::TestBase::test_second
            PASS [TIME] test_classes::TestZulu::test_first
            PASS [TIME] test_classes::TestZulu::test_second
            PASS [TIME] test_classes::doctest:documented
            PASS [TIME] test_classes::test_between_classes
            PASS [TIME] test_classes::TestAlpha::test_first
            PASS [TIME] test_classes::TestAlpha::test_second
    ────────────
         Summary [TIME] 8 tests run: 8 passed, 0 skipped

    ----- stderr -----
    ");
}
