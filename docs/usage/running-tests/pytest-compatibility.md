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
