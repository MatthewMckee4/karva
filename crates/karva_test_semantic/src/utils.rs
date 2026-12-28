use std::fmt::Write;

use camino::Utf8Path;
use karva_static::WorkerEnvVars;
use pyo3::exceptions::PyRuntimeError;
use pyo3::ffi::PyObject;
use pyo3::intern;
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{
    PyAnyMethods, PyBool, PyBytes, PyComplex, PyDict, PyFloat, PyFrozenSet, PyInt, PyList, PyNone,
    PySet, PySlice, PyString, PyTuple,
};
use pyo3::{PyResult, Python};
use ruff_python_ast::Parameters;

/// Drives a coroutine with `asyncio.run()` while watching the event loop for
/// exceptions that never reached the awaiting code.
///
/// A background task that fails without being awaited cannot propagate through
/// the test coroutine. Tasks and futures created through the loop are weakly
/// tracked until `asyncio.run` finishes so failures are found even when test
/// code keeps another reference alive. The loop exception handler covers
/// callbacks and other work that tasks do not represent.
///
/// Exceptions the test handled itself (awaited, or read through
/// `task.exception()`) are not reported, and neither is the clean cancellation
/// `asyncio.run` performs on still-pending tasks during shutdown.
const RUN_COROUTINE_CODE: &std::ffi::CStr = c"
import asyncio
import weakref


class TestDeadlineExceeded(TimeoutError):
    '''The framework cancelled a coroutine at its deadline.'''


async def _wait_for(coroutine, seconds):
    try:
        return await asyncio.wait_for(coroutine, seconds)
    except asyncio.TimeoutError as error:
        if isinstance(error.__cause__, asyncio.CancelledError):
            raise TestDeadlineExceeded from error
        raise


class UnhandledBackgroundException(RuntimeError):
    '''Work started by a test failed without anything awaiting it.'''


def _describe(context):
    exception = context.get('exception')
    source_key = next(
        (key for key in ('future', 'task', 'handle') if context.get(key) is not None),
        None,
    )
    source = context.get(source_key) if source_key is not None else None
    task_name = context.get('task_name')
    get_name = getattr(source, 'get_name', None)
    if task_name is not None:
        prefix = task_name
    elif get_name is not None:
        try:
            prefix = get_name() or type(source).__name__
        except Exception:
            prefix = repr(source)
    else:
        details = []
        if context.get('message'):
            details.append(context['message'])
        if source is not None:
            details.append(f'{source_key}={source!r}')
        details.extend(
            f'{key}={value!r}'
            for key, value in context.items()
            if key not in {
                'message', 'exception', 'future', 'task', 'handle', 'task_name'
            }
        )
        prefix = '; '.join(details)

    description = (
        f'{type(exception).__name__}: {exception}'
        if exception is not None
        else 'unknown asyncio error'
    )
    return f'{prefix}: {description}' if prefix else description


def _build_error(contexts):
    descriptions = [_describe(context) for context in contexts]
    if len(descriptions) == 1:
        message = f'Unhandled exception in background task: {descriptions[0]}'
    else:
        joined = '\\n'.join(f'  [{i}] {d}' for i, d in enumerate(descriptions, 1))
        message = (
            f'{len(descriptions)} unhandled exceptions in background tasks:\\n{joined}'
        )
    traceback = None
    for context in contexts:
        exception = context.get('exception')
        if exception is not None and exception.__traceback__ is not None:
            traceback = exception.__traceback__
            break
    return UnhandledBackgroundException(message).with_traceback(traceback)


def _run(coroutine):
    contexts = []
    tracked = []
    task_names = weakref.WeakKeyDictionary()
    loop_state = []

    async def _wrapper():
        loop = asyncio.get_running_loop()
        previous_handler = loop.get_exception_handler()
        previous_task_factory = loop.get_task_factory()
        previous_create_future = loop.create_future
        loop_state.append((loop, previous_handler))

        def capture(loop, context):
            source = next(
                (
                    context.get(key)
                    for key in ('future', 'task')
                    if context.get(key) is not None
                ),
                None,
            )
            task_name = task_names.get(source) if source is not None else None
            contexts.append(
                {**context, 'task_name': task_name}
                if task_name is not None
                else context
            )
            if previous_handler is not None:
                previous_handler(loop, context)

        def task_factory(loop, coroutine, **kwargs):
            if previous_task_factory is None:
                task = asyncio.tasks.Task(coroutine, loop=loop, **kwargs)
            else:
                task = previous_task_factory(loop, coroutine, **kwargs)
            get_name = getattr(task, 'get_name', None)
            task_name = get_name() if get_name is not None else None
            if task_name is not None:
                task_names[task] = task_name
            tracked.append((weakref.ref(task), 'task', task_name))
            return task

        def create_future():
            future = previous_create_future()
            tracked.append((weakref.ref(future), 'future', None))
            return future

        loop.set_exception_handler(capture)
        loop.set_task_factory(task_factory)
        loop.create_future = create_future
        return await coroutine

    result = asyncio.run(_wrapper())
    loop, previous_handler = loop_state[0]
    for future_reference, source_key, task_name in tracked:
        future = future_reference()
        if future is None:
            continue
        # asyncio exposes no public state distinguishing an unretrieved
        # exception from one consumed through await or exception().
        if (
            future.done()
            and not future.cancelled()
            and getattr(future, '_log_traceback', False)
        ):
            exception = future.exception()
            if exception is not None:
                context = {
                    'message': (
                        'Task exception was never retrieved'
                        if source_key == 'task'
                        else 'Future exception was never retrieved'
                    ),
                    'exception': exception,
                    source_key: future,
                    'task_name': task_name,
                }
                contexts.append(context)
                if previous_handler is not None:
                    previous_handler(loop, context)
    if contexts:
        raise _build_error(contexts)
    return result


def _make_sync(async_fn):
    import functools

    @functools.wraps(async_fn)
    def wrapper(*args, **kwargs):
        return _run(async_fn(*args, **kwargs))

    return wrapper
";

/// Compiled [`RUN_COROUTINE_CODE`] namespace, built once per interpreter.
///
/// `run_coroutine` runs for every async test and every async fixture setup and
/// teardown, so recompiling the source per call would be wasted work on a hot
/// path.
static ASYNC_RUNTIME: PyOnceLock<Py<PyDict>> = PyOnceLock::new();

fn async_runtime(py: Python<'_>) -> PyResult<&Bound<'_, PyDict>> {
    ASYNC_RUNTIME
        .get_or_try_init(py, || {
            // The namespace doubles as globals so the helpers resolve the
            // module-level `asyncio` import through their `__globals__`.
            let namespace = PyDict::new(py);
            py.run(RUN_COROUTINE_CODE, Some(&namespace), None)?;
            PyResult::Ok(namespace.unbind())
        })
        .map(|namespace| namespace.bind(py))
}

fn async_runtime_attr<'py>(py: Python<'py>, name: &str) -> PyResult<Bound<'py, PyAny>> {
    async_runtime(py)?.get_item(name)?.ok_or_else(|| {
        PyRuntimeError::new_err(format!("failed to load `{name}` from inline Python"))
    })
}

/// Runs a Python coroutine to completion, failing if work it started in the
/// background raised without anything awaiting it.
///
/// See [`RUN_COROUTINE_CODE`] for why the loop's exception handler is the
/// mechanism used to notice those failures.
pub fn run_coroutine(py: Python<'_>, coroutine: Py<PyAny>) -> PyResult<Py<PyAny>> {
    Ok(async_runtime_attr(py, "_run")?
        .call1((coroutine,))?
        .unbind())
}

/// Runs an asynchronous test with cooperative cancellation at its deadline.
pub fn run_async_test_with_timeout(
    py: Python<'_>,
    function: &Py<PyAny>,
    kwargs: Option<&Bound<'_, PyDict>>,
    seconds: f64,
) -> PyResult<Py<PyAny>> {
    let timeout_class = async_runtime_attr(py, "TestDeadlineExceeded")?;
    let coroutine = function.call(py, (), kwargs)?;
    let wait_for = async_runtime_attr(py, "_wait_for")?.call1((coroutine, seconds))?;
    rebrand_timeout_error(
        py,
        &timeout_class,
        run_coroutine(py, wait_for.unbind()),
        seconds,
    )
}

/// Replaces framework deadline exceptions with traceback-free test failures.
/// Wrappers distinguish body-raised exceptions before invoking this helper.
fn rebrand_timeout_error(
    py: Python<'_>,
    timeout_class: &Bound<'_, PyAny>,
    result: PyResult<Py<PyAny>>,
    seconds: f64,
) -> PyResult<Py<PyAny>> {
    match result {
        Ok(v) => Ok(v),
        Err(err) => {
            let is_timeout = match err.matches(py, timeout_class) {
                Ok(is_timeout) => is_timeout,
                Err(match_err) => {
                    tracing::warn!("Failed to classify timeout exception: {match_err}");
                    false
                }
            };
            if is_timeout {
                Err(TestTimeoutError::new_err(format!(
                    "Test exceeded timeout of {seconds} seconds"
                )))
            } else {
                Err(err)
            }
        }
    }
}

/// Patches an async test function wrapped by a sync decorator (e.g. Hypothesis `@given`).
///
/// When `@given` decorates an `async def test_*()`, Hypothesis wraps it in a sync callable
/// and stores the original async function at `function.hypothesis.inner_test`. Without
/// patching, Hypothesis calls the async function directly, gets a coroutine, and raises
/// `InvalidArgument` because it cannot await it.
///
/// This function detects that situation and replaces `inner_test` with a sync wrapper
/// that uses `asyncio.run()`, following the Hypothesis-documented pattern for test runners.
///
/// Returns `true` if the function was patched (caller should NOT apply `asyncio.run()`),
/// or `false` if no patching was needed.
pub fn patch_async_test_function(py: Python<'_>, function: &Py<PyAny>) -> PyResult<bool> {
    let inspect = py.import("inspect")?;
    let is_coroutine_fn = inspect
        .call_method1("iscoroutinefunction", (function,))?
        .extract::<bool>()?;

    // The callable itself is async — no decorator wrapping, use normal asyncio.run() path.
    if is_coroutine_fn {
        return Ok(false);
    }

    // The callable is sync (wrapped by a decorator). Check for Hypothesis inner_test.
    let Ok(hypothesis_attr) = function.getattr(py, "hypothesis") else {
        return Ok(false);
    };
    let Ok(inner_test) = hypothesis_attr.getattr(py, "inner_test") else {
        return Ok(false);
    };

    let inner_is_async = inspect
        .call_method1("iscoroutinefunction", (&inner_test,))?
        .extract::<bool>()?;

    if !inner_is_async {
        return Ok(false);
    }

    // Replace inner_test with a sync wrapper that drives the coroutine.
    // Uses inline Python because PyCFunction closures lack the signature metadata and
    // calling conventions that Hypothesis requires to introspect and invoke inner_test.
    let sync_wrapper = async_runtime_attr(py, "_make_sync")?.call1((inner_test,))?;
    hypothesis_attr.setattr(py, "inner_test", sync_wrapper)?;

    Ok(true)
}

/// The `sys` module, imported once because every test uses it several times.
pub fn sys_module(py: Python<'_>) -> PyResult<&Bound<'_, PyModule>> {
    static SYS: PyOnceLock<Py<PyModule>> = PyOnceLock::new();
    SYS.get_or_try_init(py, || py.import("sys").map(Bound::unbind))
        .map(|module| module.bind(py))
}

/// The `os` module, imported once because every test sets environment variables.
fn os_module(py: Python<'_>) -> PyResult<&Bound<'_, PyModule>> {
    static OS: PyOnceLock<Py<PyModule>> = PyOnceLock::new();
    OS.get_or_try_init(py, || py.import("os").map(Bound::unbind))
        .map(|module| module.bind(py))
}

/// Sets `KARVA_ATTEMPT` and `KARVA_TOTAL_ATTEMPTS` on Python's `os.environ` so
/// the currently running test can read them.
pub fn set_attempt_env(py: Python<'_>, attempt: u32, total_attempts: u32) -> PyResult<()> {
    let environ = os_module(py)?.getattr(intern!(py, "environ"))?;
    environ.set_item(
        intern!(py, WorkerEnvVars::KARVA_ATTEMPT),
        attempt.to_string(),
    )?;
    environ.set_item(
        intern!(py, WorkerEnvVars::KARVA_TOTAL_ATTEMPTS),
        total_attempts.to_string(),
    )?;
    Ok(())
}

/// Sets `KARVA_TEST_NAME` on Python's `os.environ` to the qualified name of
/// the currently running test variant.
pub fn set_test_name_env(py: Python<'_>, qualified_name: &str) -> PyResult<()> {
    let environ = os_module(py)?.getattr(intern!(py, "environ"))?;
    environ.set_item(intern!(py, WorkerEnvVars::KARVA_TEST_NAME), qualified_name)?;
    Ok(())
}

/// Formats Python values for test identity, quoting strings and escaping NUL bytes.
pub fn display_value(value: &Bound<'_, PyAny>) -> String {
    let display = if value.is_instance_of::<PyString>()
        && let Ok(repr) = value.repr()
    {
        repr.to_string()
    } else {
        value.to_string()
    };
    display.replace('\0', "\\x00")
}

fn truncated_display_value(value: &Bound<'_, PyAny>) -> String {
    let display = BuiltinReprPrefix::render(value).map_or_else(
        || display_value(value),
        // Elements with their own `__repr__` may contain NUL.
        |prefix| prefix.replace('\0', "\\x00"),
    );
    truncate_display(value, display)
}

/// Truncates a display that is complete or extends past [`TRUNCATE_LENGTH`],
/// keeping the closing quote of string values.
fn truncate_display(value: &Bound<'_, PyAny>, display: String) -> String {
    if display.chars().count() <= TRUNCATE_LENGTH {
        return display;
    }
    if let Ok(string) = value.cast::<PyString>()
        && let Ok(raw_value) = string.to_str()
    {
        let mut truncated = raw_value.chars().take(TRUNCATE_LENGTH).collect::<String>();
        loop {
            let candidate = PyString::new(value.py(), &format!("{truncated}..."));
            if let Ok(repr) = candidate.repr()
                && repr.to_string().chars().count() <= TRUNCATE_LENGTH
            {
                return repr.to_string();
            }
            if truncated.pop().is_none() {
                break;
            }
        }
    }
    truncate_string(&display)
}

/// Formats a value with `str()` and truncates it for diagnostics.
pub fn truncated_str(value: &Bound<'_, PyAny>) -> String {
    // `str()` and `repr()` agree for every supported builtin except strings.
    let display = if value.is_instance_of::<PyString>() {
        None
    } else {
        BuiltinReprPrefix::render(value)
    };
    truncate_string(&display.unwrap_or_else(|| value.to_string()))
}

/// The start of a builtin container's or string's `repr()`, long enough for
/// [`truncate_string`] to produce the same result as from the complete text.
///
/// Elements past the cut are never visited, so their `__repr__` does not run
/// and cannot make the value unprintable.
struct BuiltinReprPrefix {
    /// Matches the complete `repr()` for more than [`TRUNCATE_LENGTH`]
    /// characters, or in full when shorter. Later text may differ.
    text: String,

    /// Addresses of the containers being visited, outermost first. The visit
    /// keeps each container alive, and addresses are only compared.
    ancestors: Vec<*mut PyObject>,
}

impl BuiltinReprPrefix {
    /// Returns `None` when the complete rendering must be used: for other
    /// types, subclasses, and containers whose cycle or failing element is
    /// reached before the cut.
    fn render(value: &Bound<'_, PyAny>) -> Option<String> {
        let mut prefix = Self {
            text: String::new(),
            ancestors: Vec::new(),
        };
        // Other values may define a `str()` that differs from their `repr()`.
        if !prefix.visit_builtin(value)? {
            return None;
        }
        Some(prefix.text)
    }

    fn is_settled(&self) -> bool {
        self.text.chars().nth(TRUNCATE_LENGTH).is_some()
    }

    fn visit(&mut self, value: &Bound<'_, PyAny>) -> Option<()> {
        if !self.is_settled() && !self.visit_builtin(value)? {
            self.text.push_str(&value.repr().ok()?.to_string_lossy());
        }
        Some(())
    }

    /// Returns whether the value has a type that can be rendered partially.
    fn visit_builtin(&mut self, value: &Bound<'_, PyAny>) -> Option<bool> {
        let py = value.py();
        if value.is_exact_instance_of::<PyString>() {
            let quotes = ["'", "\""].map(|quote| PyString::new(py, quote).into_any());
            self.visit_quoted(value, quotes)?;
        } else if value.is_exact_instance_of::<PyBytes>() {
            let quotes = [b"'", b"\""].map(|quote| PyBytes::new(py, quote).into_any());
            self.visit_quoted(value, quotes)?;
        } else if let Ok(dict) = value.cast_exact::<PyDict>() {
            self.visit_items(value, "{", dict.iter(), "}", |prefix, (key, item)| {
                prefix.visit(key)?;
                prefix.text.push_str(": ");
                prefix.visit(item)
            })?;
        } else if let Ok(list) = value.cast_exact::<PyList>() {
            self.visit_items(value, "[", list.iter(), "]", Self::visit)?;
        } else if let Ok(tuple) = value.cast_exact::<PyTuple>() {
            let close = if tuple.len() == 1 { ",)" } else { ")" };
            self.visit_items(value, "(", tuple.iter(), close, Self::visit)?;
        } else if let Ok(set) = value.cast_exact::<PySet>()
            && !set.is_empty()
        {
            self.visit_items(value, "{", set.iter(), "}", Self::visit)?;
        } else if let Ok(set) = value.cast_exact::<PyFrozenSet>()
            && !set.is_empty()
        {
            self.visit_items(value, "frozenset({", set.iter(), "})", Self::visit)?;
        } else {
            return Some(false);
        }
        Some(true)
    }

    fn visit_items<T>(
        &mut self,
        container: &Bound<'_, PyAny>,
        open: &str,
        items: impl Iterator<Item = T>,
        close: &str,
        mut visit_item: impl FnMut(&mut Self, &T) -> Option<()>,
    ) -> Option<()> {
        if self.ancestors.contains(&container.as_ptr()) {
            return None;
        }
        self.ancestors.push(container.as_ptr());
        self.text.push_str(open);

        // Every item adds at least one character. Collecting first keeps an
        // element's `__repr__` from mutating the container during iteration.
        let items = items.take(TRUNCATE_LENGTH + 1).collect::<Vec<_>>();
        for (index, item) in items.iter().enumerate() {
            if self.is_settled() {
                break;
            }
            if index > 0 {
                self.text.push_str(", ");
            }
            visit_item(self, item)?;
        }

        self.text.push_str(close);
        self.ancestors.pop();
        Some(())
    }

    /// Cuts long text or bytes while preserving how `repr()` quotes them.
    ///
    /// `repr()` picks and escapes quotes based on which ones occur anywhere in
    /// the value, so quotes found in the value are appended to the cut value.
    fn visit_quoted<'py>(
        &mut self,
        value: &Bound<'py, PyAny>,
        quotes: [Bound<'py, PyAny>; 2],
    ) -> Option<()> {
        let mut shortened = value.clone();
        if value.len().ok()? > TRUNCATE_LENGTH {
            let end = TRUNCATE_LENGTH.cast_signed();
            shortened = value.get_item(PySlice::new(value.py(), 0, end, 1)).ok()?;
            for quote in quotes {
                if value.contains(&quote).ok()? {
                    shortened = shortened.add(quote).ok()?;
                }
            }
        }
        self.text.push_str(shortened.repr().ok()?.to_str().ok()?);
        Some(())
    }
}

/// Adds a directory path to Python's sys.path at the specified index.
pub fn add_to_sys_path(py: Python<'_>, path: &Utf8Path, index: isize) -> PyResult<()> {
    let sys_module = py.import("sys")?;
    let sys_path = sys_module.getattr("path")?;
    sys_path.call_method1("insert", (index, path.to_string()))?;
    Ok(())
}

/// Renders borrowed Python arguments in signature order without cloning values.
pub fn render_test_parameters<'a>(
    py: Python,
    arguments: impl IntoIterator<Item = (&'a str, &'a Py<PyAny>)>,
    parameters: Option<&Parameters>,
    name_only_arguments: &[&str],
) -> Option<String> {
    let arguments = ordered_test_arguments(arguments, parameters);
    render_ordered_test_parameters(py, arguments, name_only_arguments)
}

/// Renders parameters only when representation cannot dispatch user Python.
///
/// Exact scalar builtins have interpreter-owned string representations.
/// Subclasses and containers are rejected because their representation can
/// execute arbitrary user code before the worker records a crash checkpoint.
pub fn try_render_builtin_test_parameters<'a>(
    py: Python,
    arguments: impl IntoIterator<Item = (&'a str, &'a Py<PyAny>)>,
    parameters: Option<&Parameters>,
) -> Option<String> {
    let arguments = ordered_test_arguments(arguments, parameters);
    if arguments.iter().any(|(_, value)| {
        let Ok(value) = value.cast_bound::<PyAny>(py) else {
            return true;
        };
        !has_builtin_display(value)
    }) {
        return None;
    }
    render_ordered_test_parameters(py, arguments, &[])
}

fn ordered_test_arguments<'a>(
    arguments: impl IntoIterator<Item = (&'a str, &'a Py<PyAny>)>,
    parameters: Option<&Parameters>,
) -> Vec<(&'a str, &'a Py<PyAny>)> {
    let mut arguments = arguments.into_iter().collect::<Vec<_>>();
    arguments.sort_by_cached_key(|(name, _)| {
        (
            parameters
                .and_then(|parameters| parameters.index(name))
                .unwrap_or(usize::MAX),
            *name,
        )
    });
    arguments
}

fn has_builtin_display(value: &Bound<'_, PyAny>) -> bool {
    value.is_exact_instance_of::<PyInt>()
        || value.is_exact_instance_of::<PyNone>()
        || value.is_exact_instance_of::<PyBool>()
        || value.is_exact_instance_of::<PyFloat>()
        || value.is_exact_instance_of::<PyComplex>()
        || value.is_exact_instance_of::<PyString>()
        || value.is_exact_instance_of::<PyBytes>()
}

fn render_ordered_test_parameters(
    py: Python,
    arguments: Vec<(&str, &Py<PyAny>)>,
    name_only_arguments: &[&str],
) -> Option<String> {
    if arguments.is_empty() {
        return None;
    }

    let mut rendered = String::new();
    for (index, (key, value)) in arguments.into_iter().enumerate() {
        if index > 0 {
            rendered.push_str(", ");
        }
        let truncated_key = truncate_string(key);
        if name_only_arguments.contains(&key) {
            let _ = write!(rendered, "{truncated_key}");
        } else if let Ok(value) = value.cast_bound::<PyAny>(py) {
            let trimmed_value = truncated_display_value(value);
            let _ = write!(rendered, "{truncated_key}={trimmed_value}");
        }
    }
    Some(rendered)
}

/// Maximum display length for parameter keys and values in test names.
///
/// Keeps parameterized test names (e.g., `test_foo(key=value)`) readable in
/// CLI output by truncating long values with an ellipsis.
const TRUNCATE_LENGTH: usize = 30;

/// Truncates user-facing text by Unicode scalar count, preserving a three-character ellipsis.
pub fn truncate_string(value: &str) -> String {
    if value.chars().count() > TRUNCATE_LENGTH {
        let truncated: String = value.chars().take(TRUNCATE_LENGTH - 3).collect();
        format!("{truncated}...")
    } else {
        value.to_string()
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::CString;
    use std::fmt::Write;

    use indoc::indoc;

    use pyo3::IntoPyObjectExt;
    use pyo3::prelude::*;
    use pyo3::types::{PyAnyMethods, PyDict, PyDictMethods, PyList};
    use rstest::rstest;
    use ruff_python_ast::Stmt;
    use ruff_python_parser::{Mode, ParseOptions, parse_unchecked};

    use super::{
        BuiltinReprPrefix, display_value, truncate_display, truncate_string,
        truncated_display_value, truncated_str, try_render_builtin_test_parameters,
    };

    /// Evaluates `values`, a list built by Python source.
    fn python_values<'py>(py: Python<'py>, source: &str) -> Bound<'py, PyList> {
        let namespace = PyDict::new(py);
        let source = CString::new(source).expect("source should not contain NUL");
        py.run(&source, Some(&namespace), None)
            .expect("build Python values");
        namespace
            .get_item("values")
            .expect("read namespace")
            .expect("values should exist")
            .cast_into()
            .expect("values should be a list")
    }

    #[track_caller]
    fn assert_matches_full_rendering(value: &Bound<'_, PyAny>) {
        let full = display_value(value);
        assert_eq!(
            truncated_display_value(value),
            truncate_display(value, full.clone()),
            "test name for {full}"
        );
        assert_eq!(
            truncated_str(value),
            truncate_string(&value.to_string()),
            "diagnostic for {full}"
        );
    }

    #[test]
    fn bounded_rendering_matches_full_rendering_for_edge_cases() {
        Python::initialize();
        Python::attach(|py| {
            let values = python_values(
                py,
                indoc! {r#"
                    from collections import OrderedDict, namedtuple
                    from datetime import datetime
                    from decimal import Decimal
                    from enum import Enum
                    from pathlib import Path

                    class Color(Enum):
                        RED = 1

                    class NulText:
                        def __repr__(self):
                            return "a\0b"

                    class Loud(list):
                        def __repr__(self):
                            return "loud\0" * 20

                    class Text(str):
                        def __repr__(self):
                            return "text" * 20

                    class Raises:
                        def __repr__(self):
                            raise ValueError("no repr")

                    def nested(depth, value):
                        for _ in range(depth):
                            value = [value]
                        return value

                    cycle = [1]
                    cycle.append(cycle)
                    late_cycle = {"rows": list(range(100))}
                    late_cycle["self"] = (late_cycle,)
                    shared = ["shared"]
                    huge = 10 ** 5000

                    values = [
                        [], (), {}, set(), frozenset(), "", b"",
                        [1], (1,), {1: 2}, {1}, frozenset({1}), (1, 2),
                        [()], ((),), [set()], (frozenset(),), {(1,): [{}]},
                        (list(range(100)),), ("x" * 100,), tuple(range(100)),
                        set(range(100)), frozenset(range(100)),
                        {"rows": [{"id": i} for i in range(100)]},
                        cycle, late_cycle, [shared, shared], [shared] * 50,
                        nested(29, 1), nested(30, 1), nested(31, 1), nested(500, 1),
                        huge, [huge], [*range(100), 10 ** 4000], 10 ** 40,
                        [None, True, False, 1.5, float("nan"), -float("inf"), 1e300, 2j],
                        Loud(), [Loud()], [*range(100), Loud()],
                        Text("a" * 50), [Text("a")], [*range(100), Text("a")],
                        Raises(), [Raises()], [1, Raises()], [Raises(), *range(100)],
                        datetime(2026, 1, 1), [datetime(2026, 1, 1)], [{"at": datetime(2026, 1, 1)}],
                        [Decimal("1.5")], [Path("a")], [Color.RED], [OrderedDict(a=1)], [NulText()],
                        OrderedDict(a=1), namedtuple("Point", "x")(1), bytearray(b"x" * 50),
                        "\0" * 40, ["\0" * 40], b"\0" * 40, "\\" * 40, "\n" * 40,
                        "e\u0301" * 40, ["e\u0301" * 40], "\U0001f600" * 40, ["\U0001f600" * 40],
                        "\ud800" + "a" * 40, "a" * 40 + "\ud800", ["a" * 40 + "\ud800"],
                    ]
                    for quotes in ["'", '"', "'\"", "\"'"]:
                        for text in [quotes * 40, "a" * 60 + quotes, quotes + "a" * 60,
                                     "a" * 15 + quotes + "b" * 60 + "'", "'" + "a" * 60 + '"']:
                            values += [text, [text], text.encode(), [text.encode()]]
                "#},
            );

            for value in values.iter() {
                assert_matches_full_rendering(&value);
            }
        });
    }

    #[rstest]
    fn bounded_rendering_matches_full_rendering_at_each_length(
        #[values(
            "'x' * n",
            "b'x' * n",
            "['x' * n]",
            "('x' * n,)",
            "{'x' * n: 1}",
            "10 ** n"
        )]
        expression: &str,
    ) {
        Python::initialize();
        Python::attach(|py| {
            let values = python_values(py, &format!("values = [{expression} for n in range(40)]"));

            let mut lengths = Vec::new();
            for value in values.iter() {
                assert_matches_full_rendering(&value);
                lengths.push(display_value(&value).chars().count());
            }

            for length in [29, 30, 31] {
                assert!(lengths.contains(&length), "no value of length {length}");
            }
        });
    }

    #[rstest]
    fn bounded_rendering_matches_full_rendering_for_generated_values(
        #[values(1, 2, 3, 4)] seed: u32,
    ) {
        Python::initialize();
        Python::attach(|py| {
            let source = indoc! {r#"
                import random

                rng = random.Random(SEED)
                ALPHABET = ["a", "b", " ", "'", '"', "\\", "\n", "\0", "\x7f", "\u00e9",
                            "\u0301", "\u200b", "\u4e2d", "\U0001f600", "\ud800"]

                class Custom:
                    def __init__(self, value):
                        self.value = value
                    def __repr__(self):
                        return f"<custom {self.value}>"
                    def __hash__(self):
                        return 0

                def size():
                    return rng.choice([0, 1, 2, 3, 8, 40])

                def text():
                    alphabet = rng.sample(ALPHABET, rng.randint(1, 4))
                    return "".join(rng.choices(alphabet, k=rng.choice([0, 1, 5, 28, 29, 30, 31, 90])))

                def scalar():
                    return rng.choice([
                        lambda: None,
                        lambda: rng.random() < 0.5,
                        lambda: rng.randint(-1000, 1000),
                        lambda: rng.getrandbits(200),
                        lambda: rng.uniform(-1e20, 1e20),
                        lambda: complex(rng.random(), rng.random()),
                        text,
                        lambda: text().encode("utf-8", "surrogatepass"),
                        lambda: Custom(rng.random()) if rng.random() < 0.1 else 0,
                    ])()

                def hashable(depth):
                    if depth and rng.random() < 0.3:
                        kind = rng.choice([tuple, frozenset])
                        return kind(hashable(depth - 1) for _ in range(min(size(), 8)))
                    return scalar()

                def value(depth):
                    if not depth or rng.random() < 0.3:
                        return scalar()
                    count = size() if depth > 2 else min(size(), 8)
                    kind = rng.choice([list, tuple, dict, set, frozenset])
                    if kind is dict:
                        return {hashable(1): value(depth - 1) for _ in range(count)}
                    if kind in (set, frozenset):
                        return kind(hashable(depth - 1) for _ in range(count))
                    return kind(value(depth - 1) for _ in range(count))

                values = [value(3) for _ in range(1500)]
            "#}
            .replace("SEED", &seed.to_string());
            let values = python_values(py, &source);

            let mut bounded = 0;
            for value in values.iter() {
                assert_matches_full_rendering(&value);
                bounded += usize::from(BuiltinReprPrefix::render(&value).is_some());
            }

            assert!(
                bounded > 750,
                "only {bounded} values used bounded rendering"
            );
        });
    }

    #[test]
    fn bounded_rendering_stops_formatting_large_builtin_values() {
        Python::initialize();
        Python::attach(|py| {
            let values = python_values(
                py,
                indoc! {r#"
                    rows = [{"id": i, "name": f"user{i}", "ok": True} for i in range(10_000)]
                    values = [rows, {"rows": rows}, "a" * 1_000_000, ["a" * 1_000_000]]
                "#},
            );

            for value in values.iter() {
                let prefix = BuiltinReprPrefix::render(&value).expect("value should be builtin");
                assert!(prefix.len() < 200, "rendered {} bytes", prefix.len());
            }
        });
    }

    /// Lists every kind of value whose name differs from complete rendering.
    #[test]
    fn elements_past_the_cut_do_not_affect_the_name() {
        Python::initialize();
        Python::attach(|py| {
            let values = python_values(
                py,
                indoc! {r#"
                    class Raises:
                        def __repr__(self):
                            raise ValueError("no repr")

                    class Node:
                        def __init__(self):
                            self.children = [self]
                        def __repr__(self):
                            return f"N({self.children})"

                    class Clears:
                        def __init__(self, target):
                            self.target = target
                        def __repr__(self):
                            self.target.clear()
                            return "C"

                    def nested(depth):
                        value = 1
                        for _ in range(depth):
                            value = [value]
                        return value

                    clears_list, clears_dict = [], {}
                    clears_list += [Clears(clears_list), 1, 2]
                    clears_dict.update({1: Clears(clears_dict), 2: 2})
                    clears_list2, clears_dict2 = [], {}
                    clears_list2 += [Clears(clears_list2), 1, 2]
                    clears_dict2.update({1: Clears(clears_dict2), 2: 2})

                    pairs = {
                        "late raise list": [*range(100), Raises()],
                        "late raise tuple": (*range(100), Raises()),
                        "late raise dict value": {"k" * 50: Raises()},
                        "late raise dict key": {"k" * 50: 1, Raises(): 1},
                        "late raise nested": {"rows": [{"id": 1, "name": "x" * 20, "x": Raises()}]},
                        "late huge int": [*range(100), 10 ** 5000],
                        "deep nesting": nested(200_000),
                        "container inside its own element's repr": Node().children,
                    }
                    values = [[name, value, value] for name, value in pairs.items()]
                    values += [["element clears list", clears_list, clears_list2],
                               ["element clears dict", clears_dict, clears_dict2]]
                "#},
            );
            let mut names = String::new();
            for case in values.iter() {
                let [case, before, after] =
                    case.extract::<[Bound<'_, PyAny>; 3]>().expect("read case");
                let before = truncate_display(&before, display_value(&before));
                let after = truncated_display_value(&after);
                assert_ne!(before, after, "{case}");
                writeln!(names, "{case}: {before} -> {after}").expect("write names");
            }

            assert_eq!(
                names,
                indoc! {r"
                    late raise list: <unprintable list object> -> [0, 1, 2, 3, 4, 5, 6, 7, 8,...
                    late raise tuple: <unprintable tuple object> -> (0, 1, 2, 3, 4, 5, 6, 7, 8,...
                    late raise dict value: <unprintable dict object> -> {'kkkkkkkkkkkkkkkkkkkkkkkkk...
                    late raise dict key: <unprintable dict object> -> {'kkkkkkkkkkkkkkkkkkkkkkkkk...
                    late raise nested: <unprintable dict object> -> {'rows': [{'id': 1, 'name':...
                    late huge int: <unprintable list object> -> [0, 1, 2, 3, 4, 5, 6, 7, 8,...
                    deep nesting: <unprintable list object> -> [[[[[[[[[[[[[[[[[[[[[[[[[[[...
                    container inside its own element's repr: [N([...])] -> [N([N([...])])]
                    element clears list: [C] -> [C, 1, 2]
                    element clears dict: {1: C} -> {1: C, 2: 2}
                "}
            );
        });
    }

    #[test]
    fn elements_with_user_code_are_rendered_at_most_once() {
        Python::initialize();
        Python::attach(|py| {
            let values = python_values(
                py,
                indoc! {r"
                    calls = []

                    class Counted:
                        def __repr__(self):
                            calls.append(1)
                            return 'counted'

                    values = [[Counted() for _ in range(100)], calls]
                "},
            );
            let value = values.get_item(0).expect("read value");

            assert_eq!(
                truncated_display_value(&value),
                "[counted, counted, counted,..."
            );
            assert_eq!(
                values
                    .get_item(1)
                    .and_then(|calls| calls.len())
                    .expect("read calls"),
                4
            );
        });
    }

    #[test]
    fn builtin_parameter_renderer_preserves_display_format() {
        Python::initialize();
        Python::attach(|py| {
            let values = [
                (
                    "string".to_string(),
                    "hello".into_py_any(py).expect("convert string"),
                ),
                (
                    "integer".to_string(),
                    42_i64.into_py_any(py).expect("convert integer"),
                ),
            ];

            let rendered = try_render_builtin_test_parameters(
                py,
                values.iter().map(|(name, value)| (name.as_str(), value)),
                None,
            );

            assert_eq!(rendered.as_deref(), Some("integer=42, string='hello'"));
        });
    }

    #[test]
    fn builtin_parameter_renderer_uses_signature_order_before_name_order() {
        Python::initialize();
        Python::attach(|py| {
            let function = parse_unchecked(
                "def test(second, first): pass\n",
                ParseOptions::from(Mode::Module),
            )
            .try_into_module()
            .expect("parse test function")
            .into_syntax()
            .body
            .into_iter()
            .find_map(|statement| match statement {
                Stmt::FunctionDef(function) => Some(function),
                _ => None,
            })
            .expect("find test function");
            let values = [
                ("unknown_z", 4_i64.into_py_any(py).expect("convert integer")),
                ("first", 1_i64.into_py_any(py).expect("convert integer")),
                ("unknown_a", 3_i64.into_py_any(py).expect("convert integer")),
                ("second", 2_i64.into_py_any(py).expect("convert integer")),
            ];

            let rendered = try_render_builtin_test_parameters(
                py,
                values.iter().map(|(name, value)| (*name, value)),
                Some(function.parameters.as_ref()),
            );

            assert_eq!(
                rendered.as_deref(),
                Some("second=2, first=1, unknown_a=3, unknown_z=4")
            );
        });
    }

    #[test]
    fn builtin_parameter_renderer_rejects_subclasses_without_calling_string() {
        Python::initialize();
        Python::attach(|py| {
            let namespace = PyDict::new(py);
            py.run(
                indoc! {cr"
                    class Value(int):
                        calls = 0
                        def __str__(self):
                            type(self).calls += 1
                            return 'value'
                    value = Value(1)
                "},
                Some(&namespace),
                None,
            )
            .expect("define parameter subclass");
            let value = namespace
                .get_item("value")
                .expect("read namespace")
                .expect("value should exist")
                .unbind();

            let rendered =
                try_render_builtin_test_parameters(py, std::iter::once(("value", &value)), None);

            assert_eq!(rendered, None);
            let calls = value
                .bind(py)
                .get_type()
                .getattr("calls")
                .expect("read call count")
                .extract::<usize>()
                .expect("call count should be an integer");
            assert_eq!(calls, 0);
        });
    }
}

pyo3::create_exception!(karva, TestTimeoutError, pyo3::exceptions::PyTimeoutError);

/// Framework failures must never satisfy a test-body expected-failure declaration.
pub fn is_framework_execution_error(py: Python<'_>, error: &PyErr) -> bool {
    error.is_instance_of::<TestTimeoutError>(py)
        || async_runtime_attr(py, "UnhandledBackgroundException")
            .is_ok_and(|class| error.matches(py, &class).unwrap_or(false))
}
