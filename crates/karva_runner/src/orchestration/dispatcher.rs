//! Event ordering and controller-owned test state.
//!
//! Reader threads only decode complete IPC frames. This module applies those
//! frames serially so result aggregation and active-test attribution have one
//! owner.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::process::ExitStatus;
use std::time::{Duration, Instant};

use anyhow::Result;
use camino::Utf8Path;
use karva_diagnostic::{AggregatedResults, TestCaseAttempt, TestCaseOutcome, TestCaseResult};
use karva_ipc::{ControllerServer, WorkerCheckpoint, WorkerEvent};
use karva_python_semantic::{QualifiedTestName, TestCacheKey};

use super::FINISHED_WORKER_EXIT_ALLOWANCE;
use super::config::TestResultRetention;
use super::inline_updates::InlineUpdates;
use crate::partition::Partition;

/// Linearizes worker events into controller-owned run state.
#[derive(Default)]
pub(super) struct EventDispatcher {
    /// Worker generations allowed to send events for the current run.
    expected_workers: HashSet<usize>,

    /// When each worker generation's terminal lifecycle event was applied.
    completed_workers: HashMap<usize, Instant>,

    /// Results and diagnostics aggregated across every worker generation.
    results: AggregatedResults,

    /// Synthetic crash results deferred until recovery no longer needs the
    /// duration map as exact `TestFinished` membership.
    crashed_tests: Vec<CrashedTest>,

    /// Completed case bodies retained for final report formats.
    result_retention: TestResultRetention,

    /// Timeout events waiting for their worker generation to be reaped.
    timed_out_workers: HashMap<usize, TimedOutWorker>,

    /// Earlier attempts awaiting a final result from a replacement interpreter.
    timeout_history: HashMap<TestCacheKey, TimeoutHistory>,

    /// Whether the worker whose tests may be shared has set up its first one.
    first_test_ready: bool,

    /// Tests a worker gave up on request, until the controller reassigns them.
    released_tests: Option<(usize, Vec<usize>)>,

    /// Inline snapshot values written after every worker has stopped.
    inline_updates: InlineUpdates,
}

/// Flushed timeout event, retained until process exit establishes safe retry isolation.
struct TimedOutWorker {
    cache_key: TestCacheKey,
    result: TestCaseResult,
    fail_on_flaky: bool,
    junit_fail_on_flaky: bool,
}

/// Attempt history retained only for cases still eligible to retry.
struct TimeoutHistory {
    attempts: Vec<TestCaseAttempt>,
    next_attempt: u32,
    max_attempts: u32,
    fail_on_flaky: bool,
    junit_fail_on_flaky: bool,
}

/// Unexpected test termination retained until crash recovery completes.
struct CrashedTest {
    /// Last refined display name reported by the worker.
    name: String,

    /// Stable case identity excluded from committed-result membership.
    cache_key: TestCacheKey,

    /// Time from the latest start checkpoint until process exit.
    duration: Duration,

    /// Platform-specific process termination description.
    termination: String,

    /// Bounded worker stderr included in the final diagnostic.
    stderr: String,
}

/// Unexpected worker exit plus state needed to report and retry it.
#[derive(Debug)]
pub(super) struct CrashedWorker {
    /// Worker generation that exited unexpectedly.
    pub(super) id: usize,

    /// Remaining selection eligible for replacement execution.
    pub(super) partition: Partition,

    /// Exit status captured before process reaping.
    pub(super) status: ExitStatus,

    /// Bounded stderr diagnostic captured from the worker.
    pub(super) stderr: String,

    /// Final checkpoint plus whether forced reader shutdown could have lost a frame.
    pub(super) checkpoint: CrashCheckpoint,

    /// Whether the process authenticated its controller connection before exit.
    pub(super) controller_authenticated: bool,
}

/// Active-test state recovered from one failed worker connection.
#[derive(Debug)]
pub(super) enum CrashCheckpoint {
    /// The reader reached EOF before recovery inspected its final state.
    Complete(Option<WorkerCheckpoint>),

    /// The reader was force-closed before its final state could be trusted.
    ///
    /// The last decoded checkpoint is diagnostic context only; later frames
    /// may have completed it or started another test.
    DrainLimited(Option<WorkerCheckpoint>),
}

impl EventDispatcher {
    /// Allocates run aggregation with capacity matching its retention policy.
    pub(super) fn with_test_capacity(
        test_capacity: usize,
        result_retention: TestResultRetention,
    ) -> Self {
        let test_case_capacity = match result_retention {
            TestResultRetention::FailuresAndRetries => 0,
            TestResultRetention::All => test_capacity,
        };
        Self {
            expected_workers: HashSet::new(),
            completed_workers: HashMap::new(),
            results: AggregatedResults::with_test_case_capacity(test_case_capacity),
            crashed_tests: Vec::new(),
            result_retention,
            timed_out_workers: HashMap::new(),
            timeout_history: HashMap::new(),
            first_test_ready: false,
            released_tests: None,
            inline_updates: InlineUpdates::default(),
        }
    }

    /// Admits one worker generation before its process can send events.
    pub(super) fn register_worker(&mut self, worker_id: usize) {
        self.expected_workers.insert(worker_id);
    }

    /// Applies every queued worker event to controller-owned run state.
    pub(super) fn dispatch_pending(&mut self, server: &mut ControllerServer) -> Result<()> {
        server.accept_pending()?;
        let queued_messages = server.queued_message_count();
        for _ in 0..queued_messages {
            let Some(message) = server.try_recv()? else {
                break;
            };
            self.dispatch_event(message.worker_id, *message.event)?;
        }
        Ok(())
    }

    /// Applies one event in reader order. Events from completed or retired
    /// generations are rejected before they can change run state.
    fn dispatch_event(&mut self, worker_id: usize, event: WorkerEvent) -> Result<()> {
        if !self.expected_workers.contains(&worker_id) {
            anyhow::bail!("unknown Karva worker {worker_id} sent a controller event");
        }
        if self.worker_completed(worker_id) {
            anyhow::bail!("Karva worker {worker_id} sent an event after completing");
        }
        match event {
            WorkerEvent::Warning(warning) => self.results.warnings.push(warning),
            WorkerEvent::TestSlow => self.results.register_slow_test(),
            WorkerEvent::TestTimedOut {
                cache_key,
                result,
                fail_on_flaky,
                junit_fail_on_flaky,
            } => {
                let Entry::Vacant(entry) = self.timed_out_workers.entry(worker_id) else {
                    anyhow::bail!("Karva worker {worker_id} reported more than one hard timeout");
                };
                entry.insert(TimedOutWorker {
                    cache_key,
                    result: *result,
                    fail_on_flaky,
                    junit_fail_on_flaky,
                });
            }
            WorkerEvent::TestFinished { cache_key, result } => {
                let result = if let Some(history) = self.timeout_history.remove(&cache_key) {
                    Box::new(result.with_previous_attempts(
                        history.attempts,
                        history.next_attempt,
                        history.max_attempts,
                        history.fail_on_flaky,
                        history.junit_fail_on_flaky,
                    ))
                } else {
                    result
                };
                self.results.register_rendered_test_case(
                    cache_key,
                    *result,
                    matches!(self.result_retention, TestResultRetention::All),
                );
            }
            WorkerEvent::InlineSnapshotUpdate {
                cache_key,
                attempt,
                update,
            } => self
                .inline_updates
                .push(cache_key, worker_id, attempt, *update),
            WorkerEvent::RunDiagnostic(diagnostic) => {
                self.results.add_rendered_run_diagnostic(diagnostic);
            }
            WorkerEvent::FirstTestReady => self.first_test_ready = true,
            WorkerEvent::TestsReleased(tests) => {
                self.released_tests = Some((worker_id, tests));
            }
            WorkerEvent::WorkerFinished => {
                self.completed_workers.insert(worker_id, Instant::now());
            }
        }
        Ok(())
    }

    /// Joins IPC readers, then applies every event they delivered before EOF.
    pub(super) fn finish(&mut self, server: &mut ControllerServer) -> Result<()> {
        server.finish()?;
        self.dispatch_pending(server)?;
        Ok(())
    }

    /// Removes a crashed generation so its replacement owns future events.
    pub(super) fn abandon_worker(&mut self, worker_id: usize) {
        self.expected_workers.remove(&worker_id);
        self.completed_workers.remove(&worker_id);
    }

    /// Builds exact `TestFinished` membership only when recovery needs it.
    ///
    /// Deferred synthetic crash results are intentionally absent.
    pub(super) fn completed_test_keys(&self) -> HashSet<TestCacheKey> {
        self.results.durations.keys().collect()
    }

    /// Whether the worker whose tests may be shared has set up its first test.
    pub(super) fn first_test_ready(&self) -> bool {
        self.first_test_ready
    }

    /// Forgets the startup progress of a worker that has been replaced.
    pub(super) fn reset_startup_progress(&mut self) {
        self.first_test_ready = false;
    }

    /// Whether a worker gave up tests that are not reassigned yet.
    pub(super) fn has_released_tests(&self) -> bool {
        self.released_tests.is_some()
    }

    /// Takes the tests a worker gave up since the last call.
    pub(super) fn take_released_tests(&mut self) -> Option<(usize, Vec<usize>)> {
        self.released_tests.take()
    }

    /// Whether a native deadline handler reported this worker exit in advance.
    pub(super) fn worker_timed_out(&self, worker_id: usize) -> bool {
        self.timed_out_workers.contains_key(&worker_id)
    }

    /// Whether a worker delivered its terminal event exactly once.
    pub(super) fn worker_completed(&self, worker_id: usize) -> bool {
        self.completed_workers.contains_key(&worker_id)
    }

    /// Whether a completed worker has used up its time to exit by itself.
    pub(super) fn exit_allowance_elapsed(&self, worker_id: usize) -> bool {
        self.completed_workers
            .get(&worker_id)
            .is_some_and(|completed| completed.elapsed() >= FINISHED_WORKER_EXIT_ALLOWANCE)
    }

    /// Returns sorted generations that never delivered their terminal event.
    pub(super) fn missing_workers(&self) -> Vec<usize> {
        let mut missing = self
            .expected_workers
            .iter()
            .copied()
            .filter(|worker_id| !self.worker_completed(*worker_id))
            .collect::<Vec<_>>();
        missing.sort_unstable();
        missing
    }

    /// Resolves a flushed timeout only after its interpreter has exited.
    pub(super) fn recover_timeout(
        &mut self,
        worker_id: usize,
        stderr: &str,
    ) -> Option<(TestCacheKey, Option<u32>)> {
        let timed_out = self.timed_out_workers.remove(&worker_id)?;
        let retry = timed_out.result.retry()?;
        let attempt_number = retry.attempts();
        let max_attempts = retry.max_attempts();
        let mut result = timed_out.result;
        result.append_captured_stderr(stderr);
        let history = self.timeout_history.remove(&timed_out.cache_key);
        let previous = history.map_or_else(Vec::new, |history| history.attempts);
        if attempt_number < max_attempts {
            let mut attempts = previous;
            attempts.extend_from_slice(result.attempts());
            self.timeout_history.insert(
                timed_out.cache_key.clone(),
                TimeoutHistory {
                    attempts,
                    next_attempt: attempt_number + 1,
                    max_attempts,
                    fail_on_flaky: timed_out.fail_on_flaky,
                    junit_fail_on_flaky: timed_out.junit_fail_on_flaky,
                },
            );
            Some((timed_out.cache_key, Some(attempt_number + 1)))
        } else {
            let result = result.with_previous_attempts(
                previous,
                attempt_number,
                max_attempts,
                timed_out.fail_on_flaky,
                timed_out.junit_fail_on_flaky,
            );
            self.results.register_rendered_test_case(
                timed_out.cache_key.clone(),
                result,
                matches!(self.result_retention, TestResultRetention::All),
            );
            Some((timed_out.cache_key, None))
        }
    }

    /// Adds a run-level diagnostic when no active test checkpoint survived an exit.
    pub(super) fn register_worker_exit(&mut self, summary: &str, recovery: &str, stderr: &str) {
        self.results.register_worker_exit(summary, recovery, stderr);
    }

    /// Defers one synthetic crash result so it cannot look committed to recovery.
    pub(super) fn register_crashed_test(
        &mut self,
        name: &str,
        cache_key: TestCacheKey,
        duration: Duration,
        termination: &str,
        stderr: &str,
    ) {
        self.crashed_tests.push(CrashedTest {
            name: name.to_string(),
            cache_key,
            duration,
            termination: termination.to_string(),
            stderr: stderr.to_string(),
        });
    }

    /// Commits the skipped result of a test whose module no worker loads.
    pub(super) fn register_pruned_test(&mut self, name: &QualifiedTestName) {
        self.results.register_rendered_test_case(
            name.cache_key(),
            TestCaseResult::new(
                name,
                TestCaseOutcome::Skipped { reason: None },
                Duration::ZERO,
                None,
            ),
            matches!(self.result_retention, TestResultRetention::All),
        );
    }

    /// Counts received failures plus crash results not yet materialized.
    pub(super) fn failure_count(&self) -> u32 {
        let failures = self
            .results
            .stats()
            .failed()
            .saturating_add(self.results.stats().errors())
            .saturating_add(self.crashed_tests.len());
        u32::try_from(failures).unwrap_or(u32::MAX)
    }

    /// Writes received inline snapshots, reporting each one that could not be written.
    ///
    /// Returns the contents written to each changed file, keyed by canonical path.
    pub(super) fn apply_inline_updates(&mut self, cwd: &Utf8Path) -> HashMap<PathBuf, String> {
        let applied = std::mem::take(&mut self.inline_updates).apply(cwd);
        for message in applied.problems {
            self.results.register_inline_update_failure(&message);
        }
        applied.written
    }

    /// Materializes deferred crash results after recovery has finished.
    pub(super) fn take_results(&mut self) -> AggregatedResults {
        let mut results = std::mem::take(&mut self.results);
        for crashed in self.crashed_tests.drain(..) {
            if let Some(history) = self.timeout_history.remove(&crashed.cache_key) {
                let result = TestCaseResult::crashed(
                    &crashed.name,
                    crashed.duration,
                    &crashed.termination,
                    &crashed.stderr,
                )
                .with_previous_attempts(
                    history.attempts,
                    history.next_attempt,
                    history.max_attempts,
                    history.fail_on_flaky,
                    history.junit_fail_on_flaky,
                );
                results.register_rendered_test_case(crashed.cache_key, result, true);
            } else {
                results.register_crashed_test(
                    &crashed.name,
                    crashed.cache_key,
                    crashed.duration,
                    &crashed.termination,
                    &crashed.stderr,
                );
            }
        }
        results
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::time::Duration;

    use karva_diagnostic::{TestCaseAttempt, TestCaseResult, TestCaseRetry};
    use karva_ipc::WorkerEvent;
    use karva_python_semantic::{
        ModulePath, QualifiedFunctionName, QualifiedTestName, TestCacheKey,
    };
    use rstest::rstest;

    use super::{EventDispatcher, FINISHED_WORKER_EXIT_ALLOWANCE};

    fn passed_event(worker_id: usize) -> WorkerEvent {
        let name = format!("test_worker_{worker_id}");
        WorkerEvent::TestFinished {
            cache_key: TestCacheKey::function_name(&format!("test_module::{name}")),
            result: Box::new(TestCaseResult::passed(
                "test_module".to_string(),
                name,
                Duration::from_millis(1),
            )),
        }
    }

    fn timeout_event(name: &str, fail_on_flaky: bool) -> WorkerEvent {
        let name = QualifiedTestName::new(QualifiedFunctionName::new(
            name.to_string(),
            ModulePath::new_with_name("test_module.py", "test_module".to_string()),
        ));
        let duration = Duration::from_millis(5);
        let outcome = TestCaseResult::crashed(&name.to_string(), duration, "timeout", "")
            .outcome()
            .clone();
        let result = TestCaseResult::retried(
            &name,
            outcome.clone(),
            duration,
            TestCaseRetry::new(1, 2),
            None,
            vec![TestCaseAttempt::new(1, outcome, duration, None)],
        );
        WorkerEvent::TestTimedOut {
            cache_key: name.cache_key(),
            result: Box::new(result),
            fail_on_flaky,
            junit_fail_on_flaky: fail_on_flaky,
        }
    }

    #[rstest]
    fn duplicate_timeout_preserves_original_recovery(#[values(false, true)] fail_on_flaky: bool) {
        let mut dispatcher = EventDispatcher::default();
        dispatcher.register_worker(0);
        dispatcher
            .dispatch_event(0, timeout_event("test_original", fail_on_flaky))
            .expect("first timeout");
        let original = dispatcher.timed_out_workers[&0].result.clone();

        let error = dispatcher
            .dispatch_event(0, timeout_event("test_duplicate", !fail_on_flaky))
            .expect_err("duplicate timeout");

        assert_eq!(
            error.to_string(),
            "Karva worker 0 reported more than one hard timeout"
        );
        assert_eq!(dispatcher.timed_out_workers.len(), 1);
        assert_eq!(dispatcher.timed_out_workers[&0].result, original);
        assert_eq!(
            dispatcher.timed_out_workers[&0].fail_on_flaky,
            fail_on_flaky
        );
        assert_eq!(
            dispatcher.timed_out_workers[&0].junit_fail_on_flaky,
            fail_on_flaky
        );

        dispatcher.abandon_worker(0);
        let original_key = TestCacheKey::function_name("test_module::test_original");
        assert_eq!(
            dispatcher.recover_timeout(0, "timeout stderr"),
            Some((original_key.clone(), Some(2)))
        );
        assert!(!dispatcher.worker_timed_out(0));
        assert!(dispatcher.completed_test_keys().is_empty());
        dispatcher.register_worker(1);
        dispatcher
            .dispatch_event(
                1,
                WorkerEvent::TestFinished {
                    cache_key: original_key.clone(),
                    result: Box::new(TestCaseResult::passed(
                        "test_module".to_string(),
                        "test_original".to_string(),
                        Duration::from_millis(1),
                    )),
                },
            )
            .expect("successful retry in replacement worker");

        let results = dispatcher.take_results();
        assert_eq!(results.test_cases.len(), 1);
        assert_eq!(
            results.durations.get(&original_key),
            Some(Duration::from_millis(6))
        );
        let result = &results.test_cases[0];
        assert_eq!(result.attempts().len(), 2);
        assert_eq!(result.is_flaky_failure(), fail_on_flaky);
        assert_eq!(result.is_junit_flaky_failure(), fail_on_flaky);
        assert!(dispatcher.timeout_history.is_empty());
    }

    // Every interleaving of two workers, each sending a result then completion.
    #[rstest]
    #[case([0, 0, 1, 1])]
    #[case([0, 1, 0, 1])]
    #[case([0, 1, 1, 0])]
    #[case([1, 0, 0, 1])]
    #[case([1, 0, 1, 0])]
    #[case([1, 1, 0, 0])]
    fn worker_interleavings_preserve_results_and_completion(#[case] schedule: [usize; 4]) {
        let mut dispatcher = EventDispatcher::default();
        dispatcher.register_worker(0);
        dispatcher.register_worker(1);
        let mut progress = [0; 2];
        for worker_id in schedule {
            let event = if progress[worker_id] == 0 {
                passed_event(worker_id)
            } else {
                WorkerEvent::WorkerFinished
            };
            dispatcher
                .dispatch_event(worker_id, event)
                .expect("valid event");
            progress[worker_id] += 1;

            assert_eq!(
                dispatcher.results.stats().passed(),
                progress.iter().filter(|&&count| count > 0).count()
            );
            assert_eq!(
                dispatcher
                    .completed_workers
                    .keys()
                    .copied()
                    .collect::<HashSet<_>>(),
                progress
                    .iter()
                    .enumerate()
                    .filter_map(|(id, &count)| (count == 2).then_some(id))
                    .collect::<HashSet<_>>()
            );
        }
        assert_eq!(dispatcher.completed_test_keys().len(), 2);
    }

    #[rstest]
    fn completed_worker_cannot_change_run_state(
        #[values(WorkerEvent::TestSlow, WorkerEvent::WorkerFinished, passed_event(0))]
        event: WorkerEvent,
    ) {
        let mut dispatcher = EventDispatcher::default();
        dispatcher.register_worker(0);
        dispatcher.register_worker(1);
        dispatcher
            .dispatch_event(0, WorkerEvent::WorkerFinished)
            .expect("complete first worker");
        let error = dispatcher
            .dispatch_event(0, event)
            .expect_err("reject late event");

        assert_eq!(
            error.to_string(),
            "Karva worker 0 sent an event after completing"
        );
        assert_eq!(dispatcher.results.stats().slow(), 0);
        assert_eq!(dispatcher.results.stats().total(), 0);
        assert!(dispatcher.completed_test_keys().is_empty());
        assert!(dispatcher.worker_completed(0));
        assert!(!dispatcher.worker_completed(1));
        dispatcher
            .dispatch_event(1, passed_event(1))
            .expect("other worker remains active");
        assert_eq!(dispatcher.results.stats().passed(), 1);
    }

    #[test]
    fn only_completed_workers_use_up_their_exit_allowance() {
        let mut dispatcher = EventDispatcher::default();
        dispatcher.register_worker(0);
        assert!(!dispatcher.exit_allowance_elapsed(0));

        dispatcher
            .dispatch_event(0, WorkerEvent::WorkerFinished)
            .expect("complete worker");
        assert!(!dispatcher.exit_allowance_elapsed(0));

        let completed = dispatcher
            .completed_workers
            .get_mut(&0)
            .expect("completion time");
        *completed = completed
            .checked_sub(FINISHED_WORKER_EXIT_ALLOWANCE)
            .expect("representable instant");
        assert!(dispatcher.exit_allowance_elapsed(0));
    }

    #[rstest]
    fn unknown_or_retired_worker_cannot_commit_results(#[values(false, true)] retired: bool) {
        let mut dispatcher = EventDispatcher::default();
        if retired {
            dispatcher.register_worker(0);
            dispatcher.abandon_worker(0);
        }
        dispatcher.register_worker(1);

        let error = dispatcher
            .dispatch_event(0, passed_event(0))
            .expect_err("reject stale generation");

        assert_eq!(
            error.to_string(),
            "unknown Karva worker 0 sent a controller event"
        );
        assert!(dispatcher.completed_test_keys().is_empty());
        assert_eq!(dispatcher.results.stats().total(), 0);
        dispatcher
            .dispatch_event(1, passed_event(1))
            .expect("replacement result");
        assert_eq!(dispatcher.results.stats().passed(), 1);
    }

    #[test]
    fn crashed_test_is_not_committed_until_recovery_finishes() {
        let cache_key = TestCacheKey::function_name("test_module::test_case[1]");
        let mut dispatcher = EventDispatcher::default();

        dispatcher.register_crashed_test(
            "test_module::test_case(value=1)",
            cache_key.clone(),
            Duration::from_millis(5),
            "exit code 17",
            "worker stderr",
        );

        assert!(dispatcher.completed_test_keys().is_empty());
        assert_eq!(dispatcher.failure_count(), 1);

        let results = dispatcher.take_results();
        assert_eq!(results.stats().errors(), 1);
        assert_eq!(
            results.durations.get(&cache_key),
            Some(Duration::from_millis(5))
        );
    }
}
