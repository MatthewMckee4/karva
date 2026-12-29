//! Controller-side collection, worker supervision, and result aggregation.

use std::time::Duration;

mod config;
mod dispatcher;
mod growth;
mod inline_updates;
mod output;
mod planning;
mod process_control;
mod recovery;
mod run;
mod spawn;
mod streams;
mod supervision;
mod termination;
mod worker;

pub use config::{
    FailurePriority, LastFailedSelection, ParallelTestConfig, RunOutput, TestResultRetention,
    WorkerCount,
};
pub use run::{run_mutation_tests, run_parallel_tests};

// Receipt: worker writes and controller reads each advance every 10 ms. With
// no window the cancellation integration test consistently missed the first
// test checkpoint; five intervals passed 20 consecutive repetitions.
const CANCELLATION_EVENT_SETTLE: Duration = Duration::from_millis(50);
// Receipt: five polls fit inside the 50 ms event-settle window, keeping
// timeout, fail-fast, and cancellation checks responsive without busy-spinning.
const WORKER_POLL_INTERVAL: Duration = Duration::from_millis(10);
/// Poll interval while a worker is connecting or exiting.
///
/// Neither moment wakes the controller, and the run waits for both.
// Receipt: with the wake-up on disconnect, 1 ms cut the median warm run of eight
// real suites by 19 ms against a fixed 10 ms poll, in two separate sessions.
const WORKER_TRANSITION_POLL_INTERVAL: Duration = Duration::from_millis(1);
/// How long a worker may take to exit after reporting completion before a run
/// that no longer needs it asks it to terminate.
///
/// Its results and coverage are already saved, but `atexit` handlers still run.
// Receipt: at a load average of 88 on 14 cores, 12 exits each of an empty worker,
// one with a thread pool, and one deleting a 1,000-file `TemporaryDirectory`
// took at most 0.22 s. One second leaves more than four times that.
const FINISHED_WORKER_EXIT_ALLOWANCE: Duration = Duration::from_secs(1);
