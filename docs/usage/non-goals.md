# Project Non-Goals

Karva does not plan to support the features below.
Other pytest features may also be unsupported; absence from this list does
not mean support is planned.

## Class-Based Tests

Karva runs [pytest-style test methods](writing-tests/tests.md#test-classes).
It does not implement `unittest.TestCase` or xUnit setup and teardown hooks.
Use fixtures for setup and cleanup.

## Pytest Request Internals

Karva will not expose pytest's `request` fixture or the `FixtureRequest` API.

Unsupported patterns include:

- `request.param`
- `request.getfixturevalue(...)`
- `request.addfinalizer(...)`
- `request.node`, `request.config`, and other pytest collection internals
- `pytestconfig`
- `pytest_generate_tests`

Use explicit fixture dependencies, generator fixtures, and normal configuration
inputs instead:

```py title="test_database.py"
import karva


@karva.fixture
def database():
    db = connect()
    yield db
    db.close()


def test_query(database):
    assert database.query("select 1") == 1
```

## Pytest Plugin Compatibility

Karva does not support pytest plugins or hooks. Common plugin features may
be built into Karva directly.
