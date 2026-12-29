"""Python-facing objects for the test and fixture request lifecycle."""

import json
import os
from collections.abc import Iterable, Iterator, Mapping
from functools import cache
from types import MappingProxyType
from typing import Any

from karva._karva import _FixtureRequestState
from karva._karva import skip as _skip

_MISSING = object()


def _unique_keys(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
    result = dict(pairs)
    if len(result) != len(pairs):
        raise ValueError("duplicate keys")
    return result


@cache
def _options() -> dict[str, Any]:
    """Read explicit option values once per worker, without loading pytest."""
    try:
        options = json.loads(
            os.environ.get("KARVA_PYTEST_OPTIONS", "{}"), object_pairs_hook=_unique_keys
        )
    except ValueError as exc:
        raise ValueError(f"Invalid KARVA_PYTEST_OPTIONS: {exc}") from exc
    if not isinstance(options, dict):
        raise ValueError("KARVA_PYTEST_OPTIONS must be a JSON object")
    return options


class PytestConfig:
    __slots__ = ("_defaults",)

    def __init__(self) -> None:
        self._defaults: dict[str, Any] = {}

    def getoption(self, name: str, default: Any = _MISSING, skip: bool = False) -> Any:
        """Look up an exact name with pytest's default and skip precedence."""
        value = _options().get(name, self._defaults.get(name, _MISSING))
        if value is not _MISSING and not (skip and value is None):
            return value
        if default is not _MISSING:
            return default
        if skip:
            _skip(f"no {name!r} option found")
        raise ValueError(f"no option named {name!r}")


_CONFIG = PytestConfig()


class _Marker:
    """Small immutable marker value returned by ``request.node``."""

    __slots__ = ("_args", "_kwargs", "_name")

    def __init__(
        self,
        name: str,
        args: Iterable[Any] = (),
        kwargs: dict[str, Any] | None = None,
    ) -> None:
        self._name = name
        self._args = tuple(args)
        self._kwargs = MappingProxyType(dict(kwargs or {}))

    @property
    def name(self) -> str:
        return self._name

    @property
    def args(self) -> tuple[Any, ...]:
        return self._args

    @property
    def kwargs(self) -> Mapping[str, Any]:
        return self._kwargs


class _Node:
    """Read-only subset of pytest's test node exposed through a request."""

    __slots__ = ("_markers", "_name", "_nodeid")

    def __init__(self, name: str, nodeid: str, markers: Iterable[Any]) -> None:
        self._name = name
        self._nodeid = nodeid
        self._markers = tuple(markers)

    @property
    def name(self) -> str:
        return self._name

    @property
    def nodeid(self) -> str:
        return self._nodeid

    def iter_markers(self, name: str | None = None) -> Iterator[Any]:
        """Yield visible markers closest first, optionally filtered by name."""
        for marker in self._markers:
            # pytest decorators expose MarkDecorator.mark while Karva markers
            # are already the small read-only marker values above.
            marker = getattr(marker, "mark", marker)
            if name is None or getattr(marker, "name", None) == name:
                yield marker

    def get_closest_marker(self, name: str, default: Any = None) -> Any:
        return next(self.iter_markers(name), default)


class FixtureRequest:
    """The supported context for a running test or parametrized fixture.

    Karva exposes fixture identity, the active parameter, a read-only node
    identity with marker lookup, dynamic fixture lookup, and fixture
    cleanup registration. Configuration access is limited to
    option values through ``config.getoption``.
    """

    param: Any

    def __init__(self, state: _FixtureRequestState) -> None:
        self._state = state

    def __repr__(self) -> str:
        """Return the request owner without exposing object addresses."""
        return f"<FixtureRequest {self.fixturename!r}>"

    @property
    def scope(self) -> str:
        return self._state.scope

    @property
    def fixturename(self) -> str | None:
        return self._state.fixturename

    @property
    def fixturenames(self) -> list[str]:
        return self._state.fixturenames

    @property
    def config(self) -> PytestConfig:
        return _CONFIG

    @property
    def cls(self) -> type | None:
        """The test class for a function- or class-scoped request."""
        return self._state.cls

    @property
    def node(self) -> _Node:
        return _Node(
            self._state.node_name,
            self._state.nodeid,
            self._state.node_markers,
        )

    def getfixturevalue(self, fixture_name: str) -> Any:
        """Resolve and return a fixture by its public name."""
        return self._state.getfixturevalue(fixture_name)

    def addfinalizer(self, finalizer: Any) -> None:
        """Register a zero-argument callback for the owning scope."""
        if not callable(finalizer):
            raise TypeError("finalizer must be callable")
        self._state.add_finalizer(finalizer)
