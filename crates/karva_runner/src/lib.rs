//! Controller-side collection, partitioning, and worker-process orchestration.

mod binary;
mod collection;
mod orchestration;
mod partition;
mod shutdown;
mod worker_args;

pub use binary::find_karva_worker_binary;
pub use orchestration::{
    FailurePriority, LastFailedSelection, ParallelTestConfig, RunOutput, TestResultRetention,
    WorkerCount, run_mutation_tests, run_parallel_tests,
};
pub use partition::TestOrdering;
pub use shutdown::shutdown_receiver;

/// Generates a seed spanning the full supported `u64` seed space.
pub fn generate_random_seed() -> u64 {
    fastrand::u64(..)
}
