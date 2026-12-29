//! Top-level phases of one parallel test run.

use std::collections::HashSet;
use std::io::Write;
use std::num::NonZeroU32;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use colored::Colorize;
use crossbeam_channel::Receiver;
use karva_cache::{CACHE_DIR, RunArtifacts, RunHash, write_durations};
use karva_cli::SubTestCommand;
use karva_diagnostic::{IndividualTestResultKind, Reporter as _, TestCaseReporter};
use karva_ipc::{ControllerServer, MutationSource};
use karva_logging::Printer;
use karva_metadata::MaxFail;
use karva_metadata::filter::FiltersetSet;
use karva_project::Project;

use super::config::{ParallelTestConfig, RunOutput, WorkerCount};
use super::planning::{
    collect_tests, collection_settings, last_failed_set, previous_durations, write_last_failed,
};
use super::recovery::recover_crashed_workers;
use super::spawn::{spawn_worker, spawn_workers};
use super::supervision::WaitOutcome;
use super::worker::Worker;
use crate::binary::find_karva_worker_binary;
use crate::partition::{
    CompletedTestIndex, Partition, StaticFilter, TestOrdering, may_be_quick, partition_tests,
    prune_excluded_modules, scheduled_test_count, select_tests, worthwhile_workers,
};
use crate::shutdown::shutdown_receiver;
use crate::worker_args::{WorkerSpawn, worker_configuration};

/// Collects, partitions, executes, and aggregates one controller-side test run.
pub fn run_parallel_tests(
    project: &Project,
    config: &ParallelTestConfig,
    args: &SubTestCommand,
    printer: Printer,
) -> Result<RunOutput> {
    run_tests(project, config, args, printer, None, None)
}

/// Executes one candidate with an independent cancellation receiver.
///
/// The candidate stops at its first final failure, whatever limit the project sets.
/// Callers must disable historical caches and supply a measured run timeout.
pub fn run_mutation_tests(
    project: &Project,
    config: &ParallelTestConfig,
    args: &SubTestCommand,
    printer: Printer,
    mutation: MutationSource,
    shutdown: &Receiver<()>,
) -> Result<RunOutput> {
    run_tests(
        project,
        config,
        args,
        printer,
        Some(mutation),
        Some(shutdown),
    )
}

/// Tells the user that a suite turned out slow enough for more workers.
fn write_added_workers(printer: Printer, count: usize) {
    if count == 0 {
        return;
    }
    let mut stdout = printer.stream_for_test_result().lock();
    let label = format!("{:>12}", "Adding").green().bold();
    let workers = if count == 1 { "worker" } else { "workers" };
    if let Err(err) = writeln!(stdout, "{label} {} {workers}", count.to_string().bold()) {
        tracing::warn!(target: "karva_runner::orchestration", "failed to write worker count: {err}");
    }
}

fn run_tests(
    project: &Project,
    config: &ParallelTestConfig,
    args: &SubTestCommand,
    printer: Printer,
    mutation: Option<MutationSource>,
    shutdown_override: Option<&Receiver<()>>,
) -> Result<RunOutput> {
    // Install the Ctrl+C handler before any potentially long-running work
    // (collection, partitioning, worker spawn). Otherwise an early SIGINT
    // hits the default disposition and the run terminates silently with no
    // cancellation banner.
    let shutdown_rx = if shutdown_override.is_some() {
        shutdown_override
    } else if config.create_ctrlc_handler {
        Some(shutdown_receiver())
    } else {
        None
    };

    // Anchor the run-timeout deadline before collection so the limit covers
    // the whole run, not just test execution.
    let run_deadline = project
        .settings()
        .test()
        .run_timeout
        .map(|timeout| Instant::now() + timeout);

    let filter =
        FiltersetSet::new(&args.filter_expressions).context("invalid `--filter` expression")?;
    let collected = collect_tests(project, config.num_workers.limit())?;

    let total_tests = scheduled_test_count(&collected);
    let max_useful_workers = total_tests.max(1);
    let num_workers = config.num_workers.limit().min(max_useful_workers);

    if num_workers < config.num_workers.limit() {
        tracing::info!(target: "karva_runner::orchestration",
            total_tests,
            requested_workers = config.num_workers.limit(),
            capped_workers = num_workers,
            "Capped worker count to avoid underutilized workers"
        );
    }

    let cache_dir = project.cwd().join(CACHE_DIR);

    let mut previous_durations = previous_durations(&cache_dir, config.no_cache);

    if !previous_durations.is_empty() {
        tracing::debug!(target: "karva_runner::orchestration",
            "Found {} previous test durations to guide partitioning",
            previous_durations.len()
        );
    }

    let last_failed_set = last_failed_set(
        &cache_dir,
        config.last_failed.is_last_failed() || !config.no_cache,
    );

    let mut selected = select_tests(
        &collected,
        &previous_durations,
        &last_failed_set,
        config.last_failed,
        config.partition,
        &mut StaticFilter::new(&filter, project.cwd(), collection_settings(project)),
    );
    // Coverage totals and strict tag validation depend on loading every module.
    // A mutant's tests may too, and failing without one would wrongly kill it.
    let pruned = if mutation.is_none()
        && project.settings().coverage().sources.is_empty()
        && !project.settings().test().strict_tags
    {
        prune_excluded_modules(&mut selected)
    } else {
        Vec::new()
    };
    // On the first run of a small suite, one worker finds out whether it needs more.
    let growth_limit = (matches!(config.num_workers, WorkerCount::UpTo(_))
        && !matches!(config.test_ordering, TestOrdering::SeededShuffle(_))
        && !config.failed_first.is_failed_first()
        && num_workers > 1
        && previous_durations.is_empty()
        && may_be_quick(&selected))
    .then_some(num_workers);
    let num_workers = match config.num_workers {
        WorkerCount::UpTo(_) if growth_limit.is_some() => 1,
        // A seed must reproduce the same assignment whatever ran before it.
        WorkerCount::UpTo(_) if !matches!(config.test_ordering, TestOrdering::SeededShuffle(_)) => {
            worthwhile_workers(&selected, num_workers)
        }
        WorkerCount::Requested(_) | WorkerCount::UpTo(_) => num_workers,
    };
    tracing::debug!(target: "karva_runner::orchestration", num_workers, "Partitioning tests");

    let (partitions, mut benchmark_partition) = partition_tests(
        selected,
        num_workers,
        &previous_durations,
        &last_failed_set,
        config.failed_first,
        config.test_ordering,
        !project.settings().test().benchmark_disable && num_workers > 1,
    );
    let failed_first_active = config.failed_first.is_failed_first()
        && partitions
            .iter()
            .chain(benchmark_partition.iter())
            .any(|partition| partition.has_cached_failure(&last_failed_set));
    let scheduled_cases: usize = partitions
        .iter()
        .chain(benchmark_partition.iter())
        .map(Partition::test_count)
        .sum();
    let scheduled_tests = if config.last_failed.is_last_failed() || config.partition.is_some() {
        partitions
            .iter()
            .chain(benchmark_partition.iter())
            .flat_map(Partition::function_roots)
            .collect::<HashSet<_>>()
            .len()
            + pruned
                .iter()
                .map(|test| test.function_name().to_string())
                .collect::<HashSet<_>>()
                .len()
    } else {
        collected.test_count()
    };
    let scheduled_workers = partitions
        .iter()
        .filter(|partition| !partition.is_empty())
        .count()
        .max(usize::from(benchmark_partition.is_some()));

    if scheduled_cases + pruned.len() > 0 {
        let mut stdout = printer.stream_for_test_result().lock();
        let label = format!("{:>12}", "Starting").green().bold();
        let test_label = if scheduled_tests == 1 {
            "test"
        } else {
            "tests"
        };
        let worker_label = if scheduled_workers == 1 {
            "worker"
        } else {
            "workers"
        };
        let total_tests_bold = scheduled_tests.to_string().bold();
        let num_workers_bold = scheduled_workers.to_string().bold();
        if let Err(err) = writeln!(
            stdout,
            "{label} {total_tests_bold} {test_label} across {num_workers_bold} {worker_label}"
        ) {
            tracing::warn!(target: "karva_runner::orchestration", "failed to write test start line: {err}");
        }
    }

    let run_hash = RunHash::current_time();
    let artifacts = RunArtifacts::new(&cache_dir, &run_hash);
    let mut controller = ControllerServer::bind(&run_hash.inner())?;

    tracing::info!(target: "karva_runner::orchestration", "Spawning {} workers", scheduled_workers);

    let worker_binary = find_karva_worker_binary(project.cwd())?;
    let mut configuration = worker_configuration(project, args, failed_first_active);
    let max_fail = if mutation.is_some() {
        // One final failure kills a mutant. Only its worker enforces that limit:
        // it then finishes cleanup and exits, while a controller limit would
        // terminate it and, on Windows, wait out the whole grace period.
        std::sync::Arc::make_mut(&mut configuration)
            .options
            .test
            .get_or_insert_default()
            .max_fail = Some(MaxFail::from(NonZeroU32::MIN));
        MaxFail::unlimited()
    } else {
        project.settings().max_fail()
    };
    let is_mutation = mutation.is_some();
    std::sync::Arc::make_mut(&mut configuration).mutation = mutation;
    let mut spawn = WorkerSpawn {
        configuration,
        project,
        artifacts: &artifacts,
        controller_endpoint: controller.endpoint(),
        run_hash: &run_hash,
        args,
        num_workers: growth_limit.unwrap_or(num_workers),
        profile: config.profile.as_deref().unwrap_or("default"),
        worker_binary: &worker_binary,
        coverage_enabled: !project.settings().coverage().sources.is_empty(),
    };
    let reporter = TestCaseReporter::new(printer);
    for test in &pruned {
        reporter.report_test_case_result(
            test,
            IndividualTestResultKind::Skipped { reason: None },
            Duration::ZERO,
        );
    }

    let forward_stdout = printer.stream_for_test_result().is_enabled();
    let mut next_worker_id = partitions.len();
    let mut worker_crashed = false;
    let mut worker_manager = spawn_workers(
        &spawn,
        partitions,
        &mut controller,
        forward_stdout,
        scheduled_cases + pruned.len(),
        config.result_retention,
        growth_limit,
    )?;
    let mut pending_shares = Vec::new();

    for test in &pruned {
        worker_manager.register_pruned_test(test);
    }

    let outcome = loop {
        match worker_manager.wait_for_completion(
            shutdown_rx,
            &mut controller,
            max_fail,
            run_deadline,
            is_mutation,
        )? {
            WaitOutcome::WorkersCrashed(crashed_workers) => {
                worker_crashed = true;
                let recovery = recover_crashed_workers(
                    &mut worker_manager,
                    &mut controller,
                    crashed_workers,
                    max_fail,
                    printer,
                )?;
                if recovery.failure_limit_reached() {
                    tracing::info!(target: "karva_runner::orchestration", "Failure budget exhausted — stopping remaining workers");
                    break WaitOutcome::FailFast;
                }
                let growth_limit = worker_manager.stop_growth();
                for pending in recovery.into_replacements() {
                    spawn_worker(
                        &mut worker_manager,
                        &spawn,
                        &mut controller,
                        next_worker_id,
                        pending,
                        growth_limit.is_some(),
                        forward_stdout,
                    )?;
                    if let Some(limit) = growth_limit {
                        worker_manager.watch_growth(next_worker_id, limit);
                    }
                    next_worker_id += 1;
                }
            }
            WaitOutcome::NeedsWorkers { worker_id, workers } => {
                let completed = worker_manager.completed_test_keys();
                let completed = CompletedTestIndex::new(&completed);
                let Some(partition) = worker_manager.partition_mut(worker_id) else {
                    continue;
                };
                let unfinished = partition.unfinished(&completed);
                pending_shares = partition.shares_for_new_workers(
                    &unfinished,
                    &completed,
                    workers,
                    &previous_durations,
                    config.test_ordering,
                );
                if let Err(error) = controller.request_release(worker_id, pending_shares.concat()) {
                    // The worker still owns every test, and its exit is handled as usual.
                    tracing::warn!(target: "karva_runner::orchestration", "Failed to share tests of worker {worker_id}: {error:#}");
                }
            }
            WaitOutcome::TestsReleased {
                worker_id,
                positions,
            } => {
                let shares = std::mem::take(&mut pending_shares);
                let partitions = worker_manager
                    .partition_mut(worker_id)
                    .map(|partition| partition.hand_over(&shares, &positions))
                    .unwrap_or_default();
                write_added_workers(printer, partitions.len());
                for partition in partitions {
                    spawn_worker(
                        &mut worker_manager,
                        &spawn,
                        &mut controller,
                        next_worker_id,
                        partition,
                        false,
                        forward_stdout,
                    )?;
                    next_worker_id += 1;
                }
            }
            WaitOutcome::AllCompleted => {
                if let Some(partition) = benchmark_partition.take() {
                    if let Some(outcome) =
                        worker_manager.stop_outcome(shutdown_rx, max_fail, run_deadline)
                    {
                        break outcome;
                    }
                    // Reuse aggregation, budgets, and recovery while isolating
                    // measurements from every ordinary worker and its cleanup.
                    spawn.num_workers = 1;
                    spawn_worker(
                        &mut worker_manager,
                        &spawn,
                        &mut controller,
                        next_worker_id,
                        partition,
                        false,
                        forward_stdout,
                    )?;
                    next_worker_id += 1;
                } else {
                    break WaitOutcome::AllCompleted;
                }
            }
            outcome => break outcome,
        }
    };
    let termination_grace_period = project.settings().test().termination_grace_period();
    let timed_out_workers: Vec<_> = if matches!(outcome, WaitOutcome::TimedOut) {
        worker_manager.workers().iter().map(Worker::id).collect()
    } else {
        Vec::new()
    };
    let interrupted_tests = if matches!(outcome, WaitOutcome::Cancelled) {
        worker_manager.cancel_and_kill(printer, &mut controller, termination_grace_period)?
    } else {
        worker_manager.terminate_remaining(termination_grace_period);
        if matches!(outcome, WaitOutcome::FailFast | WaitOutcome::TimedOut) {
            controller.disconnect_readers()?;
        }
        Vec::new()
    };

    let timed_out = matches!(outcome, WaitOutcome::TimedOut);

    worker_manager.finish_events(&mut controller)?;
    let rewritten_sources = worker_manager.apply_inline_updates(project.cwd());
    let mut incomplete_tests: Vec<_> = interrupted_tests
        .iter()
        .map(|test| test.name.clone())
        .collect();
    for worker in timed_out_workers {
        if let Some(checkpoint) = controller.take_worker_checkpoint(worker)? {
            incomplete_tests.push(checkpoint.name);
        }
    }
    let mut results = worker_manager.take_results();
    for test in interrupted_tests {
        results.register_interrupted_test(&test.name, test.duration);
    }
    results.enforce_warning_budget(project.settings().test().max_warnings);
    let results = results.into_sorted();

    if !config.no_cache {
        write_last_failed(&cache_dir, &results.failed_tests);
        // Partial runs retain other history.
        previous_durations.update(&results.durations);
        // Tests excluded by a filter are also reported as skipped.
        if args.filter_expressions.is_empty() && args.run_ignored.is_none() {
            previous_durations.record_skipped(&results.durations);
        }
        if let Err(err) = write_durations(&cache_dir, &previous_durations) {
            tracing::warn!(target: "karva_runner::orchestration", "Failed to write test durations to cache: {err}");
        }
    }

    let coverage_files = if project.settings().coverage().sources.is_empty() || worker_crashed {
        if worker_crashed && !project.settings().coverage().sources.is_empty() {
            tracing::warn!(target: "karva_runner::orchestration",
                "Coverage report skipped because a crashed worker could not save complete data"
            );
        }
        Vec::new()
    } else {
        artifacts.coverage_files()?
    };

    Ok(RunOutput {
        incomplete_tests,
        cancelled: matches!(outcome, WaitOutcome::Cancelled),
        results,
        coverage_files,
        timed_out,
        rewritten_sources,
    })
}
