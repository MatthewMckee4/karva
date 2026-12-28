"""Adapt local pytest generation hooks to Karva's runtime mark parser."""

from __future__ import annotations

import inspect
from types import SimpleNamespace
from typing import TYPE_CHECKING, Any

if TYPE_CHECKING:
    from collections.abc import Callable, Iterable, Iterator, Sequence
    from types import ModuleType


class _Definition:
    """Marks visible before any cases have been generated."""

    def __init__(self, function: object, cls: type | None, module: ModuleType) -> None:
        self._owners = (function, *cls.__mro__, module) if cls else (function, module)

    def iter_markers(self, name: str | None = None) -> Iterator[Any]:
        for owner in self._owners:
            marks = vars(owner).get("pytestmark", [])
            for item in marks if isinstance(marks, list) else [marks]:
                marker = getattr(item, "mark", item)
                if name is None or marker.name == name:
                    yield marker

    def get_closest_marker(self, name: str, default: Any = None) -> Any:
        return next(self.iter_markers(name), default)


class Metafunc:
    """Per-test state shared by local generation hooks."""

    def __init__(
        self,
        function: Callable[..., Any],
        module: ModuleType,
        cls: type | None,
        names: list[str],
    ) -> None:
        self.definition = _Definition(function, cls, module)
        self.function = function
        self.module = module
        self.cls = cls
        self.fixturenames = list(dict.fromkeys(names))
        self._marks: list[SimpleNamespace] = []

    def parametrize(
        self,
        argnames: str | Sequence[str],
        argvalues: Iterable[Any],
        indirect: bool | Sequence[str] = False,
        ids: Iterable[str | int | None] | Callable[..., Any] | None = None,
        scope: str | None = None,
    ) -> None:
        """Capture each dimension immediately, including one-shot iterators."""
        if not argnames:
            raise ValueError(
                "Karva does not support empty argnames in metafunc.parametrize"
            )
        values = list(argvalues)
        if ids is not None and not callable(ids):
            ids = list(ids)
        self._marks.append(
            SimpleNamespace(
                name="parametrize",
                args=(argnames, values, indirect, ids, scope),
                kwargs={},
            )
        )


def generate(
    function: Callable[..., Any],
    module: ModuleType,
    cls: type | None,
    names: list[str],
    hooks: list[Callable[..., Any]],
) -> list[SimpleNamespace]:
    """Run the module hook first, then conftest hooks from nearest to outermost."""
    metafunc = Metafunc(function, module, cls, names)
    for hook in hooks:
        options = getattr(hook, "pytest_impl", {})
        if any(
            options.get(key)
            for key in ("tryfirst", "trylast", "wrapper", "hookwrapper")
        ):
            raise ValueError("Karva does not support hook ordering or wrappers")
        result = hook(metafunc)
        if inspect.iscoroutine(result):
            result.close()
        if result is not None:
            raise TypeError("expected a synchronous hook returning None")
    return metafunc._marks
