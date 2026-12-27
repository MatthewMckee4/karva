use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{self, Write};
use std::path;
use std::process;
use std::sync::{Arc, OnceLock};
use std::thread;

use camino::{FromPathBufError, Utf8Path, Utf8PathBuf};
use karva_python_semantic::TestCacheKey;
use karva_snapshot::cmd::{CommandOutput, format_cmd_output};
use karva_snapshot::diff::{format_diff, format_diff_with_path};
use karva_snapshot::filters::{SnapshotFilter, apply_filters};
use karva_snapshot::format::{SnapshotFile, SnapshotMetadata};
use karva_snapshot::inline::InlineUpdate;
use karva_snapshot::storage::{
    read_snapshot, snapshot_path, write_pending_snapshot, write_snapshot,
};
use karva_static::{EnvVars, parse_boolish_env_var};
use pyo3::exceptions::PyOSError;
use pyo3::prelude::*;

use crate::InlineUpdateSink;

pyo3::create_exception!(
    karva,
    SnapshotMismatchError,
    pyo3::exceptions::PyAssertionError
);

const SNAPSHOT_UPDATE_HINT: &str =
    "info: Run `karva snapshot accept` to accept, or re-run with `--snapshot-update`.";

/// Per-test identity used to locate and name snapshot assertions.
///
/// Counter advances independently for each test and is reset for every retry.
#[derive(Clone)]
pub struct SnapshotContext {
    test_file: String,
    test_name: String,
    counter: u32,

    /// Case and attempt attached to inline updates so retries supersede each other.
    cache_key: TestCacheKey,
    attempt: u32,

    inline_update_sink: InlineUpdateSink,
}

impl SnapshotContext {
    /// Starts snapshot numbering at zero for one test variant.
    pub fn new(
        test_file: String,
        test_name: String,
        cache_key: TestCacheKey,
        inline_update_sink: InlineUpdateSink,
    ) -> Self {
        Self {
            test_file,
            test_name,
            counter: 0,
            cache_key,
            attempt: 1,
            inline_update_sink,
        }
    }

    /// Copies this identity for one one-based attempt.
    pub fn for_attempt(&self, attempt: u32) -> Self {
        Self {
            attempt,
            ..self.clone()
        }
    }

    fn send_inline_update(&self, update: InlineUpdate) -> io::Result<()> {
        (self.inline_update_sink)(self.cache_key.clone(), self.attempt, update)
    }
}

/// Immutable snapshot policy shared by nested contexts and timeout threads.
struct ActiveSettings {
    /// Ordered regex patterns and literal replacements.
    filters: Vec<(String, String)>,

    /// Compile on first assertion; cache error text so each assertion gets a fresh Python error.
    compiled_filters: OnceLock<Result<Vec<SnapshotFilter>, String>>,

    allow_duplicates: bool,
}

impl ActiveSettings {
    /// Borrows compiled filters without changing when invalid-pattern errors surface.
    fn compiled_filters(&self) -> PyResult<&[SnapshotFilter]> {
        self.compiled_filters
            .get_or_init(|| {
                self.filters
                    .iter()
                    .map(|(pattern, replacement)| {
                        SnapshotFilter::new(pattern, replacement.clone()).map_err(|err| {
                            format!("Invalid regex pattern in snapshot filter `{pattern}`: {err}")
                        })
                    })
                    .collect()
            })
            .as_ref()
            .map(Vec::as_slice)
            .map_err(|message| pyo3::exceptions::PyValueError::new_err(message.clone()))
    }
}

thread_local! {
    static SNAPSHOT_CONTEXT: RefCell<Option<SnapshotContext>> = const { RefCell::new(None) };
    static SNAPSHOT_SETTINGS: RefCell<Vec<Arc<ActiveSettings>>> = const { RefCell::new(Vec::new()) };
}

/// Python context manager applying nested filters and duplicate-name policy.
///
/// Settings use a thread-local stack, so inner contexts augment outer filters.
#[pyclass]
pub struct SnapshotSettings {
    /// Retains compiled filters across context re-entry and timeout threads.
    settings: Arc<ActiveSettings>,
}

#[pymethods]
impl SnapshotSettings {
    #[new]
    #[pyo3(signature = (*, filters=None, allow_duplicates=false))]
    fn new(filters: Option<Vec<(String, String)>>, allow_duplicates: bool) -> Self {
        Self {
            settings: Arc::new(ActiveSettings {
                filters: filters.unwrap_or_default(),
                compiled_filters: OnceLock::new(),
                allow_duplicates,
            }),
        }
    }

    fn __enter__(slf: PyRef<'_, Self>) -> PyRef<'_, Self> {
        SNAPSHOT_SETTINGS.with(|stack| {
            stack.borrow_mut().push(Arc::clone(&slf.settings));
        });
        slf
    }

    #[expect(clippy::unused_self)]
    fn __exit__(&self, _exc_type: Py<PyAny>, _exc_val: Py<PyAny>, _exc_tb: Py<PyAny>) -> bool {
        SNAPSHOT_SETTINGS.with(|stack| {
            stack.borrow_mut().pop();
        });
        false
    }
}

/// Create a `SnapshotSettings` context manager for scoped snapshot configuration.
#[pyfunction]
#[pyo3(signature = (*, filters=None, allow_duplicates=false))]
pub fn snapshot_settings(
    filters: Option<Vec<(String, String)>>,
    allow_duplicates: bool,
) -> SnapshotSettings {
    SnapshotSettings::new(filters, allow_duplicates)
}

/// Mutable command builder consumed by [`assert_cmd_snapshot`].
///
/// Each assertion executes the configured program once with piped output.
#[pyclass]
pub struct Command {
    inner: process::Command,
    stdin_data: Option<String>,
}

#[pymethods]
impl Command {
    #[new]
    fn new(program: String) -> Self {
        Self {
            inner: process::Command::new(program),
            stdin_data: None,
        }
    }

    /// Append a single argument.
    fn arg(mut slf: PyRefMut<'_, Self>, value: String) -> PyRefMut<'_, Self> {
        slf.inner.arg(value);
        slf
    }

    /// Append multiple arguments.
    fn args(mut slf: PyRefMut<'_, Self>, values: Vec<String>) -> PyRefMut<'_, Self> {
        slf.inner.args(values);
        slf
    }

    /// Set a single environment variable.
    fn env(mut slf: PyRefMut<'_, Self>, key: String, value: String) -> PyRefMut<'_, Self> {
        slf.inner.env(key, value);
        slf
    }

    /// Set multiple environment variables.
    fn envs(mut slf: PyRefMut<'_, Self>, vars: HashMap<String, String>) -> PyRefMut<'_, Self> {
        slf.inner.envs(vars);
        slf
    }

    /// Set the working directory for the command.
    fn current_dir(mut slf: PyRefMut<'_, Self>, path: String) -> PyRefMut<'_, Self> {
        slf.inner.current_dir(path);
        slf
    }

    /// Set data to pass to the command's stdin.
    fn stdin(mut slf: PyRefMut<'_, Self>, data: String) -> PyRefMut<'_, Self> {
        slf.stdin_data = Some(data);
        slf
    }
}

/// Run a command via Rust's `std::process::Command` and return the captured output.
/// Input is written concurrently with output draining so full pipes cannot deadlock.
fn run_command(cmd: &mut Command) -> PyResult<CommandOutput> {
    if cmd.stdin_data.is_some() {
        cmd.inner.stdin(process::Stdio::piped());
    } else {
        cmd.inner.stdin(process::Stdio::null());
    }

    cmd.inner.stdout(process::Stdio::piped());
    cmd.inner.stderr(process::Stdio::piped());

    let output = if let Some(ref stdin_data) = cmd.stdin_data {
        let mut child = cmd
            .inner
            .spawn()
            .map_err(|e| command_error("spawn", &cmd.inner, &e))?;

        let stdin_pipe = child.stdin.take();
        thread::scope(|scope| {
            let writer = match thread::Builder::new().spawn_scoped(scope, move || {
                if let Some(mut stdin_pipe) = stdin_pipe {
                    stdin_pipe.write_all(stdin_data.as_bytes())
                } else {
                    Ok(())
                }
            }) {
                Ok(writer) => writer,
                Err(error) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(command_error("start stdin writer for", &cmd.inner, &error));
                }
            };
            let output = child
                .wait_with_output()
                .map_err(|error| command_error("wait for", &cmd.inner, &error));
            let written = writer
                .join()
                .map_err(|_| PyOSError::new_err("Command stdin writer panicked"))?;
            if let Err(error) = written
                && error.kind() != io::ErrorKind::BrokenPipe
            {
                return Err(command_error("write to stdin for", &cmd.inner, &error));
            }
            output
        })?
    } else {
        cmd.inner
            .output()
            .map_err(|e| command_error("run", &cmd.inner, &e))?
    };

    let exit_code = output.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();

    Ok(CommandOutput {
        success: output.status.success(),
        exit_code,
        stdout,
        stderr,
    })
}

fn command_error(action: &str, cmd: &process::Command, err: &io::Error) -> PyErr {
    let program = cmd.get_program().to_string_lossy();
    tracing::debug!("Failed to {action} command `{program}`: {err}");
    PyOSError::new_err(format!(
        "Failed to {action} command `{program}` ({:?})",
        err.kind()
    ))
}

/// Assert that a command's output matches a stored snapshot.
///
/// Runs the command, captures stdout/stderr/exit code, and formats
/// the output in insta-cmd style before comparing against the snapshot.
#[pyfunction]
#[pyo3(signature = (cmd, *, inline=None, name=None))]
pub fn assert_cmd_snapshot(
    py: Python<'_>,
    cmd: &mut Command,
    inline: Option<&str>,
    name: Option<&str>,
) -> PyResult<()> {
    let output = run_command(cmd)?;
    let serialized = format_cmd_output(&output);
    let serialized = apply_active_filters(Cow::Owned(serialized))?;
    assert_snapshot_impl(py, &serialized, inline, name)
}

/// Check if any active settings scope has `allow_duplicates` enabled.
fn is_allow_duplicates_active() -> bool {
    SNAPSHOT_SETTINGS.with(|stack| stack.borrow().iter().any(|s| s.allow_duplicates))
}

/// Collect all filters from the settings stack and apply them to the input.
/// Unfiltered values keep their borrowed representation for comparison.
fn apply_active_filters(input: Cow<'_, str>) -> PyResult<Cow<'_, str>> {
    SNAPSHOT_SETTINGS.with(|stack| {
        let stack = stack.borrow();
        let mut compiled = Vec::new();
        for settings in stack.iter() {
            if !settings.filters.is_empty() {
                compiled.push(settings.compiled_filters()?);
            }
        }
        if compiled.is_empty() {
            return Ok(input);
        }
        Ok(Cow::Owned(apply_filters(
            &input,
            compiled.into_iter().flatten(),
        )))
    })
}

/// Format a snapshot path for display, relativized against the current
/// working directory when possible so users see e.g. `snapshots/foo.snap`
/// instead of an absolute path.
fn display_relative(path: &Utf8Path) -> String {
    if let Ok(cwd) = std::env::current_dir()
        && let Ok(cwd) = Utf8PathBuf::try_from(cwd)
        && let Ok(rel) = path.strip_prefix(&cwd)
    {
        return rel.to_string();
    }
    path.to_string()
}

/// Called by the test runner before each test to set snapshot context.
pub fn set_snapshot_context(context: SnapshotContext) {
    SNAPSHOT_CONTEXT.with(|ctx| {
        *ctx.borrow_mut() = Some(context);
    });
}

/// Assert that a value matches a stored snapshot.
///
/// On first run (no existing snapshot), writes a pending `.snap.new` file.
/// On subsequent runs, compares against the existing `.snap` file.
/// If `KARVA_SNAPSHOT_UPDATE` is set, writes directly to `.snap` instead of `.snap.new`.
///
/// When `inline` is provided, the expected value lives in the test source file
/// instead of a separate `.snap` file.
#[pyfunction]
#[pyo3(signature = (value, *, inline=None, name=None))]
#[expect(clippy::needless_pass_by_value)]
pub fn assert_snapshot(
    py: Python<'_>,
    value: Py<PyAny>,
    inline: Option<&str>,
    name: Option<&str>,
) -> PyResult<()> {
    let value = value.bind(py).str()?;
    let serialized = apply_active_filters(value.to_string_lossy())?;
    assert_snapshot_impl(py, &serialized, inline, name)
}

/// Assert that a value matches a stored snapshot, serialized as JSON.
///
/// Uses `json.dumps(value, sort_keys=True, indent=2)` for deterministic,
/// readable output. Supports all the same features as `assert_snapshot`:
/// inline snapshots, `--snapshot-update`, filters, and the pending/accept workflow.
#[pyfunction]
#[pyo3(signature = (value, *, inline=None, name=None))]
#[expect(clippy::needless_pass_by_value)]
pub fn assert_json_snapshot(
    py: Python<'_>,
    value: Py<PyAny>,
    inline: Option<&str>,
    name: Option<&str>,
) -> PyResult<()> {
    let serialized = serialize_json(py, &value)?;
    let serialized = apply_active_filters(Cow::Owned(serialized))?;
    assert_snapshot_impl(py, &serialized, inline, name)
}

/// Shared implementation for snapshot assertions.
fn assert_snapshot_impl(
    py: Python<'_>,
    serialized: &str,
    inline: Option<&str>,
    name: Option<&str>,
) -> PyResult<()> {
    if inline.is_some() && name.is_some() {
        return Err(pyo3::exceptions::PyTypeError::new_err(
            "assert_snapshot() cannot use both 'inline' and 'name' arguments",
        ));
    }

    let (test_file, test_name) = SNAPSHOT_CONTEXT
        .with(|ctx| {
            let ctx = ctx.borrow();
            let snapshot_ctx = ctx.as_ref()?;
            Some((
                snapshot_ctx.test_file.clone(),
                snapshot_ctx.test_name.clone(),
            ))
        })
        .ok_or_else(|| {
            pyo3::exceptions::PyRuntimeError::new_err(
                "assert_snapshot() called outside of a karva test context",
            )
        })?;

    let update_mode = parse_boolish_env_var(EnvVars::KARVA_SNAPSHOT_UPDATE)
        .map_err(|err| pyo3::exceptions::PyValueError::new_err(err.to_string()))?
        .unwrap_or(false);

    if let Some(inline_value) = inline {
        return handle_inline_snapshot(
            py,
            serialized,
            inline_value,
            &test_file,
            &test_name,
            update_mode,
        );
    }

    let snapshot_name = if let Some(custom_name) = name {
        compute_named_snapshot(&test_name, custom_name)
    } else {
        let counter = SNAPSHOT_CONTEXT
            .with(|ctx| {
                let mut ctx = ctx.borrow_mut();
                let snapshot_ctx = ctx.as_mut()?;
                let c = snapshot_ctx.counter;
                snapshot_ctx.counter += 1;
                Some(c)
            })
            .ok_or_else(|| {
                pyo3::exceptions::PyRuntimeError::new_err(
                    "assert_snapshot() called outside of a karva test context",
                )
            })?;

        let allow_duplicates = is_allow_duplicates_active();
        if counter > 0 && !allow_duplicates {
            return Err(pyo3::exceptions::PyTypeError::new_err(
                "Multiple unnamed snapshots in one test. Use 'name=' for each, or wrap in 'karva.snapshot_settings(allow_duplicates=True)'",
            ));
        }

        compute_snapshot_name(&test_name, counter, allow_duplicates)
    };

    let test_file_path = Utf8Path::new(&test_file);
    let module_name = test_file_path.file_stem().unwrap_or("unknown");

    let snap_path = snapshot_path(test_file_path, module_name, &snapshot_name);

    let relative_test_file = test_file_path
        .file_name()
        .unwrap_or(test_file_path.as_str());

    let source = if let Some(lineno) = caller_line_number(py) {
        format!("{relative_test_file}:{lineno}::{test_name}")
    } else {
        format!("{relative_test_file}::{test_name}")
    };

    let new_snapshot = SnapshotFile {
        metadata: SnapshotMetadata {
            source: Some(source),
            ..Default::default()
        },
        content: serialized.to_string(),
    };

    let existing = read_snapshot(&snap_path)
        .map_err(|err| SnapshotMismatchError::new_err(format!("Failed to read snapshot: {err}")))?;

    if let Some(existing) = existing {
        if existing.content.trim_end() == serialized.trim_end() {
            return Ok(());
        }

        // Mismatch
        if update_mode {
            write_snapshot(&snap_path, &new_snapshot).map_err(|e| {
                SnapshotMismatchError::new_err(format!("Failed to update snapshot: {e}"))
            })?;
            return Ok(());
        }

        write_pending_snapshot(&snap_path, &new_snapshot).map_err(|e| {
            SnapshotMismatchError::new_err(format!("Failed to write pending snapshot: {e}"))
        })?;

        let display_path = display_relative(&snap_path);
        let diff = format_diff_with_path(&existing.content, serialized, &display_path);
        return Err(SnapshotMismatchError::new_err(format!(
            "Snapshot mismatch for '{snapshot_name}'.\n{diff}{SNAPSHOT_UPDATE_HINT}"
        )));
    }

    // No existing snapshot
    if update_mode {
        write_snapshot(&snap_path, &new_snapshot).map_err(|e| {
            SnapshotMismatchError::new_err(format!("Failed to write snapshot: {e}"))
        })?;
    } else {
        write_pending_snapshot(&snap_path, &new_snapshot).map_err(|e| {
            SnapshotMismatchError::new_err(format!("Failed to write pending snapshot: {e}"))
        })?;

        let pending_path = Utf8PathBuf::from(format!("{snap_path}.new"));
        let display_path = display_relative(&pending_path);
        return Err(SnapshotMismatchError::new_err(format!(
            "New snapshot for '{snapshot_name}' in {display_path}.\n{SNAPSHOT_UPDATE_HINT}"
        )));
    }

    Ok(())
}

/// Handle an inline snapshot assertion.
fn handle_inline_snapshot(
    py: Python<'_>,
    actual: &str,
    inline_value: &str,
    test_file: &str,
    test_name: &str,
    update_mode: bool,
) -> PyResult<()> {
    let expected = karva_snapshot::inline::dedent(inline_value);

    // Empty inline value is always treated as new/pending
    let is_empty = inline_value.is_empty();
    let matches = !is_empty && expected.trim_end() == actual.trim_end();

    if matches {
        return Ok(());
    }

    let CallerSource {
        file: source_file,
        line: lineno,
        function,
    } = caller_source_info(py).ok_or_else(|| {
        pyo3::exceptions::PyRuntimeError::new_err(
            "Could not determine caller source info for inline snapshot",
        )
    })?;

    if update_mode {
        // Lambdas and comprehensions have no `def` to check the call against.
        let function = (!function.starts_with('<')).then_some(function.as_str());
        return send_inline_update(&source_file, lineno, actual, function).map_err(|e| {
            SnapshotMismatchError::new_err(format!("Failed to update inline snapshot: {e}"))
        });
    }

    if !is_empty {
        let diff = format_diff(&expected, actual);
        return Err(SnapshotMismatchError::new_err(format!(
            "Inline snapshot mismatch for '{test_name}'.\n{diff}info: Re-run with `--snapshot-update` to accept."
        )));
    }

    // New inline snapshots need metadata so `karva snapshot accept` can rewrite the source.
    let test_file_path = Utf8Path::new(test_file);
    let module_name = test_file_path.file_stem().unwrap_or("unknown");
    let snapshot_name = format!("{test_name}_inline_{lineno}");
    let snap_path =
        karva_snapshot::storage::snapshot_path(test_file_path, module_name, &snapshot_name);

    let relative_test_file = test_file_path
        .file_name()
        .unwrap_or(test_file_path.as_str());

    let pending_snapshot = SnapshotFile {
        metadata: SnapshotMetadata {
            source: Some(format!("{relative_test_file}:{lineno}::{test_name}")),
            inline_source: Some(source_file),
            inline_line: Some(lineno),
        },
        content: actual.to_string(),
    };

    write_pending_snapshot(&snap_path, &pending_snapshot).map_err(|e| {
        SnapshotMismatchError::new_err(format!("Failed to write pending inline snapshot: {e}"))
    })?;

    let pending_path = Utf8PathBuf::from(format!("{snap_path}.new"));
    let display_path = display_relative(&pending_path);
    Err(SnapshotMismatchError::new_err(format!(
        "New inline snapshot for '{test_name}' in {display_path}.\n{SNAPSHOT_UPDATE_HINT}"
    )))
}

/// Locates one inline update and hands it to the controller, which writes each
/// source file once after every worker has stopped.
fn send_inline_update(
    source_file: &str,
    line: u32,
    actual: &str,
    function: Option<&str>,
) -> io::Result<()> {
    let source_path = Utf8PathBuf::try_from(path::absolute(source_file)?)
        .map_err(FromPathBufError::into_io_error)?;
    let update = InlineUpdate::locate(source_path, line, actual, function)?;
    SNAPSHOT_CONTEXT.with(|context| {
        context
            .borrow()
            .as_ref()
            .ok_or_else(|| io::Error::other("no active Karva test"))?
            .send_inline_update(update)
    })
}

/// Python frame calling a snapshot assertion.
struct CallerSource {
    file: String,
    line: u32,

    /// Name of the function whose body contains the call, which may be a helper.
    function: String,
}

/// Get the source position of the Python caller using `sys._getframe(0)`.
///
/// Since `assert_snapshot` is a `#[pyfunction]`, it doesn't create a Python frame,
/// so depth 0 gives the test function's frame.
fn caller_source_info(py: Python<'_>) -> Option<CallerSource> {
    let sys = py.import("sys").ok()?;
    let frame = sys.call_method1("_getframe", (0,)).ok()?;
    let code = frame.getattr("f_code").ok()?;
    Some(CallerSource {
        file: code.getattr("co_filename").ok()?.extract().ok()?,
        line: frame.getattr("f_lineno").ok()?.extract().ok()?,
        function: code.getattr("co_name").ok()?.extract().ok()?,
    })
}

fn caller_line_number(py: Python<'_>) -> Option<u32> {
    caller_source_info(py).map(|caller| caller.line)
}

/// Compute the snapshot name based on test name and counter.
///
/// When `allow_duplicates` is true, every unnamed snapshot gets an explicit
/// numeric suffix: `-0`, `-1`, `-2`, etc. When false (single unnamed snapshot),
/// the bare test name is used with no suffix.
fn compute_snapshot_name(test_name: &str, counter: u32, allow_duplicates: bool) -> String {
    let (base_name, param_suffix) = if let Some(paren_idx) = test_name.find('(') {
        (&test_name[..paren_idx], &test_name[paren_idx..])
    } else {
        (test_name, "")
    };

    if allow_duplicates {
        format!("{base_name}-{counter}{param_suffix}")
    } else {
        format!("{base_name}{param_suffix}")
    }
}

/// Compute snapshot name with an explicit user-provided name.
///
/// Format: `test_name--custom_name` or `test_name--custom_name(params)` for parametrized tests.
fn compute_named_snapshot(test_name: &str, custom_name: &str) -> String {
    let (base_name, param_suffix) = if let Some(paren_idx) = test_name.find('(') {
        (&test_name[..paren_idx], &test_name[paren_idx..])
    } else {
        (test_name, "")
    };
    format!("{base_name}--{custom_name}{param_suffix}")
}

/// Serialize a Python value to JSON using `json.dumps(value, sort_keys=True, indent=2)`.
fn serialize_json(py: Python<'_>, value: &Py<PyAny>) -> PyResult<String> {
    let json = py.import("json")?;
    let kwargs = pyo3::types::PyDict::new(py);
    kwargs.set_item("sort_keys", true)?;
    kwargs.set_item("indent", 2)?;
    json.call_method("dumps", (value,), Some(&kwargs))
        .map_err(|_| {
            pyo3::exceptions::PyTypeError::new_err(
                "assert_json_snapshot() value is not JSON serializable",
            )
        })?
        .extract::<String>()
}

#[cfg(test)]
mod tests {
    use super::*;
    use pyo3::types::PyString;

    #[test]
    fn snapshot_value_borrows_valid_utf8_and_owns_lossy_fallback() {
        Python::initialize();
        Python::attach(|py| {
            let valid_string = PyString::new(py, "value");
            let valid = valid_string.to_string_lossy();
            assert!(matches!(valid, Cow::Borrowed("value")));

            let surrogate = py
                .eval(cr"'value\ud800'", None, None)
                .expect("surrogate string should be valid Python")
                .cast_into::<PyString>()
                .expect("value should be a string");
            let lossy = surrogate.to_string_lossy();
            assert!(matches!(lossy, Cow::Owned(_)));
            assert_eq!(lossy, "value���");
        });
    }

    #[test]
    fn unfiltered_snapshot_value_stays_borrowed() {
        let filtered =
            apply_active_filters(Cow::Borrowed("value")).expect("filtering should succeed");

        assert!(matches!(filtered, Cow::Borrowed("value")));
    }

    #[test]
    fn serialized_python_strings_borrow_utf8_and_preserve_lossy_fallback() -> PyResult<()> {
        Python::initialize();
        Python::attach(|py| {
            let value = PyString::new(py, "snapshot value").into_any().unbind();
            let serialized = value.bind(py).str()?;
            assert!(serialized.is(value.bind(py)));
            let original = serialized.to_string_lossy();
            let pointer = original.as_ptr();
            let filtered = apply_active_filters(original)?;
            assert!(matches!(filtered, Cow::Borrowed(_)));
            assert_eq!(filtered.as_ptr(), pointer);
            let value = py.eval(c"chr(0xD800)", None, None)?.unbind();
            let serialized = value.bind(py).str()?;
            let lossy = apply_active_filters(serialized.to_string_lossy())?;
            assert!(matches!(lossy, Cow::Owned(_)));
            assert_eq!(lossy, "���");
            Ok(())
        })
    }

    #[test]
    fn test_compute_snapshot_name_single() {
        assert_eq!(compute_snapshot_name("test_foo", 0, false), "test_foo");
    }

    #[test]
    fn test_compute_snapshot_name_allow_duplicates() {
        assert_eq!(compute_snapshot_name("test_foo", 0, true), "test_foo-0");
        assert_eq!(compute_snapshot_name("test_foo", 1, true), "test_foo-1");
        assert_eq!(compute_snapshot_name("test_foo", 2, true), "test_foo-2");
    }

    #[test]
    fn test_compute_snapshot_name_parametrized() {
        assert_eq!(
            compute_snapshot_name("test_foo(a=1, b=2)", 0, false),
            "test_foo(a=1, b=2)"
        );
        assert_eq!(
            compute_snapshot_name("test_foo(a=1, b=2)", 0, true),
            "test_foo-0(a=1, b=2)"
        );
    }

    #[test]
    fn test_compute_named_snapshot() {
        assert_eq!(
            compute_named_snapshot("test_foo", "header"),
            "test_foo--header"
        );
    }

    #[test]
    fn test_compute_named_snapshot_parametrized() {
        assert_eq!(
            compute_named_snapshot("test_foo(x=1)", "header"),
            "test_foo--header(x=1)"
        );
    }
}
