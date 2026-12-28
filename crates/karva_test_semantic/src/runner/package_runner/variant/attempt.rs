//! Setup, Python call, teardown, and retry decision for one test attempt.

use std::time::{Duration, Instant};

use karva_coverage_runtime::CoveragePhase;
use karva_diagnostic::{CapturedTestOutput, TestExecutionAttempt, TestExecutionOutcome};
use pyo3::prelude::*;

use crate::diagnostic::unhandled_exception_diagnostic;
use crate::discovery::models::function::MethodAttempt;
use crate::extensions::functions::snapshot::set_snapshot_context;
use crate::extensions::tags::skip::{extract_skip_reason, is_skip_exception};
use crate::utils::{run_async_test_with_timeout, run_coroutine};
use crate::warnings::{WarningCapture, warning_capture_error};

use super::reporting::finish_output_capture;
use super::{VariantRunner, VariantSettings};
use crate::output_capture::PythonOutputCapture;
use crate::runner::FixtureArguments;
use crate::runner::package_runner::fixture::PreparedFixtures;
use crate::runner::package_runner::outcome::{
    OutcomeContext, PhaseDurations, TestCallOutcome, apply_fail_slow_budget,
    attach_related_diagnostics, classify_test_result, reject_non_none_return,
};

impl VariantRunner<'_, '_, '_, '_, '_> {
    /// Runs one setup/call/teardown lifecycle and decides retry eligibility.
    pub(super) fn execute_attempt(
        &mut self,
        settings: &VariantSettings,
        test_name_env_result: &PyResult<()>,
        attempt_env_result: PyResult<()>,
        prepared: PreparedTestAttempt,
        progress: (u32, &[TestLifecycleAttempt]),
    ) -> AttemptResult {
        let (attempt_number, prior_attempts) = progress;
        let PreparedTestAttempt {
            fixtures:
                PreparedFixtures {
                    function_arguments,
                    setup_result,
                    skipped_setup,
                    function_finalizers,
                    request_guards,
                },
            setup_duration,
            output_capture,
            warning_capture,
            benchmark_setup,
            method_attempt,
            method_setup_error,
            method_setup_ran,
        } = prepared;
        let shared_output =
            if !settings.execution.is_async && settings.execution.timeout_seconds.is_some() {
                output_capture
                    .as_ref()
                    .and_then(|capture| match capture.watchdog_output(self.py) {
                        Ok(output) => Some(output),
                        Err(error) => {
                            tracing::warn!("failed to mirror timeout output: {error}");
                            None
                        }
                    })
            } else {
                None
            };

        let benchmark_active = benchmark_setup.is_some();
        let method_setup_succeeded = method_setup_error.is_none();
        let body = match (method_setup_error, setup_result) {
            (Some(error), _) => {
                let outcome = if is_skip_exception(self.py, &error) {
                    TestExecutionOutcome::Skipped {
                        reason: extract_skip_reason(self.py, &error),
                    }
                } else {
                    TestExecutionOutcome::error(crate::diagnostic::test_failure_diagnostic(
                        self.py,
                        self.input.test.definition(),
                        &FixtureArguments::default(),
                        &error,
                        self.package_runner.context.is_verbose(),
                    ))
                };
                AttemptBody {
                    outcome,
                    call_duration: Duration::ZERO,
                    retryable: false,
                }
            }
            (None, Ok(())) => self.execute_test_body(
                settings,
                test_name_env_result,
                attempt_env_result.and(benchmark_setup.unwrap_or(Ok(()))),
                &function_arguments,
                method_attempt.as_ref(),
                super::timeout::TimeoutAttempt {
                    attempt_number,
                    setup_duration,
                    prior_attempts,
                    shared_output,
                },
            ),
            (None, Err(error)) => {
                let outcome = skipped_setup.unwrap_or_else(|| error.into_outcome());
                AttemptBody {
                    retryable: !outcome.is_skipped(),
                    outcome,
                    call_duration: Duration::ZERO,
                }
            }
        };

        let skipped = body.outcome.is_skipped();
        self.set_coverage_context(&settings.identity.qualified_name, CoveragePhase::Teardown);
        let teardown_start = Instant::now();
        let mut finalizer_diagnostics = self
            .package_runner
            .clean_up_test_attempt(self.py, function_finalizers.as_ref());
        if let Some(method) = method_attempt
            && method_setup_ran
            && method_setup_succeeded
            && let Some(teardown) = method.teardown
            && let Err(error) = call_xunit_hook(self.py, &teardown, &method.callable)
        {
            finalizer_diagnostics.push(crate::diagnostic::test_failure_diagnostic(
                self.py,
                self.input.test.definition(),
                &FixtureArguments::default(),
                &error,
                self.package_runner.context.is_verbose(),
            ));
        }
        for guard in request_guards {
            guard.deactivate();
        }
        // Argument references can keep fixture values alive after cache cleanup.
        // Include their destruction in teardown attribution and timing.
        drop(function_arguments);
        let benchmarks = if benchmark_active {
            self.py
                .import("karva._benchmark")
                .and_then(|module| module.getattr("_finish")?.call0()?.extract::<String>())
                .and_then(|json| {
                    serde_json::from_str::<Vec<karva_diagnostic::BenchmarkResult>>(&json).map_err(
                        |error| pyo3::exceptions::PyRuntimeError::new_err(error.to_string()),
                    )
                })
        } else {
            Ok(Vec::new())
        };
        let benchmarks = match benchmarks {
            Ok(results) => results,
            Err(error) => {
                finalizer_diagnostics.push(crate::diagnostic::test_failure_diagnostic(
                    self.py,
                    self.input.test.definition(),
                    &FixtureArguments::default(),
                    &error,
                    self.package_runner.context.is_verbose(),
                ));
                Vec::new()
            }
        };
        let teardown_failed = !finalizer_diagnostics.is_empty();
        let phases = PhaseDurations {
            setup: setup_duration,
            call: body.call_duration,
            teardown: teardown_start.elapsed(),
        };
        let duration = phases.total();
        let budget_exceeded = settings
            .retry
            .fail_slow_budget
            .is_some_and(|budget| duration > budget);
        let outcome = attach_related_diagnostics(body.outcome, finalizer_diagnostics);
        let outcome = apply_fail_slow_budget(
            outcome,
            duration,
            phases,
            settings.retry.fail_slow_budget,
            self.input.test.definition(),
        );

        if let Some(capture) = warning_capture
            && let Err(error) = capture.finish(
                self.py,
                self.package_runner.context,
                Some(&settings.identity.qualified_name),
                Some(attempt_number),
            )
        {
            self.package_runner
                .state
                .add_run_diagnostic(warning_capture_error(&error));
        }
        let captured_output = finish_output_capture(self.py, output_capture);
        let events = self.package_runner.exception_capture.finish_attempt();
        // A retry must not hide an unhandled exception behind a later pass.
        let retryable = events.is_empty()
            && (body.retryable || teardown_failed || (budget_exceeded && !skipped));
        let diagnostics = events
            .iter()
            .map(|event| {
                unhandled_exception_diagnostic(
                    self.py,
                    event,
                    Some(self.input.test.definition()),
                    self.package_runner.context.is_verbose(),
                )
            })
            .collect();
        let outcome = attach_related_diagnostics(outcome, diagnostics);

        AttemptResult {
            lifecycle: TestLifecycleAttempt {
                attempt: attempt_number,
                outcome,
                duration,
                captured_output,
                benchmarks,
            },
            retryable,
        }
    }

    /// Executes and classifies the Python test body after successful setup.
    fn execute_test_body(
        &self,
        settings: &VariantSettings,
        test_name_env_result: &PyResult<()>,
        attempt_env_result: PyResult<()>,
        function_arguments: &crate::runner::FixtureArguments,
        method_attempt: Option<&MethodAttempt>,
        timeout_attempt: super::timeout::TimeoutAttempt<'_>,
    ) -> AttemptBody {
        set_snapshot_context(
            settings
                .identity
                .snapshot_context
                .for_attempt(timeout_attempt.attempt_number),
        );
        let prepared_call = attempt_env_result.and_then(|()| {
            if let Err(error) = test_name_env_result {
                return Err(error.clone_ref(self.py));
            }
            if let Err(error) = &settings.execution.async_patch_result {
                return Err(error.clone_ref(self.py));
            }
            let callable = method_attempt
                .map(|method| method.callable.clone_ref(self.py))
                .unwrap_or_else(|| self.input.test.py_function.clone_ref(self.py));
            let kwargs = if function_arguments.is_empty() {
                None
            } else {
                Some(function_arguments.to_kwargs(self.py)?)
            };
            Ok((callable, kwargs))
        });
        let eligible_for_expect_fail = prepared_call.is_ok();
        let (test_result, call_duration) = match prepared_call {
            Ok((callable, keyword_arguments)) => {
                let call_start = Instant::now();
                let result = if settings.execution.is_async
                    && let Some(backend) = &function_arguments.anyio_backend
                {
                    self.py
                        .import("karva._anyio")
                        .and_then(|module| {
                            let spec = module
                                .call_method1("backend_spec", (backend,))
                                .inspect_err(|error| error.set_traceback(self.py, None))?;
                            module.call_method1(
                                "run_test",
                                (
                                    spec,
                                    &callable,
                                    keyword_arguments.as_ref(),
                                    settings.execution.timeout_seconds,
                                ),
                            )
                        })
                        .map(Bound::unbind)
                } else if let Some(seconds) = settings.execution.timeout_seconds {
                    if settings.execution.is_async {
                        run_async_test_with_timeout(
                            self.py,
                            &callable,
                            keyword_arguments.as_ref(),
                            seconds,
                        )
                    } else {
                        self.run_sync_with_deadline(
                            settings,
                            &callable,
                            keyword_arguments.as_ref(),
                            seconds,
                            timeout_attempt,
                        )
                    }
                } else {
                    let result = if let Some(keyword_arguments) = keyword_arguments {
                        callable.call(self.py, (), Some(&keyword_arguments))
                    } else {
                        callable.call0(self.py)
                    };
                    if settings.execution.is_async {
                        result.and_then(|coroutine| run_coroutine(self.py, coroutine))
                    } else {
                        result
                    }
                };
                (
                    result.and_then(|value| {
                        if self.input.test.is_unittest() && !value.bind(self.py).is_none() {
                            if value.bind(self.py).is(true.into_pyobject(self.py)?) {
                                return Ok(TestCallOutcome::ExpectedFailure);
                            }
                            return Err(PyErr::from_value(value.into_bound(self.py)));
                        }
                        Ok(reject_non_none_return(self.py, &value))
                    }),
                    call_start.elapsed(),
                )
            }
            Err(error) => (Err(error), Duration::ZERO),
        };
        let result = classify_test_result(
            self.py,
            test_result,
            &OutcomeContext {
                definition: self.input.test.definition(),
                function_arguments,
                expect_fail_tag: eligible_for_expect_fail
                    .then_some(self.input.tags.expect_fail_tag().as_ref())
                    .flatten(),
                verbose: self.package_runner.context.is_verbose(),
            },
        );

        AttemptBody {
            outcome: result.outcome,
            call_duration,
            retryable: result.retryable,
        }
    }
}

/// Test-body result before common teardown and duration policy are applied.
struct AttemptBody {
    /// Classified result before teardown diagnostics and budgets.
    outcome: TestExecutionOutcome,

    /// Time spent invoking the Python test function.
    call_duration: Duration,

    /// Whether test-body policy permits another attempt.
    retryable: bool,
}

pub(super) fn call_xunit_hook(
    py: Python<'_>,
    hook: &Py<PyAny>,
    method: &Py<PyAny>,
) -> PyResult<()> {
    let hook = hook.bind(py);
    let mut arg_count: usize = hook
        .getattr("__code__")?
        .getattr("co_argcount")?
        .extract()?;
    if hook.getattr("__self__").is_ok() {
        arg_count = arg_count.saturating_sub(1);
    }
    if arg_count > 0 {
        hook.call1((method,)).map(drop)
    } else {
        hook.call0().map(drop)
    }
}

/// Fixture setup and timing captured before one test attempt.
pub(super) struct PreparedTestAttempt {
    /// Validation of the benchmark session before fixture setup.
    pub(super) benchmark_setup: Option<PyResult<()>>,
    /// Arguments and setup failures.
    pub(super) fixtures: PreparedFixtures,
    /// Duration of fixture and parameter preparation.
    pub(super) setup_duration: Duration,
    /// Python stdout and stderr capture spanning setup, call, and teardown.
    pub(super) output_capture: Option<PythonOutputCapture>,
    /// Warning policy and capture spanning this attempt's complete lifecycle.
    pub(super) warning_capture: Option<WarningCapture>,
    /// Class instance and xUnit hooks reused for this attempt.
    pub(super) method_attempt: Option<MethodAttempt>,
    /// Error from `setup_method`, before fixture setup begins.
    pub(super) method_setup_error: Option<PyErr>,
    /// Whether `setup_method` actually ran for this attempt.
    pub(super) method_setup_ran: bool,
}

/// Completed call lifecycle plus retry decision.
pub(super) struct AttemptResult {
    /// Outcome and duration retained for reporting.
    pub(super) lifecycle: TestLifecycleAttempt,
    /// Whether policy permits retrying this result.
    pub(super) retryable: bool,
}

/// Reportable result for one initial or retry attempt.
#[derive(Clone)]
pub(super) struct TestLifecycleAttempt {
    /// One-based attempt number.
    pub(super) attempt: u32,
    /// Classified outcome after teardown and budget checks.
    pub(super) outcome: TestExecutionOutcome,
    /// Full setup, call, and teardown duration.
    pub(super) duration: Duration,
    /// Output captured only during this attempt.
    pub(super) captured_output: Option<CapturedTestOutput>,

    /// Callable-only samples collected during this attempt.
    pub(super) benchmarks: Vec<karva_diagnostic::BenchmarkResult>,
}

impl TestLifecycleAttempt {
    /// Converts internal lifecycle state to diagnostic reporting state.
    pub(super) fn into_execution_attempt(self) -> TestExecutionAttempt {
        TestExecutionAttempt::new(
            self.attempt,
            self.outcome,
            self.duration,
            self.captured_output,
        )
        .with_benchmarks(self.benchmarks)
    }
}
