//! Project traversal and import-aware discovery models.

pub mod discoverer;
mod error;
pub mod models;
pub mod visitor;

use camino::Utf8Path;
pub use discoverer::StandardDiscoverer;
pub use error::{DiscoveryError, DiscoveryIssue, DiscoveryOutput};
pub use models::function::DiscoveredTestFunction;
pub use models::module::DiscoveredModule;
pub use models::package::DiscoveredPackage;
use pyo3::prelude::*;

/// Preserve the interpreter's search order when the root is already present.
/// Return the modified list only when the caller may need to undo an insertion.
fn ensure_import_root<'py>(
    py: Python<'py>,
    root: &Utf8Path,
) -> PyResult<Option<Bound<'py, PyAny>>> {
    let path = py.import("sys")?.getattr("path")?;
    if path.contains(root.as_str())? {
        return Ok(None);
    }
    path.call_method1("insert", (0, root.as_str()))?;
    Ok(Some(path))
}
