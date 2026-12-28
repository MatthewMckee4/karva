"""Drive pytest-style async calls through AnyIO's shared test runner."""

from __future__ import annotations

from contextlib import contextmanager
from functools import partial
from importlib import import_module
from typing import TYPE_CHECKING, Any

if TYPE_CHECKING:
    from collections.abc import Generator, Iterator


def backend_spec(value: object) -> tuple[str, dict[str, Any]]:
    name, options = import_module("anyio.pytest_plugin").extract_backend_and_options(
        value
    )
    if name not in ("asyncio", "trio"):
        msg = f"Unsupported anyio_backend {name!r}. Choose 'asyncio' or 'trio'."
        raise ValueError(msg)
    return name, options


# AnyIO shares one runner across overlapping leases in a worker. Refuse
# conflicting selections before its get_runner silently reuses the first one.
_active: list[tuple[str, dict[str, Any]]] = []


@contextmanager
def _runner(spec: tuple[str, dict[str, Any]]) -> Generator[Any, None, None]:
    name, options = spec
    if _active and _active[0] != spec:
        msg = (
            f"Cannot select anyio_backend {name!r} while a fixture holds "
            f"{_active[0][0]!r} with different backend settings"
        )
        raise RuntimeError(msg)
    with import_module("anyio.pytest_plugin").get_runner(name, options) as runner:
        _active.append(spec)
        try:
            yield runner
        finally:
            _active.pop()


def run_fixture(
    backend: object,
    function: Any,
    instance: object,
    kwargs: dict[str, Any],
    generator: bool,
) -> Iterator[Any]:
    """Keep the lease until Karva finalizes the fixture at its declared scope."""
    with _runner(backend_spec(backend)) as runner:
        if instance is not None:
            function = partial(function, instance)
        if generator:
            yield from runner.run_asyncgen_fixture(function, kwargs)
        else:
            yield runner.run_fixture(function, kwargs)


def run_test(
    spec: tuple[str, dict[str, Any]],
    function: Any,
    kwargs: dict[str, Any] | None,
    seconds: float | None,
) -> object:
    result = None

    async def invoke() -> None:
        nonlocal result
        if seconds is None:
            result = await function(**(kwargs or {}))
        else:
            with import_module("anyio").fail_after(seconds):
                result = await function(**(kwargs or {}))

    with _runner(spec) as runner:
        runner.run_test(invoke, {})
    return result
