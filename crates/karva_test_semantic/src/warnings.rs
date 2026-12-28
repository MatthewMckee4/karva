//! Python warning capture spanning collection or one setup/call/teardown attempt.

use std::sync::{Mutex, PoisonError};

use karva_diagnostic::{Diagnostic, Severity, TestWarning};
use pyo3::exceptions::PyAttributeError;
use pyo3::intern;
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDict, PyList, PyTuple};

use crate::Context;
use crate::utils::sys_module;

/// An entered Python capture window that must be finished after user code.
pub struct WarningCapture(Py<PyAny>);

/// Private capture implementation retained for the embedded interpreter.
static CAPTURE_CLASS: PyOnceLock<Py<PyAny>> = PyOnceLock::new();

impl WarningCapture {
    /// Validates filters before entering a window with isolated warning state.
    pub(super) fn start<'a>(
        py: Python<'_>,
        filters: impl IntoIterator<Item = &'a String>,
    ) -> PyResult<Self> {
        let class = CAPTURE_CLASS.get_or_try_init(py, || {
            Ok::<_, PyErr>(
                py.import("karva._warnings")?
                    .getattr("WarningCapture")?
                    .unbind(),
            )
        })?;
        let filters = PyList::new(py, filters)?;
        let capture = class.call1(py, (filters, Py::new(py, WarningRegistries::default())?))?;
        capture.call_method0(py, "__enter__")?;
        Ok(Self(capture))
    }

    /// Restores Python state and forwards every unconsumed warning over IPC.
    pub(super) fn finish(
        self,
        py: Python<'_>,
        context: &Context<'_>,
        test: Option<&str>,
        attempt: Option<u32>,
    ) -> PyResult<()> {
        let records: Vec<(String, String, String, u32)> =
            self.0.call_method0(py, "finish")?.extract(py)?;
        for (message, category, filename, lineno) in records {
            let filename = camino::Utf8Path::new(&filename)
                .strip_prefix(context.cwd())
                .map_or_else(|_| filename.clone(), ToString::to_string);
            context.report_warning(TestWarning {
                category,
                message,
                filename,
                lineno,
                test: test.map(ToString::to_string),
                attempt,
            });
        }
        Ok(())
    }
}

/// Namespaces holding a registry when the last window closed, or `None` when
/// code outside a window may have added one since.
///
/// Closing a window scans every module, so opening the next one straight away
/// can skip the same scan. Finalizers and value formatting can still warn in
/// between. Python ignores such a registry inside the window, because opening it
/// changes the filter version, and closing the window removes the registry.
static OUTSIDE_REGISTRIES: Mutex<Option<Vec<Py<PyDict>>>> = Mutex::new(None);

/// Makes the next window look for registries in every module.
///
/// Call this before running fixtures between windows.
pub fn rescan_registries() {
    take_outside_registries();
}

fn take_outside_registries() -> Option<Vec<Py<PyDict>>> {
    OUTSIDE_REGISTRIES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
}

/// Whether another Python thread could create registries between windows.
fn has_other_threads(py: Python<'_>) -> PyResult<bool> {
    let threads = sys_module(py)?.call_method0(intern!(py, "_current_frames"))?;
    Ok(threads.len()? > 1)
}

/// Isolates suppression dictionaries without interpreting a Python loop for every
/// imported module on every test attempt. New registries are removed even when
/// their warnings were ignored or their contents were assigned directly.
#[pyclass]
#[derive(Default)]
struct WarningRegistries {
    /// Original dictionary identities and contents, retained until restoration.
    saved: Vec<SavedRegistry>,
}

/// One registry that existed before the capture window.
struct SavedRegistry {
    namespace: Py<PyDict>,

    original: Py<PyAny>,

    contents: Py<PyAny>,
}

#[pymethods]
impl WarningRegistries {
    /// Clears suppression while keeping original objects alive for restoration.
    fn start(&mut self, py: Python<'_>) -> PyResult<()> {
        if let Some(namespaces) = take_outside_registries()
            && !has_other_threads(py)?
        {
            for namespace in namespaces {
                self.save(namespace.into_bound(py))?;
            }
            return Ok(());
        }
        let modules = module_snapshot(py)?;
        for module in modules.iter_borrowed() {
            if let Some(namespace) = module_namespace(&module)? {
                self.save(namespace)?;
            }
        }
        Ok(())
    }

    /// Removes registries created inside the window and restores saved contents.
    fn finish(&mut self, py: Python<'_>) -> PyResult<()> {
        let modules = module_snapshot(py)?;
        let key = intern!(py, "__warningregistry__");
        for module in modules.iter_borrowed() {
            if let Some(namespace) = module_namespace(&module)?
                && namespace.contains(key)?
            {
                namespace.del_item(key)?;
            }
        }
        let mut outside = Vec::with_capacity(self.saved.len());
        for saved in self.saved.drain(..) {
            let original = saved.original.bind(py);
            original.call_method0(intern!(py, "clear"))?;
            original.call_method1(intern!(py, "update"), (saved.contents,))?;
            saved.namespace.bind(py).set_item(key, original)?;
            outside.push(saved.namespace);
        }
        *OUTSIDE_REGISTRIES
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(outside);
        Ok(())
    }
}

impl WarningRegistries {
    /// Saves and clears the registry of one namespace, if it has one.
    fn save(&mut self, namespace: Bound<'_, PyDict>) -> PyResult<()> {
        let py = namespace.py();
        if let Some(registry) = namespace.get_item(intern!(py, "__warningregistry__"))?
            && registry.is_instance_of::<PyDict>()
        {
            self.saved.push(SavedRegistry {
                namespace: namespace.unbind(),
                original: registry.clone().unbind(),
                contents: registry.call_method0(intern!(py, "copy"))?.unbind(),
            });
            registry.call_method0(intern!(py, "clear"))?;
        }
        Ok(())
    }
}

/// Freezes iteration before registry callbacks can change the imported modules.
fn module_snapshot(py: Python<'_>) -> PyResult<Bound<'_, PyTuple>> {
    let modules = sys_module(py)?.getattr(intern!(py, "modules"))?;
    // Every test scans all loaded modules twice, so copy in bulk when possible.
    if let Ok(modules) = modules.cast_exact::<PyDict>() {
        return Ok(modules.values().to_tuple());
    }
    py.get_type::<PyTuple>()
        .call1((modules.call_method0("values")?,))?
        .cast_into()
        .map_err(Into::into)
}

/// Uses module dictionaries directly, preserving support for non-module entries
/// in `sys.modules` that expose a dictionary namespace.
fn module_namespace<'py>(module: &Bound<'py, PyAny>) -> PyResult<Option<Bound<'py, PyDict>>> {
    if let Ok(module) = module.cast::<PyModule>() {
        return Ok(Some(module.dict()));
    }
    match module.getattr(intern!(module.py(), "__dict__")) {
        Ok(namespace) => Ok(namespace.cast_into::<PyDict>().ok()),
        Err(error) if error.is_instance_of::<PyAttributeError>(module.py()) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Warning infrastructure failures must fail the run rather than hide warnings.
pub fn warning_capture_error(error: &PyErr) -> Diagnostic {
    Diagnostic::new("warning-policy", Severity::Error, error.to_string())
}
