//! `PyO3` bridge from Python package entry points to controller and worker runtimes.

use std::ffi::OsString;

use karva::karva_main;
use karva_test_semantic::init_module;
use karva_worker::runtime::karva_worker_main;
#[cfg(target_os = "macos")]
use mimalloc::MiMalloc;
use pyo3::prelude::*;

/// Uses mimalloc for Rust allocations in macOS controllers and workers.
///
/// Workers make many small allocations for each test, and the controller frees them
/// from several threads. Running 253,352 empty tests on macOS arm64 took 66G worker
/// and 5.0G controller instructions, against 76G and 6.6G with the system allocator.
#[cfg(target_os = "macos")]
#[global_allocator]
static ALLOCATOR: MiMalloc = MiMalloc;

/// Skip the interpreter path and an optional leading `"python"` argument.
///
/// When invoked via `python -m karva`, the arg list starts with the
/// interpreter path followed by `"python"` — both need to be stripped
/// before the real CLI parser sees the arguments.
fn filter_args(args: Vec<OsString>) -> Vec<OsString> {
    let mut args: Vec<_> = args.into_iter().skip(1).collect();
    if let Some(arg) = args.first() {
        if arg.to_string_lossy() == "python" {
            args.remove(0);
        }
    }
    args
}

#[pyfunction]
/// Runs controller using Python process arguments and returns its exit code.
pub(crate) fn karva_run() -> i32 {
    karva_main(filter_args).to_i32()
}

#[pyfunction]
/// Runs worker using controller bootstrap identity and returns its exit code.
pub(crate) fn karva_worker_run() -> i32 {
    karva_worker_main().to_i32()
}

#[pymodule]
/// Registers CLI entry points and Karva's Python-facing testing API.
fn _karva(py: Python<'_>, m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(
        karva_coverage_runtime::coverage_child_start,
        m
    )?)?;
    m.add_function(wrap_pyfunction!(karva_run, m)?)?;
    m.add_function(wrap_pyfunction!(karva_worker_run, m)?)?;
    init_module(py, m)?;
    Ok(())
}
