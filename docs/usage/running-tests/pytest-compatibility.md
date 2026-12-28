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
