"""Karva is a Python test framework, written in Rust."""

from importlib import import_module

from karva._importorskip import importorskip
from karva._karva import (
    Command,
    ExceptionInfo,
    FailError,
    RaisesContext,
    SkipError,
    SnapshotMismatchError,
    SnapshotSettings,
    assert_cmd_snapshot,
    assert_json_snapshot,
    assert_snapshot,
    fail,
    fixture,
    karva_run,
    param,
    raises,
    skip,
    snapshot_settings,
    tags,
)

__version__ = "0.0.1-alpha.14"

# Every `karva` command and worker imports this module, so it must stay cheap.
# Type checkers treat this name as true without the cost of importing `typing`.
TYPE_CHECKING = False  # ruff: ignore[non-empty-init-module]

if TYPE_CHECKING:
    from karva._approx import approx
    from karva._benchmark import Benchmark
    from karva._fixtures.mocker import MockerFixture
    from karva._fixtures.monkeypatch import MockEnv
    from karva._fixtures.recwarn import deprecated_call, warns
    from karva._fixtures.request import FixtureRequest


def __getattr__(name: str) -> object:
    match name:
        case "Benchmark":
            module = "karva._benchmark"
        case "FixtureRequest":
            module = "karva._fixtures.request"
        case "MockEnv":
            module = "karva._fixtures.monkeypatch"
        case "MockerFixture":
            module = "karva._fixtures.mocker"
        case "approx":
            module = "karva._approx"
        case "deprecated_call" | "warns":
            module = "karva._fixtures.recwarn"
        case _:
            raise AttributeError(f"module 'karva' has no attribute {name!r}")
    value = getattr(import_module(module), name)
    globals()[name] = value
    return value


def __dir__() -> list[str]:
    """Include lazy exports without importing their implementation."""
    return sorted({*globals(), *__all__})


__all__: list[str] = [
    "Benchmark",
    "Command",
    "ExceptionInfo",
    "FailError",
    "FixtureRequest",
    "MockEnv",
    "MockerFixture",
    "RaisesContext",
    "SkipError",
    "SnapshotMismatchError",
    "SnapshotSettings",
    "approx",
    "assert_cmd_snapshot",
    "assert_json_snapshot",
    "assert_snapshot",
    "deprecated_call",
    "fail",
    "fixture",
    "importorskip",
    "karva_run",
    "param",
    "raises",
    "skip",
    "snapshot_settings",
    "tags",
    "warns",
]
