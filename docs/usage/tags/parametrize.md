# Parametrize

`@karva.tags.parametrize` runs a test with each set of inputs, like pytest.

## Basic Usage

```python title="test.py"
import karva


@karva.tags.parametrize("a", [1, 2, 3])
def test_function(a: int):
    assert a > 0
```

Running `uv run karva test` will run `test_function` three times, once for each value of `a`.

## Multiple Variables

Pass multiple argument names and a row of values for each case:

```python title="test.py"
import karva


@karva.tags.parametrize(("a", "b"), [(1, 4), (2, 5), (3, 6)])
def test_function(a: int, b: int):
    assert a > 0 and b > 0
```

Argument names can also be comma-separated: `"a,b"`.

```python title="test.py"
import karva


@karva.tags.parametrize("a,b", [(1, 4), (2, 5), (3, 6)])
def test_function(a: int, b: int):
    assert a > 0 and b > 0
```

## Parametrize with Fixtures

Tests can request fixtures alongside parametrized arguments:

```python title="test.py"
import karva


@karva.fixture
def b() -> int:
    return 1


@karva.tags.parametrize("a", [1, 2])
def test_function(a: int, b: int):
    assert a > 0 and b > 0
```

Each parametrized variant receives the fixture value alongside the parametrized arguments.

## Indirect parametrization

Use `indirect=True` to pass all parameter values to fixtures through
`request.param`. To pass only some values to fixtures, list their names in
`indirect`.

```py title="test.py"
import karva


@karva.fixture
def port(request: karva.FixtureRequest):
    return int(request.param)


@karva.tags.parametrize("port,expected", [("8080", 8080)], indirect=["port"])
def test_port(port, expected):
    assert port == expected
```

If a fixture also declares `params`, the test's indirect values take
precedence. Use `scope` to set the lifetime of an indirect parameter case.

## Multiple Parametrize Tags

Stack decorators to run every combination of their values.

```python title="test.py"
import karva


@karva.tags.parametrize("a", [1, 2])
@karva.tags.parametrize("b", [1, 2])
def test_function(a: int, b: int):
    assert a > 0 and b > 0
```

This runs `test_function` four times with all combinations of `a` and `b`.

## IDs

Pass an iterable of strings or integers to `ids` to name each case. Use `None`
to keep the default name for a case. For example, you can pair `data.items()`
with `ids=data.keys()`.

```python title="test.py"
import karva


@karva.tags.parametrize(
    "card,expected",
    [(valid_card, "paid"), (expired_card, "declined")],
    ids=["valid-card", "expired-card"],
)
def test_checkout(card, expected):
    assert checkout(card) == expected
```

`ids` can also be a function. It is called for each parameter value, and returned
parts are joined with `-`:

```python title="test.py"
import karva


@karva.tags.parametrize(
    "status,expected",
    [("paid", True), ("declined", False)],
    ids=lambda value: value.upper() if isinstance(value, str) else None,
)
def test_status(status, expected):
    assert is_successful(status) is expected
```

IDs combine with `-` when multiple parametrize tags are stacked.

Use `id` on `karva.param` when each row should carry its own name:

```python title="test.py"
import karva


@karva.tags.parametrize(
    "card,expected",
    [
        karva.param(valid_card, "paid", id="valid-card"),
        karva.param(expired_card, "declined", id="expired-card"),
    ],
)
def test_checkout(card, expected):
    assert checkout(card) == expected
```

The ID appears in output and failure reports and provides a stable exact filter:

```console
uv run karva -E 'test(="test::test_checkout(expired-card)")'
```

## Params

You can use `karva.param` (similar to `pytest.param`) to attach tags to individual parameter sets:

```python title="test.py"
import karva


@karva.tags.parametrize(
    "input,expected",
    [
        karva.param(2, 4),
        karva.param(4, 17, tags=(karva.tags.skip,)),
        karva.param(5, 26, tags=(karva.tags.expect_fail,)),
        karva.param(6, 36, tags=(karva.tags.skip(True),)),
        karva.param(7, 50, tags=(karva.tags.expect_fail(True),)),
    ],
)
def test_square(input, expected):
    assert input**2 == expected
```

## Pytest

Karva supports direct and [indirect parameters](#indirect-parametrization) with `@pytest.mark.parametrize`.
An empty iterable generates one skipped case for each combination of the other
parameters. Native `@karva.tags.parametrize` requires at least one case.

For example:

```python title="test.py"
import pytest


@pytest.mark.parametrize("a", [1, 2])
def test_function(a: int):
    assert a > 0
```
