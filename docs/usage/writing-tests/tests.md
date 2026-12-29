# Writing tests

Karva collects module-level Python functions whose names start with `test` by
default. Unless filename patterns apply, Karva searches every `.py` file
under the selected paths and ignores files that contain no tests.

```python title="tests/check_calculator.py"
def test_addition():
    assert 1 + 2 == 3
```

Run the whole project, a directory, a file, or one function:

```bash
uv run karva test
uv run karva test tests/
uv run karva test tests/check_calculator.py
uv run karva test tests/check_calculator.py::test_addition
```

Use `--test-prefix` or `test-function-prefix` in configuration when your suite
uses another naming convention.

## Pytest filename patterns

Run `uv run karva test --pytest-discovery testing/` to search for
`test_*.py` and `*_test.py` at every depth. To make this the project default,
set `pytest-discovery = true` under `[profile.default.test]` in `karva.toml`.

If pytest `testpaths` in `pyproject.toml` names only directories and the project has
neither `karva.toml` nor `[tool.karva]`, Karva uses these filename patterns
automatically. Karva still searches the directories you select. Use
`uv run karva test --pytest-discovery=false` to search all Python files.

Karva automatically uses explicit `python_files` patterns from
`[tool.pytest]` or `[tool.pytest.ini_options]` in `pyproject.toml`, even
without the flag. For example, this replaces both default patterns:

```toml
[tool.pytest.ini_options]
python_files = ["spec_*.py", "*_check.py"]
```

Use `python-files` in Karva's test profile to override these patterns.
Directory filters keep `conftest.py` fixtures available. Naming a file or
function directly bypasses the filename filter.

## Test classes

Group tests in a top-level class whose name starts with `Test`. Each case
gets a fresh instance, including each parametrized case and retry.

```python title="tests/test_checkout.py"
class TestCheckout:
    def test_receipt(self, tmp_path):
        assert tmp_path.is_dir()
```

Run a method with `uv run karva test tests/test_checkout.py::TestCheckout::test_receipt`.
Use `__test__ = False` to exclude a class.

Karva discovers inherited methods from the same file and direct project-local
imports such as `from base import Base`. Function-scoped fixtures defined on
a test class receive the same instance as the test method. Broader fixtures
share a separate instance of the concrete class. Use `scope="class"` to
share a fixture across methods. `setup_class` runs before class fixtures and
`teardown_class` runs after their cleanup. Custom constructors are unsupported.
Class fixtures decorated with `@classmethod` receive the concrete test class.
You can put `@classmethod` above or below `@pytest.fixture`.

### Method setup and teardown

`setup_method` and `teardown_method` run around every test case on the same
fresh instance as the test. They support either the short form with only
`self`, or pytest's optional method argument. Hooks run once for every
parameter case and retry. `setup_method` runs before function-scoped fixtures, while
`teardown_method` runs after function-scoped fixture cleanup, including when the test fails.

```python title="tests/test_checkout.py"
class TestCheckout:
    def setup_method(self, method):
        self.items = []

    def test_add(self, tmp_path):
        self.items.append("apple")
        assert tmp_path.is_dir()

    def teardown_method(self):
        self.items.clear()
```

If setup fails, Karva reports an error and does not run the test body or its
method teardown. A teardown failure is reported with the test result. When the
test body and teardown both fail, Karva retains both diagnostics.

Karva collects imported tests when it infers pytest discovery from directory-only
`testpaths` and there is no `karva.toml` or `[tool.karva]`. Use
`uv run karva test --pytest-discovery=false` to disable both inferred defaults.

Set `collect-imported-tests` in Karva's test settings to control imported tests
independently. It overrides `collect_imported_tests` under `[tool.pytest]` or
`[tool.pytest.ini_options]`. A test can run in both its original module and the
module that imports it. Only explicit project-local `from ... import ...` bindings
are included.
Aliases use the importing module’s name and fixtures. Karva respects local
shadowing and `__test__ = False`.

## unittest classes

You can mix `unittest.TestCase` subclasses with pytest tests.
The class can have any name. Karva collects methods starting with `test`
and runs each on a fresh instance through `TestCase.run`. Use `setUp`,
`tearDown` and `addCleanup` as usual. Test methods take no fixture arguments.

For async tests, subclass `unittest.IsolatedAsyncioTestCase`. Use `asyncSetUp`
and `asyncTearDown` for setup and teardown that need to await a coroutine.
Decorators on async methods should return an `async def` wrapper so unittest
awaits the method.

Karva keeps the module on one worker for module and class hooks and cleanups.
Subtest failures appear together under the parent method. An unexpected
success with `@unittest.expectedFailure` fails the test.

Karva also collects inherited methods from module-level assignments such as
`Backend = Case.make("backend")` when it can find the `@classmethod` in source
and its last statement returns `type(name, bases, namespace)`. The result must
be a subclass of `Case`. Dynamically added methods and custom runners
are unsupported.

## Project and path discovery

With no path arguments, Karva searches upward from the current directory for
`karva.toml` or a `[tool.karva]` table in `pyproject.toml`, then uses that
directory as the project root. If no Karva configuration exists, it uses the
nearest plain `pyproject.toml`, or the current directory when neither exists.
Discovery does not cross a `.git` boundary.

Karva prepends the project root to `sys.path` only if it is missing. To test
an installed package when a local copy has the same name, include both the
installation directory and the project root in `PYTHONPATH`, in that order.

Test files outside Python packages (directories without `__init__.py`) use
pytest-compatible standalone imports: Karva adds the file's
directory to `sys.path` and imports the file by basename. Selectors retain
their project-relative names. If two such files have the same basename, Karva
reports the collision instead of silently importing the wrong file.

Karva respects `.gitignore` files by default. Pass `--no-ignore` to include
Git-ignored Python files, or set `respect-ignore-files = false` under the
profile's `src` configuration.

## Test results

A passing test returns `None`, either explicitly or by reaching the end of the
function. Returning any other value fails the test with a diagnostic; use an
assertion instead.

Generator test functions are rejected before their bodies run. Use
[`@karva.tags.parametrize`](../tags/parametrize.md) to create multiple cases.
Generator fixtures remain supported for setup and teardown.

### Assertion messages when migrating from pytest

Karva captures assertion values for failure reports while preserving Python's
native exceptions. A plain `assert` raises an `AssertionError` with empty
`args` and an empty string message. An explicit assertion message is retained.

Tests that inspect pytest-generated text such as `assert 4 > 5` need to change.
Check the exception type, or supply an explicit message when its text is part
of the behavior you want to test:

```python
import karva


def validate(value):
    assert value > 5, "value must exceed 5"


def test_validation_message():
    with karva.raises(AssertionError, match="value must exceed 5"):
        validate(4)
```

## Async tests and fixtures

Async tests run without a plugin or marker:

```python title="tests/test_service.py"
import asyncio


async def test_service():
    result = await asyncio.sleep(0, result=42)
    assert result == 42
```

Fixtures may also be async functions or async generators. Sync and async tests
can consume either sync or async fixtures:

```python title="tests/test_service.py"
import karva


@karva.fixture
async def service():
    client = await create_client()
    yield client
    await client.close()


def test_sync_code_can_use_async_fixture(service):
    assert service.is_ready()


async def test_async_code_can_use_async_fixture(service):
    assert await service.healthcheck()
```

Async generator fixture teardown is awaited after its consumer finishes, just
like teardown after `yield` in a sync fixture.

### Background tasks

Work started with `asyncio.create_task` runs alongside the test. If it raises
and nothing awaits it, the exception never reaches the test coroutine, so
Python reports it to the event loop instead of propagating it. Karva watches
for those reports and fails the test:

```python title="tests/test_service.py"
import asyncio


async def refresh_cache():
    raise RuntimeError("refresh failed")


async def test_background_refresh():
    asyncio.create_task(refresh_cache())
    await asyncio.sleep(0)
```

```text
error[test-failure]: Test `test_background_refresh` failed
info: Unhandled exception in background task: Task-2: RuntimeError: refresh failed
```

Every unretrieved failure is reported, not only the first. The same watch
covers async fixture setup and teardown, so a task started by a fixture is
attributed to that fixture.

A failure the test deals with itself is not reported. Awaiting the task,
reading `task.exception()`, or collecting it through
`asyncio.gather(..., return_exceptions=True)` all count as handling it. Tasks
still pending when the test returns are cancelled cleanly during shutdown and
do not fail the test:

```python
async def test_handled_background_failure():
    task = asyncio.create_task(refresh_cache())
    with karva.raises(RuntimeError):
        await task
```

## Background threads and unraisable exceptions

Karva reports exceptions that escape a background thread through
`threading.excepthook`, and exceptions that Python cannot propagate normally
through `sys.unraisablehook`, such as failures in `__del__` or weak-reference
callbacks.

Events during a test's fixture setup, call, or function-scoped teardown become
errors on that test. Events outside an active attempt, including imports and
scope-level fixture setup or teardown, become run diagnostics. Every captured
event makes the run fail;
retries, skips, and expected-failure tags cannot hide it. Multiple events are
retained in terminal output and JSON, JSONL, and JUnit reports.

Exceptions caught inside a thread remain handled. `SystemExit` in a thread is
ignored, following Python's normal behavior. Join background threads before
returning from a test so failures are attributed to that test while it is
active.

The hooks are installed before discovery and restored when worker execution
finishes. Unraisable-object diagnostics show callable or type names without
calling user-defined `__repr__` methods.
