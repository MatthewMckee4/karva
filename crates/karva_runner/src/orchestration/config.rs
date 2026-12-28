//! Public controller configuration and completed-run output.

use std::collections::HashMap;
use std::path::PathBuf;

use camino::Utf8PathBuf;
use karva_cli::PartitionSelection;
use karva_diagnostic::AggregatedResults;

use crate::partition::TestOrdering;

/// Controller settings that affect worker count, selection, and lifecycle.
pub struct ParallelTestConfig {
    /// Worker processes to use before capping against collected test count.
    pub num_workers: WorkerCount,

    /// Whether historical durations and last-failed data may be read.
    pub no_cache: bool,

    /// Whether to create a Ctrl+C handler for graceful shutdown.
    ///
    /// When `true`, a signal handler is installed (idempotently) to handle
    /// Ctrl+C and gracefully stop workers. Set to `false` in contexts where
    /// the handler should not be installed (e.g., benchmarks).
    pub create_ctrlc_handler: bool,

    /// Which tests from the previous run should be selected.
    pub last_failed: LastFailedSelection,

    /// Whether cached failures are scheduled before other selected tests.
    pub failed_first: FailurePriority,

    /// Active configuration profile name. Propagated to workers as
    /// `KARVA_PROFILE`; falls back to `"default"` when `None`.
    pub profile: Option<String>,

    /// When set, restrict the run to the selected slice of collected tests.
    pub partition: Option<PartitionSelection>,

    /// Ordering strategy for partition inputs.
    pub test_ordering: TestOrdering,

    /// Which completed test case bodies the controller retains.
    pub result_retention: TestResultRetention,
}

/// How many worker processes a run may start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkerCount {
    /// The developer asked for this many workers.
    Requested(usize),

    /// Use at most this many workers, and fewer when recorded durations show
    /// that starting another would take longer than it saves.
    UpTo(usize),
}

impl WorkerCount {
    /// Largest number of workers the run may start.
    pub(super) const fn limit(self) -> usize {
        match self {
            Self::Requested(count) | Self::UpTo(count) => count,
        }
    }
}

/// Controls whether the run selects the complete suite or cached failures.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum LastFailedSelection {
    /// Select every collected test.
    #[default]
    All,

    /// Select tests that failed in the previous run.
    LastFailed,
}

impl LastFailedSelection {
    /// Returns whether only cached failures should be selected.
    pub(crate) const fn is_last_failed(self) -> bool {
        matches!(self, Self::LastFailed)
    }
}

impl From<bool> for LastFailedSelection {
    fn from(last_failed: bool) -> Self {
        if last_failed {
            Self::LastFailed
        } else {
            Self::All
        }
    }
}

/// Controls ordering of cached failures within the selected suite.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum FailurePriority {
    /// Preserve normal duration-aware ordering.
    #[default]
    Normal,

    /// Schedule cached failures before other selected tests.
    FailedFirst,
}

impl FailurePriority {
    /// Returns whether cached failures should run before other selected tests.
    pub(crate) const fn is_failed_first(self) -> bool {
        matches!(self, Self::FailedFirst)
    }
}

impl From<bool> for FailurePriority {
    fn from(failed_first: bool) -> Self {
        if failed_first {
            Self::FailedFirst
        } else {
            Self::Normal
        }
    }
}

/// Controls whether successful non-retried case bodies remain in memory.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum TestResultRetention {
    /// Retain failures and retries needed for terminal reporting.
    #[default]
    FailuresAndRetries,

    /// Retain every case for JSON or `JUnit` reports.
    All,
}

/// Aggregated outputs of a parallel test run.
pub struct RunOutput {
    /// Tests that entered execution but were stopped by cancellation or run timeout.
    pub incomplete_tests: Vec<String>,

    /// Whether caller cancellation stopped this run before completion.
    pub cancelled: bool,

    /// Test results merged across all workers.
    pub results: AggregatedResults,

    /// Paths to per-worker coverage files written during the run. Empty when
    /// coverage was disabled.
    pub coverage_files: Vec<Utf8PathBuf>,

    /// Whether the run was stopped because the configured run timeout elapsed.
    pub timed_out: bool,

    /// Contents of each source file whose inline snapshots this run updated,
    /// keyed by canonical path.
    pub rewritten_sources: HashMap<PathBuf, String>,
}
