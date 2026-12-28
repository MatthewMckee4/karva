"""Python-facing objects for the test and fixture request lifecycle."""

from collections.abc import Iterable, Mapping
from types import MappingProxyType
from typing import Any

from karva._karva import _FixtureRequestState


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

    def get_closest_marker(self, name: str, default: Any = None) -> Any:
        for marker in self._markers:
            # pytest decorators expose MarkDecorator.mark while Karva markers
            # are already the small read-only marker values above.
            marker = getattr(marker, "mark", marker)
            if getattr(marker, "name", None) == name:
                return marker
        return default


class FixtureRequest:
    """The supported context for a running test or parametrized fixture.

    Karva exposes fixture identity, the active parameter, a read-only node
    identity with closest-marker lookup, dynamic fixture lookup, and fixture
    cleanup registration. Node mutation and configuration access remain
    unsupported compatibility features.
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
