"""Python-facing objects for the test and fixture request lifecycle."""

from typing import Any

from karva._karva import _FixtureRequestState


class FixtureRequest:
    """The supported context for a running test or parametrized fixture.

    Karva exposes fixture identity, the active parameter, and dynamic fixture
    lookup. Node mutation, configuration access, and finalizer registration
    remain separate compatibility features.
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

    def getfixturevalue(self, fixture_name: str) -> Any:
        """Resolve and return a fixture by its public name."""
        return self._state.getfixturevalue(fixture_name)
