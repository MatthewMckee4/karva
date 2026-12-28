//! Reruns tests when Python files change.

use std::collections::{BTreeSet, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::Result;
use colored::Colorize;
use crossbeam_channel::{Receiver, unbounded};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};

use karva_cli::SubTestCommand;
use karva_logging::Printer;
use karva_project::Project;
use karva_runner::ParallelTestConfig;

use super::print_test_output;

/// How long after a first change further changes join the same rerun.
const DEBOUNCE_WINDOW: Duration = Duration::from_millis(200);

/// One reported change to a Python file.
struct FileChange {
    path: PathBuf,
    reported_at: Instant,
}

/// Whether `path` still holds exactly what Karva wrote to it.
///
/// `rewritten_sources` maps canonical paths to the contents the latest run wrote.
fn is_unchanged_rewrite(path: &Path, rewritten_sources: &HashMap<PathBuf, String>) -> bool {
    if !rewritten_sources.is_empty()
        && let Ok(canonical) = path.canonicalize()
        && let Some(written) = rewritten_sources.get(&canonical)
    {
        std::fs::read_to_string(canonical).is_ok_and(|current| current == *written)
    } else {
        false
    }
}

/// Reports changes to Python files under `root` until the watcher is dropped.
fn watch_python_files(root: &Path) -> Result<(RecommendedWatcher, Receiver<FileChange>)> {
    let (sender, receiver) = unbounded();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<Event>| {
        let event = match event {
            Ok(event) => event,
            Err(err) => {
                tracing::warn!("Failed to receive a file change: {err}");
                return;
            }
        };
        // Linux reports every file a test run opens as an access.
        if event.kind.is_access() {
            return;
        }
        let reported_at = Instant::now();
        for path in event.paths {
            if path.extension().is_some_and(|extension| extension == "py")
                && let Err(err) = sender.send(FileChange { path, reported_at })
            {
                tracing::debug!("Watch session ended before a file change was sent: {err}");
            }
        }
    })?;
    watcher.watch(root, RecursiveMode::Recursive)?;
    Ok((watcher, receiver))
}

/// Collects `first` and every change reported within its debounce window or already queued.
fn collect_changes(first: FileChange, changes: &Receiver<FileChange>) -> BTreeSet<PathBuf> {
    let deadline = first.reported_at + DEBOUNCE_WINDOW;
    let mut paths = BTreeSet::from([first.path]);
    while let Ok(change) = changes.recv_deadline(deadline) {
        paths.insert(change.path);
    }
    paths
}

/// Runs the suite once and prints its results, reporting errors without ending the session.
///
/// Returns the source files Karva rewrote, as in [`karva_runner::RunOutput::rewritten_sources`].
fn run_and_print(
    project: &Project,
    config: &ParallelTestConfig,
    sub_command: &SubTestCommand,
    printer: Printer,
    durations: Option<usize>,
) -> HashMap<PathBuf, String> {
    let start_time = Instant::now();
    match karva_runner::run_parallel_tests(project, config, sub_command, printer) {
        Ok(output) => {
            if let Err(err) = print_test_output(
                printer,
                start_time,
                &output.results,
                durations,
                !sub_command.verbosity.level().is_default(),
            ) {
                tracing::error!("Failed to print test output: {err}");
            }
            if output.timed_out
                && let Err(err) = super::print_run_timed_out(printer)
            {
                tracing::error!("Failed to print run timeout message: {err}");
            }
            output.rewritten_sources
        }
        Err(err) => {
            let mut stderr = std::io::stderr().lock();
            if let Err(write_err) = writeln!(stderr, "{} {err}", "error:".red().bold()) {
                tracing::error!("Failed to print test runner error: {write_err}");
            }
            HashMap::new()
        }
    }
}

fn print_watching_message(printer: Printer) -> Result<()> {
    let mut stdout = printer.stream_for_message().lock();
    writeln!(stdout)?;
    writeln!(
        stdout,
        "{}",
        "Watching for file changes... (Ctrl+C to stop)".dimmed()
    )?;
    Ok(())
}

/// Runs the suite, then reruns it after each change until interrupted.
pub fn run_watch_loop(
    project: &Project,
    config: &ParallelTestConfig,
    sub_command: &SubTestCommand,
    printer: Printer,
    durations: Option<usize>,
) -> Result<()> {
    // Watch before the first run so that a file saved during it is not missed.
    let (_watcher, changes) = watch_python_files(project.cwd().as_std_path())?;

    let mut rewritten_sources = run_and_print(project, config, sub_command, printer, durations);

    let shutdown_rx = karva_runner::shutdown_receiver();

    print_watching_message(printer)?;

    loop {
        crossbeam_channel::select! {
            recv(shutdown_rx) -> _ => {
                break;
            }
            recv(changes) -> change => {
                let Ok(change) = change else {
                    break;
                };

                let mut changed_paths = collect_changes(change, &changes);
                changed_paths.retain(|path| !is_unchanged_rewrite(path, &rewritten_sources));
                if changed_paths.is_empty() {
                    continue;
                }

                // Clear screen
                {
                    if let Err(err) = std::io::stdout().write_all(b"\x1B[2J\x1B[1;1H") {
                        tracing::warn!("Failed to clear terminal before watch rerun: {err}");
                    }
                }

                {
                    let mut stdout = printer.stream_for_message().lock();
                    writeln!(stdout, "{}", "File changes detected:".bold())?;
                    let cwd = project.cwd().as_std_path();
                    for path in &changed_paths {
                        let display = path.strip_prefix(cwd).unwrap_or(path);
                        writeln!(stdout, "  {}", display.display().to_string().dimmed())?;
                    }
                    writeln!(stdout)?;
                }

                rewritten_sources = run_and_print(project, config, sub_command, printer, durations);

                print_watching_message(printer)?;
            }
        }
    }

    Ok(())
}
