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
pytest hooks, `pytest_plugins`, and AnyIO's plugin-driven `pytest.mark.anyio`
backend parametrization. It flags files it cannot parse or decode as UTF-8 and
keeps checking the remaining files.

A clean result means no known static patterns were found. It does not prove a
suite has identical runtime behaviour, and dynamically generated tests and
plugins still need a comparison run.

Keep running pytest while migrating. The checker is read-only and leaves source
files unchanged.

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
