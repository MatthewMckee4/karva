//! Wire protocol shared by the Karva controller and worker processes.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use camino::Utf8PathBuf;
use karva_diagnostic::{RenderedDiagnostic, TestCaseResult};
use karva_logging::{TerminalColor, VerbosityLevel};
use karva_metadata::{Options, RunIgnoredMode};
use karva_python_semantic::{ParameterCase, TestCacheKey};
use karva_snapshot::inline::InlineUpdate;
use serde::{Deserialize, Serialize};

use crate::selectors::TestSelectors;

/// One runtime state change sent from a worker to the controller.
#[derive(Serialize, Deserialize)]
pub enum WorkerEvent {
    /// Unconsumed warning from collection, execution, or fixture cleanup.
    Warning(karva_diagnostic::TestWarning),

    /// Test exceeded the configured slow-test threshold.
    TestSlow,

    /// Test completed with its transport-safe result.
    TestFinished {
        /// Stable identity matching this result to its start checkpoint.
        cache_key: TestCacheKey,

        /// Transport-safe completed test result.
        result: Box<TestCaseResult>,
    },

    /// Synchronous deadline expired; the worker exits immediately after flushing this event.
    TestTimedOut {
        /// Exact runtime case to retry in a fresh worker or commit as failed.
        cache_key: TestCacheKey,

        /// Timeout diagnostic, captured output, and attempts consumed by this generation.
        result: Box<TestCaseResult>,

        /// Whether a later passing retry fails the run as flaky.
        fail_on_flaky: bool,

        /// Whether `JUnit` reports a later passing retry as a failure.
        junit_fail_on_flaky: bool,
    },

    /// Inline snapshot value for the controller to write once workers have stopped.
    InlineSnapshotUpdate {
        /// Case whose assertion produced the value.
        cache_key: TestCacheKey,

        /// One-based attempt; later attempts of a case supersede earlier ones.
        attempt: u32,

        /// Located source replacement.
        update: Box<InlineUpdate>,
    },

    /// Diagnostic describing the run rather than one test.
    RunDiagnostic(RenderedDiagnostic),

    /// First test of a worker that can still release tests has finished its setup.
    FirstTestReady,

    /// Answer to [`WireMessage::ReleaseTests`]: positions in this worker's assignment
    /// that it has not started and now never will.
    TestsReleased(Vec<usize>),

    /// Worker completed normally after sending every result.
    WorkerFinished,
}

/// Message exchanged during the controller-worker handshake and event stream.
#[derive(Serialize, Deserialize)]
pub enum WireMessage {
    /// Identifies a worker connection to one controller run.
    Hello {
        /// Controller run identifier rejecting stale connections.
        run_id: String,

        /// Controller-assigned worker generation identifier.
        worker_id: usize,
    },

    /// Configuration, selection, and resume state sent after authentication.
    TestSelection(WorkerSelection),

    /// Crash-durable identity for a test entering setup or execution.
    ///
    /// This direct frame avoids allocating and decoding a dispatch event that
    /// never leaves the connection reader. A later frame may refine the
    /// display identity after fixture-derived parameters resolve. Its compact
    /// serialized keys limit traffic from one durable frame per test case;
    /// source-level field names remain descriptive.
    #[serde(rename = "C")]
    TestCheckpoint {
        /// Rendered parameter list without its function name or parentheses.
        ///
        /// The controller reconstructs the display identity from this suffix
        /// and the connection's function identity, avoiding repeated function
        /// names across parameter cases.
        #[serde(rename = "p", default, skip_serializing_if = "Option::is_none")]
        parameters: Option<String>,

        /// Qualified function name, omitted when unchanged on this connection.
        #[serde(rename = "f", default, skip_serializing_if = "Option::is_none")]
        function_name: Option<String>,

        /// Stable parameter expansion index, absent for function-level identity.
        #[serde(rename = "i", default, skip_serializing_if = "Option::is_none")]
        case_index: Option<ParameterCase>,
    },

    /// Ordinary passing result without repeated display identity or empty payloads.
    #[serde(rename = "P")]
    TestPassed {
        /// Stable identity used to validate completion and update duration caches.
        #[serde(rename = "k")]
        cache_key: TestCacheKey,

        /// Dotted module name preserved independently of display separators.
        #[serde(rename = "m")]
        module_name: String,

        /// Zero-based declaration index of each parametrized argument, independent of execution order.
        #[serde(rename = "i", default, skip_serializing_if = "BTreeMap::is_empty")]
        parameter_indices: BTreeMap<String, usize>,

        /// Module-relative display name, including resolved fixture parameters.
        #[serde(rename = "n")]
        name: String,

        /// Full lifecycle duration, with the same precision as other results.
        #[serde(rename = "d")]
        duration: Duration,
    },

    /// Asks a worker to give up those of these assignment positions it has not started.
    ReleaseTests(Vec<usize>),

    /// Runtime event sent from a worker to its controller.
    Event(Box<WorkerEvent>),
}

/// Run-wide configuration delivered after worker authentication.
///
/// Both processes resolve the same merged options instead of reconstructing
/// configuration through the user-facing CLI. Environment changes are applied
/// at process creation and omitted here; test selectors live in the assignment.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct WorkerConfiguration {
    /// In-memory source replacement, installed before application imports.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mutation: Option<MutationSource>,

    /// Resolved terminal color policy for test output and diagnostics.
    pub color: Option<TerminalColor>,

    /// Logging and test output verbosity, installed after authentication.
    pub verbosity: VerbosityLevel,

    /// Effective profile and CLI options, using the validated configuration schema.
    pub options: Options,

    /// Registered custom tags available during strict-tag validation.
    pub tags: BTreeMap<String, String>,

    /// Runtime-only test filters supplied by the invocation.
    pub filter_expressions: Vec<String>,

    /// Runtime-only selection of ignored tests.
    pub run_ignored: RunIgnoredMode,

    /// Whether coverage observations carry their test lifecycle context.
    pub coverage_test_contexts: bool,
}

/// Work and configuration owned by one worker generation.
#[derive(Serialize, Deserialize)]
pub struct WorkerSelection {
    /// Shared run configuration, also used by replacement workers.
    pub configuration: Arc<WorkerConfiguration>,

    /// Per-generation coverage artifact path, absent when measurement is disabled.
    pub coverage_data_file: Option<Utf8PathBuf>,

    /// Exact test selectors in execution order, shared with controller recovery state.
    pub tests: TestSelectors,

    /// Whether the controller may ask for some of `tests` back during the run.
    pub releasable: bool,

    /// Runtime-expanded cases already completed by an earlier generation.
    pub resume_skip: Vec<TestCacheKey>,

    /// Next one-based attempt for cases interrupted by a hard timeout.
    #[serde(default)]
    pub resume_attempts: Vec<(TestCacheKey, u32)>,
}

/// One source replacement carried over authenticated IPC, never environment or disk.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MutationSource {
    /// Candidate identity included in worker diagnostics.
    pub id: String,

    /// Canonical absolute filename used by Python's source loader.
    pub path: Utf8PathBuf,

    /// Expected fingerprint of the checked-out original file.
    pub original_fingerprint: String,

    /// Complete replacement source compiled only in this worker.
    pub source: String,
}
