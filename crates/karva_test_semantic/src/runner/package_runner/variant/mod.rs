//! Orchestration and reporting for one concrete test variant.

use std::time::{Duration, Instant};

use karva_coverage_runtime::CoveragePhase;
use karva_diagnostic::TestExecutionOutcome;
use karva_metadata::RunIgnoredMode;
use karva_metadata::filter::EvalContext;
use karva_python_semantic::QualifiedTestName;
use pyo3::prelude::*;

use crate::warnings::{WarningCapture, warning_capture_error};

use crate::output_capture::PythonOutputCapture;
use crate::runner::test_iterator::TestVariant;
use crate::utils::{set_attempt_env, set_test_name_env};

use super::PackageRunner;

mod attempt;
mod identity;
mod input;
mod reporting;
mod settings;
mod timeout;

use attempt::{PreparedTestAttempt, TestLifecycleAttempt};
pub(super) use input::VariantInput;
use settings::VariantSettings;

impl PackageRunner<'_, '_> {
    /// Runs one concrete parameter and fixture combination.
    pub(super) fn execute_test_variant(
        &mut self,
        py: Python<'_>,
        variant: TestVariant<'_>,
    ) -> bool {
        VariantRunner::new(self, py, variant).execute()
    }
}

/// Owns all state that remains stable while one test variant retries.
///
/// Keeping variant state separate from [`PackageRunner`] makes retry behavior
/// local: run-wide caches stay on the package runner, while parameter values,
/// fixture selections, tags, and identity stay here.
struct VariantRunner<'runner, 'context, 'settings, 'test, 'py> {
    /// Run-wide owner for fixtures, reporting, settings, and coverage.
    package_runner: &'runner mut PackageRunner<'context, 'settings>,
    /// Attached Python interpreter used by every attempt.
    py: Python<'py>,
    /// Variant inputs shared by setup, retries, and reporting.
    input: VariantInput<'test>,
}

impl<'runner, 'context, 'settings, 'test, 'py>
    VariantRunner<'runner, 'context, 'settings, 'test, 'py>
{
    /// Captures raw variant inputs before any fixture setup begins.
    fn new(
        package_runner: &'runner mut PackageRunner<'context, 'settings>,
        py: Python<'py>,
        variant: TestVariant<'test>,
    ) -> Self {
        Self {
            package_runner,
            py,
            input: VariantInput::from_test_variant(variant),
        }
    }

    /// Executes setup, all required attempts, teardown, and final reporting.
    fn execute(mut self) -> bool {
        let unresolved_test_name = self.unresolved_test_name();
        if self
            .package_runner
            .context
            .should_resume_skip(&unresolved_test_name)
        {
            return true;
        }
        if let Some(result) = self.should_skip(&unresolved_test_name) {
            return result;
        }

        if let Some(error) = self.input.fixture_error.take() {
            let key = (
                self.input.module_path.clone(),
                self.input.test.name().to_string(),
            );
            if !self.package_runner.reported_fixture_errors.insert(key) {
                return true;
            }
            return self.package_runner.context.register_test_case_result(
                &QualifiedTestName::new(self.input.test.name().clone()),
                TestExecutionOutcome::error(*error),
                Duration::ZERO,
                None,
            );
        }

        let (initial_test_name, initial_name_is_exact) =
            self.initial_test_name(unresolved_test_name);
        // Flush checkpoint before fixture setup; it covers setup and test body.
        self.package_runner
            .context
            .report_test_started(&initial_test_name);
        self.package_runner.exception_capture.begin_attempt();
        self.begin_pending_coverage_setup();
        let output_capture = self.start_output_capture();
        let first_attempt = self.prepare_attempt(output_capture);
        let settings = if initial_name_is_exact {
            self.settings(
                &first_attempt.fixtures.function_arguments,
                Some(initial_test_name),
            )
        } else {
            let settings = self.settings(&first_attempt.fixtures.function_arguments, None);
            if settings.identity.qualified_test_name != initial_test_name {
                self.package_runner
                    .context
                    .report_test_identified(&settings.identity.qualified_test_name);
            }
            settings
        };
        self.resolve_pending_coverage_setup(&settings.identity.qualified_name);
        let test_name_env_result = set_test_name_env(self.py, &settings.identity.qualified_name);

        tracing::debug!("Running test `{}`", settings.identity.qualified_test_name);
        let mut attempt_number = self
            .package_runner
            .context
            .resume_attempt(&settings.identity.qualified_test_name);
        let mut prepared_attempt = Some(first_attempt);
        let mut prior_attempts = Vec::new();

        let final_attempt = loop {
            let attempt_env_result =
                set_attempt_env(self.py, attempt_number, settings.retry.max_attempts);
            let prepared = prepared_attempt
                .take()
                .unwrap_or_else(|| self.prepare_retry(&settings));
            self.set_coverage_context(&settings.identity.qualified_name, CoveragePhase::Run);
            let attempt = self.execute_attempt(
                &settings,
                &test_name_env_result,
                attempt_env_result,
                prepared,
                (attempt_number, &prior_attempts),
            );

            if attempt.retryable && attempt_number < settings.retry.max_attempts {
                self.package_runner.context.report_test_attempt(
                    &settings.identity.qualified_test_name,
                    attempt_number,
                    attempt.lifecycle.outcome.result_kind(),
                    attempt.lifecycle.duration,
                );
                prior_attempts.push(attempt.lifecycle);
                tracing::debug!("Retrying test `{}`", settings.identity.qualified_test_name);
                attempt_number += 1;
            } else {
                break attempt.lifecycle;
            }
        };

        self.finish(&settings, prior_attempts, final_attempt)
    }

    /// Prepares fixture values and records setup duration for one attempt.
    fn prepare_attempt(
        &mut self,
        output_capture: Option<PythonOutputCapture>,
    ) -> PreparedTestAttempt {
        let filters = self
            .package_runner
            .context
            .settings()
            .test()
            .warning_filters
            .iter()
            .chain(self.input.tags.warning_filters().iter());
        let warning_capture = match WarningCapture::start(self.py, filters) {
            Ok(capture) => Some(capture),
            Err(error) => {
                self.package_runner
                    .state
                    .add_run_diagnostic(warning_capture_error(&error));
                None
            }
        };
        let benchmark_active = self.input.fixtures.plan.uses_benchmark();
        let benchmark_setup = benchmark_active.then(|| {
            self.input
                .tags
                .benchmark_options(self.py)
                .and_then(|options| {
                    self.py
                        .import("karva._benchmark")?
                        .getattr("_start")?
                        .call1((
                            self.package_runner
                                .context
                                .settings()
                                .test()
                                .benchmark_disable,
                            options,
                        ))
                        .map(|_| ())
                })
        });
        let setup_start = Instant::now();
        let (mut method_attempt, mut method_setup_error) =
            match self.input.test.prepare_method_attempt(self.py) {
                Ok(method) => (Some(method), None),
                Err(error) => (None, Some(error)),
            };
        let method_has_hooks = method_attempt
            .as_ref()
            .is_some_and(|method| method.setup.is_some() || method.teardown.is_some());
        let mut method_setup_ran = false;
        let fixtures =
            if method_setup_error.is_none() && benchmark_setup.as_ref().is_none_or(Result::is_ok) {
                let mut run_method_setup = || {
                    method_setup_ran = true;
                    method_setup_error = method_attempt.as_mut().and_then(|method| {
                        method.setup.as_ref().and_then(|setup| {
                            attempt::call_xunit_hook(self.py, setup, &method.callable).err()
                        })
                    });
                    if let Some(error) = &method_setup_error
                        && let Some(method) = &mut method_attempt
                    {
                        method.setup_error = Some(error.clone_ref(self.py));
                    }
                    method_setup_error.is_none()
                };
                self.package_runner.prepare_test_fixtures(
                    self.py,
                    &self.input,
                    method_has_hooks.then_some(&mut run_method_setup as &mut dyn FnMut() -> bool),
                )
            } else {
                super::fixture::PreparedFixtures {
                    function_arguments: crate::runner::FixtureArguments::default(),
                    setup_result: Ok(()),
                    skipped_setup: None,
                    function_finalizers: None,
                    request_guards: Vec::new(),
                }
            };
        PreparedTestAttempt {
            benchmark_setup,
            fixtures,
            setup_duration: setup_start.elapsed(),
            output_capture,
            warning_capture,
            method_attempt,
            method_setup_error,
            method_setup_ran,
        }
    }

    /// Prepares a retry under its setup coverage context.
    fn prepare_retry(&mut self, settings: &VariantSettings) -> PreparedTestAttempt {
        self.package_runner.exception_capture.begin_attempt();
        self.set_coverage_context(&settings.identity.qualified_name, CoveragePhase::Setup);
        let output_capture = self.start_output_capture();
        self.prepare_attempt(output_capture)
    }

    /// Returns a registered skip result when filters or skip policy exclude this variant.
    fn should_skip(&self, qualified: &QualifiedTestName) -> Option<bool> {
        let filter = &self.package_runner.context.settings().test().filter;
        let run_ignored = self.package_runner.context.settings().test().run_ignored;

        if !filter.is_empty() {
            let display_name = qualified.to_string();
            let tag_names = self.input.tags.tag_names();
            let context = EvalContext {
                test_name: &display_name,
                tags: &tag_names,
            };
            if !filter.matches(&context) {
                return Some(self.package_runner.context.register_test_case_result(
                    qualified,
                    TestExecutionOutcome::Skipped { reason: None },
                    Duration::ZERO,
                    None,
                ));
            }
        }

        let skipped = match run_ignored {
            RunIgnoredMode::Default => self.input.tags.should_skip(),
            RunIgnoredMode::Only => {
                let (should_skip, _) = self.input.tags.should_skip();
                (!should_skip, None)
            }
            RunIgnoredMode::All => (false, None),
        };
        let (true, reason) = skipped else {
            return None;
        };
        Some(self.package_runner.context.register_test_case_result(
            qualified,
            TestExecutionOutcome::Skipped { reason },
            Duration::ZERO,
            None,
        ))
    }

    /// Starts best-effort Python output capture when terminal output is hidden.
    fn start_output_capture(&mut self) -> Option<PythonOutputCapture> {
        if self
            .package_runner
            .context
            .settings()
            .terminal()
            .show_python_output
        {
            return None;
        }

        match PythonOutputCapture::start(self.py) {
            Ok(capture) => {
                if let Err(error) = self.package_runner.ensure_python_stdin_capture(self.py) {
                    tracing::warn!("failed to start Python stdin capture: {error}");
                    if let Err(restore_error) = capture.finish(self.py) {
                        tracing::warn!(
                            "failed to restore output capture after stdin setup error: {restore_error}"
                        );
                    }
                    self.package_runner.finish_python_stdin_capture(self.py);
                    return None;
                }
                self.package_runner.ensure_stdin_capture(self.py);
                Some(capture)
            }
            Err(error) => {
                tracing::warn!("failed to start Python output capture: {error}");
                None
            }
        }
    }

    /// Marks setup whose full fixture-derived test identity is not known yet.
    fn begin_pending_coverage_setup(&self) {
        if let Some(coverage) = self.package_runner.coverage {
            coverage.begin_pending_test_setup(self.py);
        }
    }

    /// Resolves pending setup observations to the final qualified test identity.
    fn resolve_pending_coverage_setup(&self, test: &str) {
        if let Some(coverage) = self.package_runner.coverage {
            coverage.resolve_pending_test_setup(self.py, test);
        }
    }

    /// Updates coverage attribution for one test lifecycle phase.
    fn set_coverage_context(&self, test: &str, phase: CoveragePhase) {
        if let Some(coverage) = self.package_runner.coverage {
            coverage.set_test_context(self.py, test, phase);
        }
    }

    /// Restores session attribution between test variants.
    fn clear_coverage_context(&self) {
        if let Some(coverage) = self.package_runner.coverage {
            coverage.clear_test_context(self.py);
        }
    }
}
