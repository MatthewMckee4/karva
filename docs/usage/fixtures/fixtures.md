# Fixtures

Fixtures share setup and teardown. Tests request them by argument name.

## Defining Fixtures

Define a fixture using the `@karva.fixture` decorator:

```py title="test.py"
import karva


@karva.fixture
def database_connection():
    return create_connection()


def test_query(database_connection):
    result = database_connection.execute("SELECT 1")
    assert result == 1
```

## Fixture Scopes

Scope controls how long a fixture is shared within each worker.

### Function Scope (Default)

The fixture is created and destroyed for each test function that uses it:

```py title="test.py"
import karva


@karva.fixture
def counter():
    return {"count": 0}


def test_first(counter):
    counter["count"] += 1
    assert counter["count"] == 1


def test_second(counter):
    # Fresh instance, count is 0 again
    assert counter["count"] == 0
```

### Class Scope

The fixture is created once for each test class and reused by that class's
methods. It is torn down after the last method in the class finishes.
Standalone module-level tests each receive their own class-scope lifetime.
Class-scoped values are local to a worker, so parallel workers create separate
instances.

```py title="test.py"
import karva


@karva.fixture(scope="class")
def shared_resource():
    resource = ExpensiveResource()
    yield resource
    resource.close()
```

### Module Scope

The fixture is created once per test module and shared across all tests in that module:

```py title="test.py"
import karva


@karva.fixture(scope="module")
def shared_resource():
    print("Creating resource")
    return ExpensiveResource()
```

### Package Scope

The fixture is created once per package (directory). Each sub-package that contains tests using the fixture receives its own instance.

Consider the following directory structure:

```text
tests/
├── conftest.py
├── unit/
│   └── test_unit.py
└── integration/
    └── test_integration.py
```

```py title="tests/conftest.py"
import karva


@karva.fixture(scope="package")
def package_resource():
    return create_resource()
```

If both `test_unit.py` and `test_integration.py` use `package_resource`, the fixture is instantiated once for `unit/` and once for `integration/`.

### Session Scope

The fixture is created once per worker and shared across its tests:

```py title="conftest.py"
import karva


@karva.fixture(scope="session")
def global_config():
    return load_configuration()
```

### Dynamic Scope

The scope can be determined at runtime using a callable:

```py title="conftest.py"
import karva
import os


def determine_scope(fixture_name: str, config: object) -> str:
    if os.environ.get("CI"):
        return "session"
    return "function"


@karva.fixture(scope=determine_scope)
def adaptive_fixture():
    return create_resource()
```

The callable receives `fixture_name` as a string and `config` (currently `None`).

## The request fixture

Add a `request` argument to a test or fixture to receive a
`karva.FixtureRequest`. It provides the
fixture identity, scope, active fixture names, and the value supplied by
fixture or indirect parametrization.

| Property | Value |
| --- | --- |
| `fixturename`, `fixturenames` | The current fixture name and active fixture names. |
| `scope` | `"function"`, `"class"`, `"module"`, `"package"`, or `"session"`. |
| `param` | The value supplied by fixture or indirect parametrization. The attribute exists only when a value was supplied. |
| `getfixturevalue(name)` | Resolve another fixture by its public name. The value is cached using the fixture's declared scope and participates in dependency teardown. |
| `cls` | The test class or `None` for a standalone test. Available in function and class scopes. |
| `node` | A read-only node with `name`, `nodeid`, `iter_markers()`, and `get_closest_marker()`. |
| `config.getoption(name, default=..., skip=False)` | Look up an explicit value or a local pytest option default. |
| `addfinalizer(callback)` | Register a zero-argument callback for the owning fixture or test attempt. Callbacks run once in reverse registration order. |

`getfixturevalue` is useful when a fixture name is selected at runtime. The
lookup uses the same fixture provider chain as an argument dependency:

```py title="conftest.py"
import karva


@karva.fixture
def backend():
    return "sqlite"


@karva.fixture
def selected_backend(request: karva.FixtureRequest):
    name = "backend"
    return request.getfixturevalue(name)
```

The request's scope is enforced. A module-, package-, or session-scoped
fixture cannot dynamically request a function-scoped fixture. A parametrized
fixture also needs a parameter value supplied by the current test, usually
through indirect parametrization. Requests are valid while the owning test or
fixture is running and fail clearly if retained for later use.

`request.node` provides the current test item to function-scoped fixtures. Its
`name` and `nodeid` include the parametrization ID when one is present. Class-,
module-, and package-scoped fixtures receive the corresponding class, module,
or package node. A module-level test requesting a class-scoped fixture receives
its function node. Session-scoped fixtures receive a node with empty `name` and
`nodeid`.

`request.node.iter_markers()` yields visible markers closest first. Pass a name
to filter them, or use `request.node.get_closest_marker(name)` to get only the
first match.

```py title="test_node.py"
import pytest


@pytest.mark.smoke
def test_health(check_node):
    assert check_node


@pytest.fixture
def check_node(request):
    assert request.node.name == "test_health"
    assert request.node.nodeid == "test_node.py::test_health"
    assert request.node.get_closest_marker("smoke").name == "smoke"
    return True
```

Marker and node mutation remain unsupported.

Both `request.config.getoption` and `pytestconfig.getoption` read defaults from
direct `parser.addoption` calls in local and parent `conftest.py` files.
Flags and destination names can be string literals or module constants assigned
once to a string literal. Karva also recognizes explicit `dest`.
It uses literal strings, numbers, booleans and `None`. Without an explicit
default, `store_true` gives `False` and `store_false` gives `True`.

Karva does not run `pytest_addoption` hooks. For dynamic defaults, conflicting
declarations or plugin options, supply the value with `KARVA_PYTEST_OPTIONS`.
To override a default, set `KARVA_PYTEST_OPTIONS`
to a JSON object before starting Karva.

```console
KARVA_PYTEST_OPTIONS='{"--browser":"firefox","slow":false}' uv run karva test
```

Each worker reads the object on first lookup. Keys must be unique and match
the lookup exactly. For example, `getoption("--browser")` returns `"firefox"`,
while `getoption("browser")` still uses its declared default.

A missing option raises `ValueError` unless you supply a default or pass
`skip=True`. With `skip=True`, missing and null values skip the test unless
you supply a default, which takes precedence.

```py title="test.py"
import karva


@karva.fixture
def temporary_file(request: karva.FixtureRequest, tmp_path):
    path = tmp_path / "result.txt"
    request.addfinalizer(lambda: path.unlink(missing_ok=True))
    return path
```

### Parametrized fixtures

Pass `params` to the fixture decorator and read each value through
`request.param`. Karva runs every test that uses the fixture for each value.
Use `ids` to give the cases readable names.

```py title="test.py"
import karva


@karva.fixture(params=["utf-8", "ascii"])
def encoding(request: karva.FixtureRequest):
    return request.param


def test_encode(encoding):
    assert "hello".encode(encoding) == b"hello"
```

Use [indirect parametrization](../tags/parametrize.md#indirect-parametrization)
to choose the fixture's values for one test.

## Dependent Fixtures

Fixtures request other fixtures by argument name:

```py title="conftest.py"
import karva


@karva.fixture
def base_url():
    return "https://api.example.com"


@karva.fixture
def api_client(base_url):
    return APIClient(base_url)


@karva.fixture
def authenticated_client(api_client):
    api_client.authenticate()
    return api_client
```

```py title="test.py"
def test_api_call(authenticated_client):
    response = authenticated_client.get("/users")
    assert response.status_code == 200
```

## Teardown with Generators

Use generator fixtures to implement teardown logic. Code after `yield` executes after the fixture's scope ends:

```py title="conftest.py"
import karva
import shutil


@karva.fixture
def database():
    db = create_database()
    yield db
    db.close()


@karva.fixture(scope="module")
def temp_directory():
    path = create_temp_dir()
    yield path
    shutil.rmtree(path)
```

## Auto-Use Fixtures

Auto-use fixtures run for tests in their scope without being requested:

```py title="conftest.py"
import karva
import logging


@karva.fixture(auto_use=True)
def setup_logging():
    logging.basicConfig(level=logging.DEBUG)
    yield
    logging.shutdown()
```

```py title="test.py"
def test_something():
    # setup_logging runs automatically before this test
    pass
```

For session setup and teardown:

```py title="conftest.py"
import karva


@karva.fixture(scope="session", auto_use=True)
def database_migrations():
    run_migrations()
    yield
    rollback_migrations()
```

## Use-Fixtures Tag

The `use_fixtures` tag explicitly declares fixture dependencies when no return value is needed:

```py title="conftest.py"
import karva


@karva.fixture
def setup_cache():
    initialize_cache()
    yield
    clear_cache()


@karva.fixture
def seed_data():
    insert_test_data()
```

```py title="test.py"
import karva


@karva.tags.use_fixtures("setup_cache", "seed_data")
def test_cached_query():
    result = query_with_cache()
    assert result is not None
```

## Overriding Fixtures

Fixtures can be overridden in nested directories. The overriding fixture can reference the parent fixture:

```py title="conftest.py"
import karva


@karva.fixture
def username():
    return "default_user"
```

```py title="test_default.py"
def test_default_user(username):
    assert username == "default_user"
```

```py title="admin/conftest.py"
import karva


@karva.fixture
def username(username):
    return f"admin_{username}"
```

```py title="admin/test_admin.py"
def test_admin_user(username):
    assert username == "admin_default_user"
```

## Limitations

See [the request fixture](#the-request-fixture) for contextual properties and methods.
