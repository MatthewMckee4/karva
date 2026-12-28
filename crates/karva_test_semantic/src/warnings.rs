//! Python warning capture spanning collection or one setup/call/teardown attempt.

use karva_diagnostic::{Diagnostic, Severity, TestWarning};
use pyo3::intern;
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDict, PyList};

use self::registries::registry_namespaces;
use crate::Context;

mod registries;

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
        let key = intern!(py, "__warningregistry__");
        for namespace in registry_namespaces(py)? {
            if let Some(registry) = namespace.get_item(key)?
                && registry.is_instance_of::<PyDict>()
            {
                self.saved.push(SavedRegistry {
                    namespace: namespace.unbind(),
                    original: registry.clone().unbind(),
                    contents: registry.call_method0("copy")?.unbind(),
                });
            }
        }
        // Clearing only after every copy keeps the contents of a registry that is
        // reachable twice, such as `posixpath` through `os.path`.
        for saved in &self.saved {
            saved.original.bind(py).call_method0("clear")?;
        }
        Ok(())
    }

    /// Removes registries created inside the window and restores saved contents.
    fn finish(&mut self, py: Python<'_>) -> PyResult<()> {
        let key = intern!(py, "__warningregistry__");
        for namespace in registry_namespaces(py)? {
            if namespace.contains(key)? {
                namespace.del_item(key)?;
            }
        }
        for saved in self.saved.drain(..) {
            let original = saved.original.bind(py);
            original.call_method0("clear")?;
            original.call_method1("update", (saved.contents,))?;
            saved.namespace.bind(py).set_item(key, original)?;
        }
        Ok(())
    }
}

/// Warning infrastructure failures must fail the run rather than hide warnings.
pub fn warning_capture_error(error: &PyErr) -> Diagnostic {
    Diagnostic::new("warning-policy", Severity::Error, error.to_string())
}
