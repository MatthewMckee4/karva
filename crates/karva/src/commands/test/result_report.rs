use std::collections::BTreeMap;
use std::time::Duration;

use anyhow::{Context as _, Result};
use camino::Utf8Path;
use karva_cli::ResultFormat;
use karva_diagnostic::AggregatedResults;
use karva_diagnostic::{
    CapturedTestOutput, FixtureFailure, RenderedDiagnostic, TestCaseAttempt, TestCaseOutcome,
    TestCaseResult, TestCaseRetry,
};
use karva_project::path::absolute;
use serde::Serialize;

use crate::ExitStatus;

const SCHEMA_VERSION: u8 = 2;

pub(super) fn write_result_report(
    path: Option<&Utf8Path>,
    format: ResultFormat,
    results: &AggregatedResults,
    project_root: &Utf8Path,
    elapsed: Duration,
    exit_status: ExitStatus,
    random_seed: Option<u64>,
) -> Result<()> {
    let Some(path) = path else {
        return Ok(());
    };

    let output_path = absolute(path, project_root);
    if let Some(parent) = output_path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create result report directory `{parent}`"))?;
    }

    let report = RunReport::new(results, elapsed, RunStatus::from(exit_status), random_seed);
    let content = match format {
        ResultFormat::Json => {
            let mut content = serde_json::to_string_pretty(&report)?;
            content.push('\n');
            content
        }
        ResultFormat::Jsonl => build_jsonl_report(&report)?,
    };

    std::fs::write(&output_path, content)
        .with_context(|| format!("failed to write result report `{output_path}`"))?;

    Ok(())
}

fn build_jsonl_report(report: &RunReport<'_>) -> Result<String> {
    let mut output = String::new();
    for test in &report.tests {
        push_jsonl_record(&mut output, "test", test)?;
    }
    for warning in report.warnings {
        push_jsonl_record(&mut output, "warning", warning)?;
    }
    if let Some(diagnostics) = &report.run_diagnostics {
        for diagnostic in diagnostics {
            push_jsonl_record(
                &mut output,
                "run_diagnostic",
                &RunDiagnosticRecord {
                    diagnostic: *diagnostic,
                },
            )?;
        }
    }
    push_jsonl_record(
        &mut output,
        "run_finished",
        &RunFinishedRecord {
            status: report.status,
            elapsed_seconds: report.elapsed_seconds,
            stats: report.stats,
            random_seed: report.random_seed,
        },
    )?;
    Ok(output)
}

fn push_jsonl_record<T: Serialize>(
    output: &mut String,
    kind: &'static str,
    data: &T,
) -> Result<()> {
    let record = JsonlRecord {
        schema_version: SCHEMA_VERSION,
        kind,
        data,
    };
    output.push_str(&serde_json::to_string(&record)?);
    output.push('\n');
    Ok(())
}

#[derive(Serialize)]
/// JSONL envelope shared by each streaming result-record kind.
struct JsonlRecord<'a, T> {
    /// Version governing serialized record shape.
    schema_version: u8,

    /// Record discriminator consumed before flattened payload fields.
    #[serde(rename = "type")]
    kind: &'a str,

    /// Kind-specific fields flattened into top-level record.
    #[serde(flatten)]
    data: T,
}

#[derive(Serialize)]
/// Complete JSON report for one test run.
struct RunReport<'a> {
    /// Emitted warnings including test and retry attribution, omitted when empty.
    #[serde(skip_serializing_if = "<[karva_diagnostic::TestWarning]>::is_empty")]
    warnings: &'a [karva_diagnostic::TestWarning],

    /// Version governing serialized report shape.
    schema_version: u8,

    status: RunStatus,

    /// Seed controlling randomized ordering, omitted when shuffling is disabled.
    #[serde(skip_serializing_if = "Option::is_none")]
    random_seed: Option<u64>,

    /// Whole-run wall-clock duration in seconds.
    elapsed_seconds: f64,

    stats: StatsReport,

    tests: Vec<TestReport<'a>>,

    /// Diagnostics not owned by one test, omitted when empty.
    #[serde(skip_serializing_if = "Option::is_none")]
    run_diagnostics: Option<Vec<DiagnosticReport<'a>>>,
}

impl<'a> RunReport<'a> {
    fn new(
        results: &'a AggregatedResults,
        elapsed: Duration,
        status: RunStatus,
        random_seed: Option<u64>,
    ) -> Self {
        let tests = results.test_cases.iter().map(TestReport::new).collect();
        let run_diagnostics = (!results.run_diagnostics.is_empty()).then(|| {
            results
                .run_diagnostics
                .iter()
                .map(DiagnosticReport::new)
                .collect()
        });

        Self {
            warnings: &results.warnings,
            schema_version: SCHEMA_VERSION,
            status,
            random_seed,
            elapsed_seconds: elapsed.as_secs_f64(),
            stats: StatsReport::new(results),
            tests,
            run_diagnostics,
        }
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
/// Overall run outcome exposed by machine-readable reports.
enum RunStatus {
    Passed,
    Failed,
}

impl From<ExitStatus> for RunStatus {
    fn from(value: ExitStatus) -> Self {
        match value {
            ExitStatus::Success => Self::Passed,
            ExitStatus::Failure | ExitStatus::Error => Self::Failed,
        }
    }
}

#[derive(Clone, Copy, Serialize)]
/// Aggregate test outcome counts exposed by reports.
struct StatsReport {
    total: usize,
    passed: usize,
    failed: usize,
    errors: usize,
    skipped: usize,
    expected_failure: usize,
    flaky: usize,
    slow: usize,
}

impl StatsReport {
    fn new(results: &AggregatedResults) -> Self {
        Self {
            total: results.stats.total(),
            passed: results.stats.passed(),
            failed: results.stats.failed(),
            errors: results.stats.errors(),
            skipped: results.stats.skipped(),
            expected_failure: results.stats.expected_failure(),
            flaky: results.stats.flaky(),
            slow: results.stats.slow(),
        }
    }
}

#[derive(Serialize)]
/// Final outcome and supporting data for one collected test.
struct TestReport<'a> {
    /// Callable-only measurements, with times in nanoseconds.
    #[serde(skip_serializing_if = "<[karva_diagnostic::BenchmarkResult]>::is_empty")]
    benchmarks: &'a [karva_diagnostic::BenchmarkResult],

    module: &'a str,
    name: &'a str,

    /// Fully qualified test identifier used elsewhere in Karva output.
    full_name: &'a str,

    /// Zero-based declaration index of each parametrized argument, independent of execution order.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    parameter_indices: &'a BTreeMap<String, usize>,

    status: TestStatus,

    /// Full test lifecycle duration in seconds.
    duration_seconds: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    skip_reason: Option<&'a str>,
    /// Declared reason for a matched expected failure.
    #[serde(skip_serializing_if = "Option::is_none")]
    expected_failure_reason: Option<&'a str>,
    #[serde(skip_serializing_if = "is_false")]
    flaky: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    retry: Option<RetryReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    captured_output: Option<CapturedOutputReport<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    diagnostic: Option<DiagnosticReport<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fixture_failures: Option<&'a [FixtureFailure]>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    related_diagnostics: Vec<DiagnosticReport<'a>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    attempts: Vec<AttemptReport<'a>>,
}

impl<'a> TestReport<'a> {
    fn new(case: &'a TestCaseResult) -> Self {
        let (status, skip_reason, diagnostic) = match case.outcome() {
            TestCaseOutcome::Passed => (TestStatus::Passed, None, None),
            TestCaseOutcome::ExpectedFailure { .. } => (TestStatus::ExpectedFailure, None, None),
            TestCaseOutcome::Failed { diagnostic, .. } => {
                (TestStatus::Failed, None, Some(diagnostic))
            }
            TestCaseOutcome::Error { diagnostic, .. } => {
                (TestStatus::Error, None, Some(diagnostic))
            }
            TestCaseOutcome::Skipped { reason } => (TestStatus::Skipped, reason.as_deref(), None),
        };
        let retry = case.retry().map(RetryReport::new);
        let flaky = matches!(case.outcome(), TestCaseOutcome::Passed) && retry.is_some();

        Self {
            benchmarks: case.benchmarks(),
            module: case.module_name(),
            name: case.name(),
            full_name: case.full_name(),
            parameter_indices: case.parameter_indices(),
            status,
            duration_seconds: case.duration().as_secs_f64(),
            skip_reason,
            expected_failure_reason: match case.outcome() {
                TestCaseOutcome::ExpectedFailure { reason } => reason.as_deref(),
                _ => None,
            },
            flaky,
            retry,
            captured_output: case.captured_output().map(CapturedOutputReport::new),
            diagnostic: diagnostic.map(DiagnosticReport::new),
            fixture_failures: (!case.outcome().fixture_failures().is_empty())
                .then_some(case.outcome().fixture_failures()),
            related_diagnostics: case
                .outcome()
                .related_diagnostics()
                .iter()
                .map(DiagnosticReport::new)
                .collect(),
            attempts: case.attempts().iter().map(AttemptReport::new).collect(),
        }
    }
}

#[derive(Serialize)]
/// Outcome data for one execution attempt within a retried test.
struct AttemptReport<'a> {
    /// Callable-only measurements, with times in nanoseconds.
    #[serde(skip_serializing_if = "<[karva_diagnostic::BenchmarkResult]>::is_empty")]
    benchmarks: &'a [karva_diagnostic::BenchmarkResult],

    /// One-based attempt number.
    attempt: u32,

    status: TestStatus,

    /// Declared reason for a matched expected failure.
    #[serde(skip_serializing_if = "Option::is_none")]
    expected_failure_reason: Option<&'a str>,

    /// Attempt duration in seconds.
    duration_seconds: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    captured_output: Option<CapturedOutputReport<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    diagnostic: Option<DiagnosticReport<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fixture_failures: Option<&'a [FixtureFailure]>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    related_diagnostics: Vec<DiagnosticReport<'a>>,
}

impl<'a> AttemptReport<'a> {
    fn new(attempt: &'a TestCaseAttempt) -> Self {
        let (status, diagnostic) = match attempt.outcome() {
            TestCaseOutcome::Passed => (TestStatus::Passed, None),
            TestCaseOutcome::ExpectedFailure { .. } => (TestStatus::ExpectedFailure, None),
            TestCaseOutcome::Failed { diagnostic, .. } => {
                (TestStatus::Failed, Some(DiagnosticReport::new(diagnostic)))
            }
            TestCaseOutcome::Error { diagnostic, .. } => {
                (TestStatus::Error, Some(DiagnosticReport::new(diagnostic)))
            }
            TestCaseOutcome::Skipped { .. } => (TestStatus::Skipped, None),
        };
        Self {
            benchmarks: attempt.benchmarks(),
            attempt: attempt.attempt(),
            status,
            expected_failure_reason: match attempt.outcome() {
                TestCaseOutcome::ExpectedFailure { reason } => reason.as_deref(),
                _ => None,
            },
            duration_seconds: attempt.duration().as_secs_f64(),
            captured_output: attempt.captured_output().map(CapturedOutputReport::new),
            diagnostic,
            fixture_failures: (!attempt.outcome().fixture_failures().is_empty())
                .then_some(attempt.outcome().fixture_failures()),
            related_diagnostics: attempt
                .outcome()
                .related_diagnostics()
                .iter()
                .map(DiagnosticReport::new)
                .collect(),
        }
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
/// Stable serialized outcome vocabulary for tests and attempts.
enum TestStatus {
    Passed,
    ExpectedFailure,
    Failed,
    Error,
    Skipped,
}

#[derive(Clone, Copy, Serialize)]
/// Retry progress at test completion.
struct RetryReport {
    /// Attempts already executed, including initial attempt.
    attempts: u32,

    /// Maximum attempts permitted, including initial attempt.
    max_attempts: u32,
}

impl RetryReport {
    fn new(retry: &TestCaseRetry) -> Self {
        Self {
            attempts: retry.attempts(),
            max_attempts: retry.max_attempts(),
        }
    }
}

#[derive(Serialize)]
/// Captured process streams, with empty streams omitted.
struct CapturedOutputReport<'a> {
    #[serde(skip_serializing_if = "str::is_empty")]
    stdout: &'a str,
    #[serde(skip_serializing_if = "str::is_empty")]
    stderr: &'a str,
}

impl<'a> CapturedOutputReport<'a> {
    fn new(output: &'a CapturedTestOutput) -> Self {
        Self {
            stdout: output.stdout(),
            stderr: output.stderr(),
        }
    }
}

#[derive(Serialize)]
/// JSONL payload for a diagnostic not owned by one test.
struct RunDiagnosticRecord<'a> {
    diagnostic: DiagnosticReport<'a>,
}

#[derive(Clone, Copy, Serialize)]
/// Stable machine-readable and rendered forms of one diagnostic.
struct DiagnosticReport<'a> {
    code: &'a str,
    severity: &'static str,
    message: &'a str,
    rendered: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    exception: Option<&'a karva_diagnostic::ExceptionDiagnostic>,
}

impl<'a> DiagnosticReport<'a> {
    fn new(diagnostic: &'a RenderedDiagnostic) -> Self {
        Self {
            code: diagnostic.code(),
            severity: diagnostic.severity_name(),
            message: diagnostic.message(),
            rendered: diagnostic.rendered(),
            exception: diagnostic.exception(),
        }
    }
}

#[derive(Serialize)]
/// Terminal JSONL record summarizing completed run.
struct RunFinishedRecord {
    status: RunStatus,

    /// Seed controlling randomized ordering, omitted when shuffling is disabled.
    #[serde(skip_serializing_if = "Option::is_none")]
    random_seed: Option<u64>,

    /// Whole-run wall-clock duration in seconds.
    elapsed_seconds: f64,
    stats: StatsReport,
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde skip_serializing_if passes a reference to the field"
)]
fn is_false(value: &bool) -> bool {
    !*value
}
