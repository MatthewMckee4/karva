//! Process reaping and completion polling for [`super::WorkerSupervisor`].

use std::process::ExitStatus;
use std::time::{Duration, Instant};

use anyhow::Result;
use crossbeam_channel::{Receiver, TryRecvError};
use karva_ipc::{ControllerServer, WorkerConnectionClose};
use karva_logging::time::format_duration;
use karva_metadata::MaxFail;

use super::super::dispatcher::{CrashCheckpoint, CrashedWorker, EventDispatcher};
use super::super::growth::Growth;
use super::super::output::termination_description;
use super::super::process_control;
use super::super::worker::Worker;
use super::super::{
    CANCELLATION_EVENT_SETTLE, FINISHED_WORKER_EXIT_ALLOWANCE, WORKER_POLL_INTERVAL,
    WORKER_TRANSITION_POLL_INTERVAL,
};
use super::WorkerSupervisor;
use crate::partition::CompletedTestIndex;

/// How `wait_for_completion` exited.
#[derive(Debug)]
pub(in crate::orchestration) enum WaitOutcome {
    /// Every worker exited on its own.
    AllCompleted,

    /// Ctrl+C was received; remaining workers must be killed.
    Cancelled,

    /// A worker hit the fail-fast budget; remaining workers must be killed.
    FailFast,

    /// The run timeout elapsed before the workers finished.
    TimedOut,

    /// One or more workers exited unexpectedly.
    WorkersCrashed(Vec<CrashedWorker>),

    /// The only worker is slow enough to share its tests between `workers`.
    NeedsWorkers {
        /// Worker holding every test.
        worker_id: usize,

        /// Total workers the run should have.
        workers: usize,
    },

    /// A worker gave up the tests at these positions in its assignment.
    TestsReleased {
        /// Worker that no longer runs them.
        worker_id: usize,

        /// Positions in that worker's assignment.
        positions: Vec<usize>,
    },
}

impl WorkerSupervisor {
    fn reap_finished(&mut self, server: &mut ControllerServer) -> Result<Vec<CrashedWorker>> {
        let mut running = Vec::new();
        let mut crashed = Vec::new();
        for mut worker in self.workers.drain(..) {
            let status = if let Some(status) = worker.exit_status() {
                Ok(Some(status))
            } else {
                #[cfg(unix)]
                let status = reap_exited_process_group(&mut worker);
                #[cfg(not(unix))]
                let status = reap_exited_job(&mut worker);
                status
            };
            let status = match status {
                Ok(None) if self.dispatcher.worker_timed_out(worker.id()) => {
                    force_kill_timed_out_worker(&mut worker)
                }
                status => status,
            };
            match status {
                Ok(Some(status)) => {
                    if !worker.has_exit_status() {
                        worker.observe_exit(status, server.worker_event_count(worker.id()));
                    }
                    let controller_authenticated = server.worker_started(worker.id())?;
                    if !controller_authenticated {
                        server.retire_worker_startup(worker.id())?;
                    }
                    let controller_connected =
                        controller_authenticated && !server.worker_disconnected(worker.id());
                    let output_or_events_pending = controller_connected || !worker.output_drained();
                    let mut connection_close = WorkerConnectionClose::Complete;
                    if output_or_events_pending {
                        if controller_connected {
                            let event_count = server.worker_event_count(worker.id());
                            if event_count != worker.event_count() {
                                worker.note_event_count(event_count);
                            }
                        }
                        if !worker.drain_limit_reached() {
                            running.push(worker);
                            continue;
                        }
                        if controller_connected {
                            connection_close = server.close_worker_connection(worker.id())?;
                            self.dispatcher.dispatch_pending(server)?;
                            if self.dispatcher.has_released_tests() {
                                running.push(worker);
                                continue;
                            }
                        }
                        worker.mark_forced_disconnect();
                    }
                    let completed =
                        status.success() && self.dispatcher.worker_completed(worker.id());
                    if output_or_events_pending {
                        if completed {
                            tracing::warn!(target: "karva_runner::orchestration",
                                worker_id = worker.id(),
                                limit_ms = CANCELLATION_EVENT_SETTLE.as_millis(),
                                "worker output drain limit reached; final output may be incomplete"
                            );
                        } else {
                            tracing::warn!(target: "karva_runner::orchestration",
                                worker_id = worker.id(),
                                limit_ms = CANCELLATION_EVENT_SETTLE.as_millis(),
                                "worker output drain limit reached; final output and results may be incomplete"
                            );
                        }
                    }
                    worker.join_output();
                    let active = server.take_worker_checkpoint(worker.id())?;
                    if completed {
                        worker.join_stderr(false);
                        tracing::info!(target: "karva_runner::orchestration",
                            "Worker {} completed successfully in {}",
                            worker.id(),
                            format_duration(worker.duration()),
                        );
                    } else {
                        let duration = worker.duration();
                        let stderr = worker.join_stderr(true);
                        if self.dispatcher.worker_timed_out(worker.id()) {
                            tracing::info!(target: "karva_runner::orchestration", worker_id = worker.id(),
                                "worker terminated after reporting a synchronous test timeout");
                        } else {
                            tracing::error!(target: "karva_runner::orchestration",
                                "Worker {} failed with {} in {}",
                                worker.id(),
                                termination_description(status),
                                format_duration(duration),
                            );
                        }
                        let checkpoint = match connection_close {
                            WorkerConnectionClose::Complete => CrashCheckpoint::Complete(active),
                            WorkerConnectionClose::Forced => CrashCheckpoint::DrainLimited(active),
                        };
                        crashed.push(CrashedWorker {
                            id: worker.id(),
                            partition: worker.take_partition(),
                            status,
                            stderr,
                            checkpoint,
                            controller_authenticated,
                        });
                    }
                }
                Ok(None) => running.push(worker),
                Err(error) => {
                    tracing::error!(target: "karva_runner::orchestration", "Error waiting on worker {}: {}", worker.id(), error);
                    running.push(worker);
                }
            }
        }
        self.workers = running;
        Ok(crashed)
    }

    /// Reaps children during termination without classifying their exits.
    ///
    /// Windows keeps unfinished workers owned until the grace deadline even when
    /// their leaders exit, so the final Job Object kill covers descendants too.
    pub(in crate::orchestration) fn reap_during_shutdown(&mut self) {
        self.workers.retain_mut(|worker| {
            #[cfg(unix)]
            let status = shutdown_status(worker);
            #[cfg(not(unix))]
            let status = shutdown_status(worker, self.dispatcher.worker_completed(worker.id()));
            match status {
                Ok(Some(_)) => {
                    worker.mark_forced_disconnect();
                    worker.join_output();
                    worker.join_stderr(false);
                    false
                }
                Ok(None) => true,
                Err(error) => {
                    tracing::error!(target: "karva_runner::orchestration", "Error waiting on worker {}: {}", worker.id(), error);
                    true
                }
            }
        });
    }

    /// Evaluates invocation-wide stop policy for polls and phase transitions.
    ///
    /// A disconnected shutdown channel has the same meaning as cancellation.
    pub(in crate::orchestration) fn stop_outcome(
        &self,
        shutdown_rx: Option<&Receiver<()>>,
        max_fail: MaxFail,
        deadline: Option<Instant>,
    ) -> Option<WaitOutcome> {
        if let Some(rx) = shutdown_rx {
            match rx.try_recv() {
                Ok(()) | Err(TryRecvError::Disconnected) => {
                    tracing::info!(target: "karva_runner::orchestration", "Shutdown requested — stopping remaining workers");
                    return Some(WaitOutcome::Cancelled);
                }
                Err(TryRecvError::Empty) => {}
            }
        }

        if max_fail.is_exceeded_by(self.dispatcher.failure_count()) {
            tracing::info!(target: "karva_runner::orchestration", "Failure budget exhausted — stopping remaining workers");
            return Some(WaitOutcome::FailFast);
        }

        if let Some(deadline) = deadline
            && Instant::now() >= deadline
        {
            tracing::info!(target: "karva_runner::orchestration", "Run timeout exceeded — stopping remaining workers");
            return Some(WaitOutcome::TimedOut);
        }

        None
    }

    /// Checks whether the only worker needs help.
    fn growth_outcome(&mut self) -> Option<WaitOutcome> {
        if !self.dispatcher.first_test_ready() {
            return None;
        }
        let growth = self.growth.as_mut()?;
        let worker_id = growth.worker_id();
        let worker = self
            .workers
            .iter()
            .find(|worker| worker.id() == worker_id)?;
        let workers = growth.workers_needed(Instant::now(), || {
            let completed = self.dispatcher.completed_test_keys();
            let tests = worker.partition();
            let unfinished = tests.unfinished(&CompletedTestIndex::new(&completed)).len();
            (tests.test_count() - unfinished, unfinished)
        })?;
        Some(WaitOutcome::NeedsWorkers { worker_id, workers })
    }

    /// Polls quickly while any worker is connecting, exiting, or releasing tests.
    fn poll_interval(&self, server: &ControllerServer) -> Result<Duration> {
        if self.growth.as_ref().is_some_and(Growth::is_waiting) {
            return Ok(WORKER_TRANSITION_POLL_INTERVAL);
        }
        for worker in &self.workers {
            if server.worker_disconnected(worker.id()) || !server.worker_started(worker.id())? {
                return Ok(WORKER_TRANSITION_POLL_INTERVAL);
            }
        }
        Ok(WORKER_POLL_INTERVAL)
    }

    /// Whether `condition` holds for every live worker generation.
    fn all_workers(&self, condition: impl Fn(&EventDispatcher, usize) -> bool) -> bool {
        self.workers
            .iter()
            .all(|worker| condition(&self.dispatcher, worker.id()))
    }

    /// Wait for all workers to complete.
    ///
    /// Returns early if a message is received on `shutdown_rx`, the global
    /// failure budget is exhausted, or `deadline` passes. Finished workers are reaped at the
    /// top of each iteration before any of those conditions are checked, so a
    /// run that completes just as the deadline passes (or a signal arrives) is
    /// reported as `AllCompleted` rather than `TimedOut`/`Cancelled`.
    ///
    /// `deadline` is the absolute instant at which the whole run times out; it
    /// is computed before collection so the limit covers the entire run.
    ///
    /// With `finished_is_final`, the run also completes once every remaining
    /// worker has finished and used up its exit allowance, and the deadline no
    /// longer applies. The caller must then terminate the remaining workers.
    pub(in crate::orchestration) fn wait_for_completion(
        &mut self,
        shutdown_rx: Option<&Receiver<()>>,
        server: &mut ControllerServer,
        max_fail: MaxFail,
        mut deadline: Option<Instant>,
        finished_is_final: bool,
    ) -> Result<WaitOutcome> {
        if self.workers.is_empty() {
            return Ok(WaitOutcome::AllCompleted);
        }

        tracing::info!(target: "karva_runner::orchestration",
            "Waiting for {} workers to complete (Ctrl+C to cancel)",
            self.workers.len()
        );

        loop {
            self.dispatcher.dispatch_pending(server)?;
            // Reassign released tests before their worker can be reaped, so that
            // neither completion nor crash recovery sees them as its own.
            if let Some((worker_id, positions)) = self.dispatcher.take_released_tests() {
                self.growth = None;
                return Ok(WaitOutcome::TestsReleased {
                    worker_id,
                    positions,
                });
            }
            let crashed = self.reap_finished(server)?;
            if !crashed.is_empty() {
                return Ok(WaitOutcome::WorkersCrashed(crashed));
            }

            if self.workers.is_empty() {
                self.dispatcher.finish(server)?;
                let missing = self.dispatcher.missing_workers();
                if !missing.is_empty() {
                    anyhow::bail!("Karva workers {missing:?} exited without sending results");
                }
                tracing::info!(target: "karva_runner::orchestration", "All workers completed");
                return Ok(WaitOutcome::AllCompleted);
            }

            if finished_is_final && self.all_workers(EventDispatcher::worker_completed) {
                if self.all_workers(EventDispatcher::exit_allowance_elapsed) {
                    tracing::info!(target: "karva_runner::orchestration",
                        limit_ms = FINISHED_WORKER_EXIT_ALLOWANCE.as_millis(),
                        "Finished workers did not exit within the limit — stopping them");
                    return Ok(WaitOutcome::AllCompleted);
                }
                deadline = None;
            }

            if let Some(outcome) = self.stop_outcome(shutdown_rx, max_fail, deadline) {
                return Ok(outcome);
            }

            if let Some(outcome) = self.growth_outcome() {
                return Ok(outcome);
            }

            server.wait_for_disconnect(self.poll_interval(server)?);
        }
    }
}

/// Bypasses native exit handlers after the worker has flushed its timeout result.
/// Unix leaders remain retained until the whole process group has been killed.
fn force_kill_timed_out_worker(worker: &mut Worker) -> std::io::Result<Option<ExitStatus>> {
    #[cfg(unix)]
    if let Err(error) = process_control::force_kill(worker.child()) {
        // macOS can reject a group signal while its last member is exiting,
        // before that exit is waitable. Retain the leader and poll again.
        if error.kind() == std::io::ErrorKind::PermissionDenied {
            return reap_exited_process_group(worker);
        }
        return Err(error);
    }
    #[cfg(not(unix))]
    if let Err(error) = process_control::force_kill(worker.child_mut())
        && worker.try_wait()?.is_none()
    {
        return Err(error);
    }
    worker.wait().map(Some)
}

/// Observes one child during graceful shutdown without exposing a recycled
/// Unix process-group id.
///
/// Unix workers remain unreaped until either they are force-killed at the grace
/// deadline or their leader exits. Once a leader exits, any remaining group
/// members are killed before `wait` releases the numeric process-group id.
#[cfg(unix)]
fn shutdown_status(worker: &mut Worker) -> std::io::Result<Option<ExitStatus>> {
    if let Some(status) = worker.exit_status() {
        return Ok(Some(status));
    }
    reap_exited_process_group(worker)
}

/// Observes one Windows worker during graceful shutdown.
///
/// A completed worker's descendants end with it, as they do in an uninterrupted
/// run. An unfinished worker's descendants keep the rest of the grace period.
#[cfg(not(unix))]
fn shutdown_status(worker: &mut Worker, completed: bool) -> std::io::Result<Option<ExitStatus>> {
    if completed {
        return match worker.exit_status() {
            Some(status) => Ok(Some(status)),
            None => reap_exited_job(worker),
        };
    }
    worker.try_wait().map(|_| None)
}

/// Reaps a Windows worker only after terminating every descendant in its Job Object.
#[cfg(not(unix))]
fn reap_exited_job(worker: &mut Worker) -> std::io::Result<Option<ExitStatus>> {
    let Some(_status) = worker.try_wait()? else {
        return Ok(None);
    };
    process_control::force_kill(worker.child_mut())?;
    worker.wait().map(Some)
}

/// Reaps an exited Unix group leader only after terminating every descendant.
///
/// Keeping the leader waitable reserves its numeric process-group id, so the
/// group signal cannot target an unrelated process after id reuse. This applies
/// to successful workers too: subprocesses created by a test remain owned by
/// that worker generation after the Python runtime reports completion.
#[cfg(unix)]
fn reap_exited_process_group(worker: &mut Worker) -> std::io::Result<Option<ExitStatus>> {
    if !process_control::has_exited(worker.child())? {
        return Ok(None);
    }
    if let Err(error) = process_control::force_kill(worker.child())
        && error.kind() != std::io::ErrorKind::PermissionDenied
    {
        tracing::warn!(target: "karva_runner::orchestration",
            worker_id = worker.id(),
            "failed to clean up worker process group: {error}"
        );
    }
    worker.child_mut().wait().map(Some)
}
