# Check pytest compatibility

Use `uv run karva check --pytest` to inspect a suite before switching runners.
The check is static. It reads Python source without importing project modules or
executing fixtures.

```sh
uv run karva check --pytest
uv run karva check --pytest tests/test_api.py tests/fixtures
```

Findings include a stable code, source location and an action. The command
returns exit code 1 when it finds a known compatibility gap, which makes it
suitable for a migration check in CI.

The checker reports unsupported class members and `request` attributes,
pytest hooks and `pytest_plugins`. It flags files it cannot parse or decode as UTF-8 and
keeps checking the remaining files.

For literal `request.config.getoption` calls, the checker points to matching
`parser.addoption` declarations in scanned parent or local conftests and possible
plugin modules. Include these files in the scan. Karva does not run
`pytest_addoption` or infer option values.

A clean result means no known static patterns were found. It does not prove a
suite has identical runtime behaviour, and dynamically generated tests and
plugins still need a comparison run.

Keep running pytest while migrating. The checker is read-only and leaves source
files unchanged.

## Run AnyIO tests

Install pytest and AnyIO in the test environment. Karva runs async tests marked
with `pytest.mark.anyio` on asyncio and, when installed, Trio. It also accepts
class and module marks. Each backend has its own case ID.

To run only asyncio, define this fixture in `conftest.py`:

```python
import pytest


@pytest.fixture(scope="module")
def anyio_backend():
    return "asyncio"
```

Return a backend name or a `(name, options)` pair. Tests can request
`anyio_backend_name` and `anyio_backend_options`. Async fixtures share the
runner through teardown. Give `anyio_backend` at least the scope of the
longest-lived async fixture that uses it. Karva uses AnyIO's runner directly
and does not run pytest plugin hooks or enable AnyIO auto mode.

## Use fixtures from an installed plugin

Install the plugin in your test environment, then pass its Python module name.
For example, to use fixtures from `pytest-httpbin` without editing the suite, run

```sh
uv run karva test --fixture-provider pytest_httpbin.plugin
```

Repeat `--fixture-provider` for additional modules or set
`fixture-providers` under `[profile.default.test]` in `karva.toml`. Command-line
providers replace the configured list. The first provider defining a name wins.
Local fixtures take precedence and can request the same name to wrap a provider
fixture.

Karva imports the named modules in test workers. It also reads `pytest_plugins`
from `conftest.py`. It does not automatically load installed pytest entry points
or run plugin hooks.

## Generate parameter cases

Define a synchronous `pytest_generate_tests(metafunc)` in a test module or
`conftest.py`. Karva calls the module hook first, then each enclosing
`conftest.py` from nearest to outermost. Calls to `metafunc.parametrize`
combine with decorator cases and support IDs, case marks and indirect fixtures.

```python
def pytest_generate_tests(metafunc):
    if "backend" in metafunc.fixturenames:
        metafunc.parametrize("backend", ["memory", "disk"], indirect=True)
```

Hooks can inspect `function`, `module`, `cls` and `fixturenames`. Use
`definition.iter_markers(name)` or `definition.get_closest_marker(name)` to
read pytest marks before cases are generated. Fixture names include required
test arguments and fixtures requested with `usefixtures`.
They omit dependencies introduced by other fixtures. Karva does not provide
pytest's configuration object, plugin hooks or hook wrappers.
