use std::collections::{BTreeMap, BTreeSet};

use camino::Utf8Path;
use karva_collector::CollectionSettings;
use karva_diagnostic::{
    CapturedTestOutput, Diagnostic, IndividualTestResultKind, Reporter, TestExecutionOutcome,
    TestExecutionResult, sort_diagnostics_for_display,
};
use karva_metadata::ProjectSettings;
use karva_python_semantic::{ModulePath, QualifiedFunctionName, QualifiedTestName, TestCacheKey};
use ruff_python_ast::PythonVersion;

use crate::{InlineUpdateSink, RunRequest, TestClaims};

/// Immutable configuration and reporting services shared by one test run.
pub struct Context<'a> {
    /// Current working directory.
    cwd: &'a Utf8Path,

    /// Project-level configuration settings.
    settings: &'a ProjectSettings,

    /// The Python version being used for this test run.
    python_version: PythonVersion,

    /// Reporter for outputting test progress and results.
    reporter: &'a dyn Reporter,

    /// Delivery for inline snapshot updates.
    inline_update_sink: InlineUpdateSink,

    /// Tests other workers may take over, or `None` when this worker runs all of its own.
    claims: Option<&'a TestClaims>,

    /// Cases already committed by an earlier worker generation.
    resume_skip: &'a BTreeSet<TestCacheKey>,

    /// Next attempt numbers supplied by controller-side timeout recovery.
    resume_attempts: &'a BTreeMap<TestCacheKey, u32>,

    /// Whether diagnostics should include the full Python call chain.
    verbose: bool,
}

/// Run-level diagnostics retained until execution completes.
#[derive(Default)]
pub struct RunState {
    /// Discovery, fixture, and coverage diagnostics not owned by one test case.
    run_diagnostics: Vec<Diagnostic>,
}

impl<'a> Context<'a> {
    /// Retains borrowed run services while leaving owned test paths on the request.
    pub(super) fn from_request(request: &RunRequest<'a>) -> Self {
        Self {
            cwd: request.cwd,
            settings: request.settings,
            python_version: request.python_version,
            reporter: request.reporter,
            inline_update_sink: request.inline_update_sink.clone(),
            claims: request.claims,
            resume_skip: request.resume_skip,
            resume_attempts: request.resume_attempts,
            verbose: request.verbose,
        }
    }

    pub(super) fn cwd(&self) -> &'a Utf8Path {
        self.cwd
    }

    pub(super) fn settings(&self) -> &'a ProjectSettings {
        self.settings
    }

    pub(super) fn is_verbose(&self) -> bool {
        self.verbose
    }

    pub(super) fn claims(&self) -> Option<&'a TestClaims> {
        self.claims
    }

    /// Whether crash recovery already committed this exact case.
    pub(super) fn should_resume_skip(&self, test_name: &QualifiedTestName) -> bool {
        !self.resume_skip.is_empty() && self.resume_skip.contains(&test_name.cache_key())
    }

    /// Returns the first attempt for this fresh interpreter generation.
    pub(super) fn resume_attempt(&self, test_name: &QualifiedTestName) -> u32 {
        if self.resume_attempts.is_empty() {
            return 1;
        }
        self.resume_attempts
            .get(&test_name.cache_key())
            .copied()
            .unwrap_or(1)
    }

    /// Reporting is independent of Python and can be used by a timeout watchdog.
    pub(super) fn reporter(&self) -> &dyn Reporter {
        self.reporter
    }

    pub(super) fn inline_update_sink(&self) -> InlineUpdateSink {
        self.inline_update_sink.clone()
    }

    pub(super) fn collection_settings(&'a self) -> CollectionSettings<'a> {
        CollectionSettings {
            python_version: self.python_version,
            python_classes: self.settings.test().python_classes.as_deref(),
            test_function_prefix: &self.settings.test().test_function_prefix,
            respect_ignore_files: self.settings.src().respect_ignore_files,
            collect_fixtures: true,
            collect_imported_tests: self.settings.test().collect_imported_tests,
            collect_doctests: self.settings.test().doctest_modules,
        }
    }

    /// Records entry into one test's setup-or-execution lifecycle.
    ///
    /// Forwarded before fixture setup so crashes and cancellation can name the
    /// in-flight test. Fixture-derived parameters may refine the name later.
    pub fn report_test_started(&self, test_case_name: &QualifiedTestName) {
        self.reporter.report_test_started(test_case_name);
    }

    /// Refines the active test checkpoint after fixture parameters resolve.
    pub fn report_test_identified(&self, test_case_name: &QualifiedTestName) {
        self.reporter.report_test_identified(test_case_name);
    }

    /// Commits completed results before broader-scope fixture cleanup begins.
    pub(super) fn flush_test_results(&self) {
        self.reporter.flush_test_results();
    }

    /// Returns the parser target matching the embedded interpreter.
    pub fn python_version(&self) -> PythonVersion {
        self.python_version
    }
}

impl RunState {
    pub(super) fn into_result(mut self) -> Vec<Diagnostic> {
        sort_diagnostics_for_display(&mut self.run_diagnostics);
        self.run_diagnostics
    }

    pub(super) fn add_run_diagnostic(&mut self, diagnostic: Diagnostic) {
        self.run_diagnostics.push(diagnostic);
    }
}

impl Context<'_> {
    /// Forwards a warning without converting it into a failure diagnostic.
    pub(super) fn report_warning(&self, warning: karva_diagnostic::TestWarning) {
        self.reporter.report_warning(warning);
    }

    /// Reports a final non-retried test outcome.
    ///
    /// Returns whether the outcome counts as successful for failure-budget accounting.
    pub fn register_test_case_result(
        &self,
        test_case_name: &QualifiedTestName,
        outcome: TestExecutionOutcome,
        duration: std::time::Duration,
        captured_output: Option<CapturedTestOutput>,
    ) -> bool {
        self.register_completed_result(
            test_case_name,
            TestExecutionResult::new(test_case_name, outcome, duration, captured_output),
        )
    }

    /// Reports one completed attempt, retaining any callable measurements.
    pub(super) fn register_completed_result(
        &self,
        test_case_name: &QualifiedTestName,
        test_case: TestExecutionResult,
    ) -> bool {
        let passed = !test_case.outcome().is_non_success();
        let duration = test_case.duration();
        let cache_key = test_case_name.cache_key();
        let result_kind = test_case.outcome().result_kind();
        // Publishing a failure can immediately trigger fail-fast termination.
        // Write the status line before the controller can stop this worker.
        if let Some(attempt) = self.resume_attempts.get(&cache_key) {
            self.reporter
                .report_test_attempt(test_case_name, *attempt, result_kind, duration);
        } else {
            self.reporter
                .report_test_case_result(test_case_name, result_kind, duration);
        }
        self.reporter.report_test_completed(&cache_key, test_case);

        passed
    }

    pub(super) fn register_module_skip(&self, module_path: &ModulePath, reason: Option<String>) {
        let name = QualifiedTestName::new(QualifiedFunctionName::new(
            "<module>".to_string(),
            module_path.clone(),
        ));
        self.register_test_case_result(
            &name,
            TestExecutionOutcome::Skipped { reason },
            std::time::Duration::ZERO,
            None,
        );
    }

    /// Forwards a per-attempt outcome to the reporter.
    pub fn report_test_attempt(
        &self,
        test_case_name: &QualifiedTestName,
        attempt: u32,
        result: IndividualTestResultKind,
        duration: std::time::Duration,
    ) {
        self.reporter
            .report_test_attempt(test_case_name, attempt, result, duration);
    }

    /// Mark a test as slow: increments the slow counter and emits the
    /// `SLOW` reporter line. Called once per test variant whose total
    /// runtime exceeded the configured `slow-timeout`.
    pub fn register_slow_test(
        &self,
        test_case_name: &QualifiedTestName,
        duration: std::time::Duration,
    ) {
        self.reporter.report_test_slow(test_case_name, duration);
    }

    /// Reports the final outcome of a retried test without emitting a duplicate
    /// result line; per-attempt `TRY N STATUS` lines already showed each attempt.
    pub fn register_retried_result(
        &self,
        test_case_name: &QualifiedTestName,
        test_case: TestExecutionResult,
    ) -> bool {
        let passed = !test_case.outcome().is_non_success() && !test_case.is_flaky_failure();
        let cache_key = test_case_name.cache_key();
        self.reporter.report_test_completed(&cache_key, test_case);
        passed
    }
}
