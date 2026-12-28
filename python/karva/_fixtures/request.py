"""Python-facing objects for the test and fixture request lifecycle."""

from typing import Any

from karva._karva import _FixtureRequestState


class FixtureRequest:
    """The supported context for a running test or parametrized fixture.

    Karva currently exposes fixture identity and the active parameter. Dynamic
    fixture lookup, node mutation, configuration access, and finalizer
    registration remain unsupported compatibility features.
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
