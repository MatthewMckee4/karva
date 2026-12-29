"""Adapt unittest lifecycles to Karva's worker scopes."""

import inspect
import unittest
from collections.abc import Callable
from functools import partial
from types import ModuleType
from typing import Any


def validate(cls: type[unittest.TestCase], name: str) -> None:
    """Reject custom runners and methods that would never execute."""
    # Avoid importing asyncio for synchronous suites.
    isolated = any(base.__module__ == "unittest.async_case" for base in cls.__mro__)
    runner = unittest.IsolatedAsyncioTestCase if isolated else unittest.TestCase
    for attr in (
        "run",
        "__call__",
        "__init__",
        "__new__",
        "_callTestMethod",
        "_callSetUp",
        "_callTearDown",
        "_callCleanup",
    ):
        if getattr(cls, attr) is not getattr(runner, attr):
            raise TypeError(f"unsupported unittest override: {cls.__name__}.{attr}")
    hooks = ("asyncSetUp", "asyncTearDown") if isolated else ()
    for attr in (name, "setUp", "tearDown", "setUpClass", "tearDownClass", *hooks):
        method = getattr(cls, attr)
        original = inspect.unwrap(method)
        # unittest decides whether to await the outer callable. A synchronous
        # wrapper can otherwise discard the coroutine and report success.
        is_async = inspect.iscoroutinefunction(method)
        if inspect.iscoroutinefunction(original) and not is_async:
            raise TypeError(
                "synchronous wrapper around async unittest method: "
                f"{cls.__name__}.{attr}"
            )
        if (is_async and not (isolated and (attr == name or attr in hooks))) or any(
            inspect.isasyncgenfunction(func) or inspect.isgeneratorfunction(func)
            for func in (method, original)
        ):
            raise TypeError(
                f"unsupported async or generator unittest method: {cls.__name__}.{attr}"
            )


class _Result(unittest.TestResult):
    """Keep original exceptions instead of formatting version-dependent tracebacks."""

    def __init__(self) -> None:
        super().__init__()
        self.problems: list[tuple[str, BaseException]] = []
        self.succeeded = False

    def addSuccess(self, test: unittest.TestCase) -> None:
        """Require a positive terminal event before reporting a pass."""
        super().addSuccess(test)
        self.succeeded = True

    def addError(self, test: unittest.TestCase, err: Any) -> None:
        """Retain user frames without exposing unittest's own assertion helpers."""
        del test
        _, error, tb = err
        while tb and "__unittest" in tb.tb_frame.f_globals:
            tb = tb.tb_next
        error.__traceback__ = tb
        while tb:
            if tb.tb_next and "__unittest" in tb.tb_next.tb_frame.f_globals:
                tb.tb_next = None
            tb = tb.tb_next
        self.problems.append(("", error))

    addFailure = addError

    def addSubTest(self, test: unittest.TestCase, subtest: Any, err: Any) -> None:
        """Accumulate failed subtests so a later success cannot hide them."""
        del test
        if err is not None:
            self.problems.append((str(subtest), err[1]))


def prepare(case: unittest.TestCase) -> Callable[[], BaseException | bool | None]:
    """Bind a fresh case without exposing its method arguments as fixtures."""
    return partial(_run, case)


def _run(case: unittest.TestCase) -> BaseException | bool | None:
    # Return exceptions across the Rust boundary to avoid adding adapter frames.
    result = _Result()
    case.run(result)
    if result.problems:
        if len(result.problems) == 1 and not result.problems[0][0]:
            return result.problems[0][1]
        return AssertionError(
            "\n".join(
                f"{label}: {type(error).__name__}: {error}"
                for label, error in result.problems
            )
        )
    if result.unexpectedSuccesses:
        return AssertionError("unexpected success for unittest.expectedFailure")
    if result.expectedFailures:
        return True
    if result.skipped:
        return unittest.SkipTest("; ".join(reason for _, reason in result.skipped))
    if result.testsRun != 1 or not result.succeeded:
        return RuntimeError("unittest did not finish the selected test")
    return None


def _clean_class(cls: Any) -> None:
    cls.doClassCleanups()
    errors = [error for _, error, _ in cls.tearDown_exceptions]
    if errors:
        raise RuntimeError("\n".join(str(error) for error in errors))


class Scope:
    """Own a module or class fixture until the last selected test finishes."""

    def __init__(self, owner: ModuleType | type[unittest.TestCase]) -> None:
        """Resolve hooks once per worker scope."""
        module = isinstance(owner, ModuleType)
        suffix = "Module" if module else "Class"
        self.setup = getattr(owner, "setUp" + suffix, None)
        self.teardown = getattr(owner, "tearDown" + suffix, None)
        if module and callable(getattr(owner, "load_tests", None)):
            raise TypeError("unsupported unittest load_tests protocol")
        for name, hook in (("setUp", self.setup), ("tearDown", self.teardown)):
            if inspect.iscoroutinefunction(hook) or inspect.isasyncgenfunction(hook):
                raise TypeError(f"unsupported async unittest hook: {name}{suffix}")
        self.cleanup = (
            unittest.doModuleCleanups if module else partial(_clean_class, owner)
        )
        self.skipped = not module and getattr(owner, "__unittest_skip__", False)

    def start(self) -> None:
        """Run cleanups even if setup raises or skips the scope."""
        if not self.skipped and self.setup:
            try:
                self.setup()
            except BaseException:
                self.cleanup()
                raise

    def finish(self) -> None:
        """Drain cleanups after teardown, including when it fails."""
        if not self.skipped:
            try:
                if self.teardown:
                    self.teardown()
            finally:
                self.cleanup()
