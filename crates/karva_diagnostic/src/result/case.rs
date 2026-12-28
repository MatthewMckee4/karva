use std::collections::BTreeMap;
use std::time::Duration;

use camino::Utf8Path;
use karva_python_semantic::QualifiedTestName;

use crate::{Diagnostic, DisplayDiagnosticConfig, render_diagnostic};

use super::diagnostic::RenderedDiagnostic;
use super::output::CapturedTestOutput;

mod attempt;
mod outcome;
mod serialization;
#[cfg(test)]
mod tests;

pub use attempt::{TestCaseAttempt, TestCaseRetry, TestExecutionAttempt};
pub use outcome::{FixtureFailure, FixtureUsage, TestCaseOutcome, TestExecutionOutcome};

/// Final outcome and complete attempt history for one collected test variant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestCaseResult<D = RenderedDiagnostic> {
    /// Names used to display and group the collected test.
    identity: TestCaseIdentity,

    /// Execution data produced after the test entered its final attempt.
    payload: TestCaseResultPayload<D>,
}

/// Display identity attached to a final test result.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TestCaseIdentity {
    /// Dotted Python module containing the test.
    module_name: String,

    /// Module-relative test name, including rendered parameters.
    name: String,

    /// Fully qualified user-visible test name.
    full_name: String,

    /// Zero-based declaration index of each parametrized argument, independent of execution order.
    parameter_indices: BTreeMap<String, usize>,
}

/// Final execution data grouped separately from user-visible test identity.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TestCaseResultPayload<D = RenderedDiagnostic> {
    /// Final semantic outcome after retry policy has completed.
    outcome: TestCaseOutcome<D>,

    /// Total duration represented by this final result.
    duration: Duration,

    /// Retry policy and attempt count, when the test was retried.
    retry: Option<TestCaseRetry>,

    /// Output captured during the final attempt, when non-empty.
    captured_output: Option<CapturedTestOutput>,

    /// Earlier attempts retained when retry policy reran the test.
    attempts: Vec<TestCaseAttempt<D>>,

    /// Callable measurements from the final attempt.
    benchmarks: Vec<crate::BenchmarkResult>,
}

impl<D> TestCaseResult<D> {
    /// Builds a result for a test executed once.
    pub fn new(
        test_case_name: &QualifiedTestName,
        outcome: TestCaseOutcome<D>,
        duration: Duration,
        captured_output: Option<CapturedTestOutput>,
    ) -> Self {
        Self {
            identity: TestCaseIdentity::from_test_name(test_case_name),
            payload: TestCaseResultPayload::new(outcome, duration, captured_output),
        }
    }

    /// Builds a result whose final outcome followed earlier failed attempts.
    pub fn retried(
        test_case_name: &QualifiedTestName,
        outcome: TestCaseOutcome<D>,
        duration: Duration,
        retry: TestCaseRetry,
        captured_output: Option<CapturedTestOutput>,
        attempts: Vec<TestCaseAttempt<D>>,
    ) -> Self {
        let mut result = Self::new(test_case_name, outcome, duration, captured_output);
        result.payload.retry = Some(retry);
        result.payload.attempts = attempts;
        result
    }

    /// Builds a synthetic result when no semantic [`QualifiedTestName`] is available.
    pub(super) fn from_display_name(
        full_name: &str,
        outcome: TestCaseOutcome<D>,
        duration: Duration,
        captured_output: Option<CapturedTestOutput>,
    ) -> Self {
        Self {
            identity: TestCaseIdentity::from_display_name(full_name),
            payload: TestCaseResultPayload::new(outcome, duration, captured_output),
        }
    }

    /// Joins controller-retained timeout attempts with results from a fresh interpreter.
    /// A single attempt remains an ordinary result; flaky policy applies only to passing retries.
    #[must_use]
    pub fn with_previous_attempts(
        mut self,
        previous: Vec<TestCaseAttempt<D>>,
        current_attempt: u32,
        max_attempts: u32,
        fail_on_flaky: bool,
        junit_fail_on_flaky: bool,
    ) -> Self
    where
        D: Clone,
    {
        let previous_duration = previous
            .iter()
            .map(TestCaseAttempt::duration)
            .sum::<Duration>();
        let mut attempts = previous;
        if self.payload.attempts.is_empty() {
            attempts.push(
                TestCaseAttempt::new(
                    current_attempt,
                    self.payload.outcome.clone(),
                    self.payload.duration,
                    self.payload.captured_output.clone(),
                )
                .with_benchmarks(self.payload.benchmarks.clone()),
            );
        } else {
            attempts.append(&mut self.payload.attempts);
        }
        self.payload.duration = self.payload.duration.saturating_add(previous_duration);
        if attempts.len() > 1 {
            let last_attempt = attempts
                .last()
                .map_or(current_attempt, TestCaseAttempt::attempt);
            let passed = matches!(self.payload.outcome, TestCaseOutcome::Passed);
            self.payload.retry = Some(
                TestCaseRetry::new(last_attempt, max_attempts).with_failure_policy(
                    passed && fail_on_flaky,
                    passed && fail_on_flaky && junit_fail_on_flaky,
                ),
            );
            let mut stdout = String::new();
            let mut stderr = String::new();
            for attempt in &attempts {
                if let Some(output) = attempt.captured_output() {
                    stdout.push_str(output.stdout());
                    stderr.push_str(output.stderr());
                }
            }
            let output = CapturedTestOutput::new(stdout, stderr);
            self.payload.captured_output = (!output.is_empty()).then_some(output);
            self.payload.attempts = attempts;
        } else {
            self.payload.retry = None;
            self.payload.attempts.clear();
        }
        self
    }

    /// Retains fault-handler or native stderr available when a worker is forcibly stopped.
    pub fn append_captured_stderr(&mut self, stderr: &str) {
        if stderr.is_empty() {
            return;
        }
        if let Some(attempt) = self.payload.attempts.last_mut() {
            attempt.append_captured_stderr(stderr);
        }
        let previous = self.payload.captured_output.take();
        let stdout = previous
            .as_ref()
            .map_or("", CapturedTestOutput::stdout)
            .to_owned();
        let combined = format!(
            "{}{stderr}",
            previous.as_ref().map_or("", CapturedTestOutput::stderr)
        );
        self.payload.captured_output = Some(CapturedTestOutput::new(stdout, combined));
    }

    /// Returns the dotted Python module containing the test.
    pub fn module_name(&self) -> &str {
        &self.identity.module_name
    }

    /// Returns the module-relative name, including rendered parameters.
    pub fn name(&self) -> &str {
        &self.identity.name
    }

    /// Returns the fully qualified user-visible test name.
    pub fn full_name(&self) -> &str {
        &self.identity.full_name
    }

    /// Returns argument positions for matching variants across runs of the same suite.
    pub fn parameter_indices(&self) -> &BTreeMap<String, usize> {
        &self.identity.parameter_indices
    }

    /// Returns the final semantic outcome.
    pub fn outcome(&self) -> &TestCaseOutcome<D> {
        &self.payload.outcome
    }

    /// Returns total duration represented by this result.
    pub fn duration(&self) -> Duration {
        self.payload.duration
    }

    /// Returns retry policy and attempt count when the test was retried.
    pub fn retry(&self) -> Option<&TestCaseRetry> {
        self.payload.retry.as_ref()
    }

    /// Whether retry exhaustion fails the Karva run.
    pub fn is_flaky_failure(&self) -> bool {
        self.payload
            .retry
            .as_ref()
            .is_some_and(TestCaseRetry::is_flaky_failure)
    }

    /// Whether retry exhaustion is a failure in `JUnit` output.
    pub fn is_junit_flaky_failure(&self) -> bool {
        self.payload
            .retry
            .as_ref()
            .is_some_and(TestCaseRetry::is_junit_flaky_failure)
    }

    /// Returns output captured during the final attempt, when present.
    pub fn captured_output(&self) -> Option<&CapturedTestOutput> {
        self.payload.captured_output.as_ref()
    }

    /// Attaches callable-only measurements without changing test duration.
    #[must_use]
    pub fn with_benchmarks(mut self, benchmarks: Vec<crate::BenchmarkResult>) -> Self {
        self.payload.benchmarks = benchmarks;
        self
    }

    /// Returns measurements from the final attempt, including partial failures.
    pub fn benchmarks(&self) -> &[crate::BenchmarkResult] {
        &self.payload.benchmarks
    }

    /// Returns earlier attempts retained by retry policy.
    pub fn attempts(&self) -> &[TestCaseAttempt<D>] {
        &self.payload.attempts
    }

    /// Converts every diagnostic while preserving outcome and retry structure.
    fn map_diagnostic<T>(self, mut map: impl FnMut(&D) -> T) -> TestCaseResult<T> {
        TestCaseResult {
            identity: self.identity,
            payload: self.payload.map_diagnostic(&mut map),
        }
    }
}

impl TestCaseIdentity {
    /// Builds identity directly from semantic worker-side names.
    fn from_test_name(test_case_name: &QualifiedTestName) -> Self {
        let function_name = test_case_name.function_name();
        let name = test_case_name.parameters().map_or_else(
            || function_name.function_name().to_string(),
            |parameters| format!("{}({parameters})", function_name.function_name()),
        );
        Self {
            module_name: function_name.module_path().module_name().to_string(),
            name,
            full_name: test_case_name.to_string(),
            parameter_indices: test_case_name.parameter_indices().clone(),
        }
    }

    /// Splits the canonical `module::test` display form.
    fn from_display_name(full_name: &str) -> Self {
        let (module_name, name) = full_name.split_once("::").unwrap_or(("unknown", full_name));
        Self {
            module_name: module_name.to_string(),
            name: name.to_string(),
            full_name: full_name.to_string(),
            parameter_indices: BTreeMap::new(),
        }
    }
}

impl<D> TestCaseResultPayload<D> {
    /// Builds execution data for a test executed once.
    fn new(
        outcome: TestCaseOutcome<D>,
        duration: Duration,
        captured_output: Option<CapturedTestOutput>,
    ) -> Self {
        Self {
            outcome,
            duration,
            retry: None,
            captured_output,
            attempts: Vec::new(),
            benchmarks: Vec::new(),
        }
    }

    /// Converts every diagnostic while preserving retry structure.
    fn map_diagnostic<T>(self, mut map: impl FnMut(&D) -> T) -> TestCaseResultPayload<T> {
        TestCaseResultPayload {
            outcome: self.outcome.map_diagnostic(&mut map),
            duration: self.duration,
            benchmarks: self.benchmarks,
            retry: self.retry,
            captured_output: self.captured_output,
            attempts: self
                .attempts
                .into_iter()
                .map(|attempt| attempt.map_diagnostic(&mut map))
                .collect(),
        }
    }
}

impl TestCaseResult<RenderedDiagnostic> {
    /// Reconstructs an ordinary passing result from its lossless IPC identity.
    pub fn passed(module_name: String, name: String, duration: Duration) -> Self {
        Self::passed_with_parameters(module_name, name, duration, BTreeMap::new())
    }

    /// Reconstructs a compact passing worker event with its parameter positions intact.
    pub fn passed_with_parameters(
        module_name: String,
        name: String,
        duration: Duration,
        parameter_indices: BTreeMap<String, usize>,
    ) -> Self {
        Self {
            identity: TestCaseIdentity {
                parameter_indices,
                full_name: format!("{module_name}::{name}"),
                module_name,
                name,
            },
            payload: TestCaseResultPayload::new(TestCaseOutcome::Passed, duration, None),
        }
    }

    /// Builds an attributed worker crash for controller-side attempt recovery.
    pub fn crashed(name: &str, duration: Duration, termination: &str, stderr: &str) -> Self {
        Self::from_display_name(
            name,
            TestCaseOutcome::error(RenderedDiagnostic::worker_crashed(
                name,
                termination,
                stderr,
            )),
            duration,
            None,
        )
    }
}

impl TestCaseResult<Diagnostic> {
    /// Converts source-backed diagnostics into transport-safe renderings.
    pub fn render(
        self,
        cwd: &Utf8Path,
        config: DisplayDiagnosticConfig,
    ) -> TestCaseResult<RenderedDiagnostic> {
        self.map_diagnostic(|diagnostic| render_diagnostic(diagnostic, cwd, config))
    }
}

/// Worker-side test result retaining structured diagnostics.
pub type TestExecutionResult = TestCaseResult<Diagnostic>;
