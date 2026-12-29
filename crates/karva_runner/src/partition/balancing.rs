//! Module-aware worker load balancing.

use std::cell::OnceCell;
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use karva_cli::PartitionSelection;
use karva_python_semantic::{TestCacheKey, TestDurations};

use super::collection::{TestInfo, collect_test_paths_recursive};
use super::ordering::{order_tests_for_partitioning, seeded_order_key};
use super::{Partition, StaticFilter, TestOrdering};
use crate::orchestration::{FailurePriority, LastFailedSelection};

/// Tests sharing one module import, weighted as a unit before large groups split.
#[derive(Debug)]
struct ModuleGroup {
    /// Name shared by every test in the group.
    module_name: Arc<str>,

    /// Tests collected from this module.
    tests: Vec<TestInfo>,

    /// Sum of measured or estimated test weights in microseconds.
    total_weight: u128,

    /// Whether any test may survive the filter.
    may_run: bool,
}

impl ModuleGroup {
    fn new(test: TestInfo, total_weight: u128) -> Self {
        Self {
            module_name: Arc::clone(&test.identity.module_name),
            may_run: !test.identity.excluded,
            tests: vec![test],
            total_weight,
        }
    }

    fn add_test(&mut self, test: TestInfo, test_weight: u128) {
        self.may_run |= !test.identity.excluded;
        self.tests.push(test);
        self.total_weight += test_weight;
    }

    fn weight(&self) -> u128 {
        self.total_weight
    }
}

/// Lists the collected tests chosen by the last-failed cache and explicit slice.
///
/// Slices are assigned over the whole selected set. `filter` only annotates
/// tests, so it never moves one between slices.
pub fn select_tests(
    package: &karva_collector::CollectedPackage,
    previous_durations: &TestDurations,
    last_failed_cache: &HashSet<TestCacheKey>,
    last_failed: LastFailedSelection,
    partition_selection: Option<PartitionSelection>,
    filter: &mut StaticFilter<'_>,
) -> Vec<TestInfo> {
    let mut test_infos = Vec::new();
    collect_test_paths_recursive(package, &mut test_infos, previous_durations, filter);

    if last_failed.is_last_failed() && !last_failed_cache.is_empty() {
        let failed_function_roots = OnceCell::new();
        test_infos
            .retain(|info| is_cached_failure(info, last_failed_cache, &failed_function_roots));
    }

    // Explicit partitioning uses deterministic ordering of post-filter tests.
    if let Some(selection) = partition_selection {
        test_infos.sort_by(TestInfo::name_order);
        let mut position = 0usize;
        test_infos.retain(|info| {
            let keep = selection.contains_test(position, &info.qualified_name());
            position += 1;
            keep
        });
    }
    test_infos
}

/// Partitions selected tests with module-aware greedy load balancing.
///
/// Unseeded runs group tests by importable module: light modules
/// stay intact to avoid repeated imports and fixture setup, while heavy modules
/// split test-by-test to limit worker skew. Seeded runs instead derive both
/// order and worker assignment from stable test identities, independent of
/// duration history and sibling tests.
///
/// Measured tests weigh their duration in microseconds plus the overhead of each
/// test, and unmeasured tests the mean of the selected measured tests.
/// Tests that failed last time without a recorded duration, such as those missing
/// a fixture, weigh only that overhead. Tests the filter excludes weigh nothing
/// because workers only skip them.
///
/// When a filter excludes tests, unseeded runs use no more workers than there
/// are tests that may run or modules that must load.
///
/// With `defer_benchmarks`, the second partition contains selected benchmark
/// modules for serial execution; their durations do not affect ordinary balancing.
pub fn partition_tests(
    mut test_infos: Vec<TestInfo>,
    num_workers: usize,
    previous_durations: &TestDurations,
    last_failed_cache: &HashSet<TestCacheKey>,
    failed_first: FailurePriority,
    test_ordering: TestOrdering,
    defer_benchmarks: bool,
) -> (Vec<Partition>, Option<Partition>) {
    let failed_function_roots = OnceCell::new();
    let prioritize_failures = failed_first.is_failed_first()
        && !last_failed_cache.is_empty()
        && test_infos
            .iter()
            .any(|test| is_cached_failure(test, last_failed_cache, &failed_function_roots));

    order_tests_for_partitioning(&mut test_infos, test_ordering);

    // Select and order the complete workload first, then keep measurement
    // durations out of ordinary module grouping and worker weights.
    let mut benchmarks = defer_benchmarks
        .then(|| {
            let mut partition = Partition::new();
            for test in test_infos.extract_if(.., |test| test.identity.benchmark) {
                let weight = test
                    .duration
                    .map_or(1, |duration| duration_weight(duration, test.measured_cases));
                partition.add_test(test, weight);
            }
            partition
        })
        .filter(|partition| !partition.is_empty());
    if prioritize_failures && let Some(partition) = &mut benchmarks {
        partition.prioritize_failures(last_failed_cache, previous_durations);
    }

    if let TestOrdering::SeededShuffle(seed) = test_ordering {
        let mut partitions = partition_shuffled_tests(test_infos, num_workers, seed);
        if prioritize_failures {
            for partition in &mut partitions {
                partition.prioritize_failures(last_failed_cache, previous_durations);
            }
        }
        return (partitions, benchmarks);
    }

    let unmeasured_weight = estimate_unmeasured_weight(&test_infos);
    if !last_failed_cache.is_empty() {
        for test in &mut test_infos {
            if test.duration.is_none()
                && is_cached_failure(test, last_failed_cache, &failed_function_roots)
            {
                // Only zero durations go unrecorded, so this failed before it ran.
                test.duration = Some(Duration::ZERO);
            }
        }
    }
    let test_weight = |test: &TestInfo| {
        if test.identity.excluded {
            return 0;
        }
        test.duration.map_or(unmeasured_weight, |duration| {
            duration_weight(duration, test.measured_cases)
        })
    };
    let excluded_tests = test_infos
        .iter()
        .filter(|test| test.identity.excluded)
        .count();
    let runnable_tests = test_infos.len() - excluded_tests;
    let mut module_groups: Vec<ModuleGroup> = Vec::new();
    let mut module_indices: HashMap<Arc<str>, usize> = HashMap::new();
    for test_info in test_infos {
        let weight = test_weight(&test_info);
        // Sorted cases of one function are adjacent, so most need no lookup.
        if let Some(group) = module_groups.last_mut()
            && Arc::ptr_eq(&group.module_name, &test_info.identity.module_name)
        {
            group.add_test(test_info, weight);
        } else if let Some(&index) = module_indices.get(&test_info.identity.module_name) {
            module_groups[index].add_test(test_info, weight);
        } else {
            module_indices.insert(
                Arc::clone(&test_info.identity.module_name),
                module_groups.len(),
            );
            module_groups.push(ModuleGroup::new(test_info, weight));
        }
    }

    let num_workers = if excluded_tests == 0 {
        num_workers
    } else {
        num_workers.min(runnable_tests.max(module_groups.len()).max(1))
    };

    let total_weight: u128 = module_groups.iter().map(ModuleGroup::weight).sum();
    let target_partition_weight = total_weight / num_workers.max(1) as u128;
    let split_threshold = target_partition_weight / 2;
    let (mut small_modules, mut large_modules): (Vec<_>, Vec<_>) =
        module_groups.into_iter().partition(|module| {
            !module.may_run
                || module
                    .tests
                    .first()
                    .is_some_and(|test| test.identity.keep_module)
                || module.weight() < split_threshold
        });

    small_modules.sort_by_key(|module| Reverse(module.weight()));
    let mut partitions: Vec<Partition> = (0..num_workers).map(|_| Partition::new()).collect();

    for module_group in small_modules {
        let min_partition_idx = find_lightest_partition(&partitions);
        if !module_group.may_run {
            // Loading the module is its only cost; count it so these modules spread out.
            partitions[min_partition_idx].weight += 1;
        }
        for test_info in module_group.tests {
            let weight = test_weight(&test_info);
            partitions[min_partition_idx].add_test(test_info, weight);
        }
    }

    for module_group in &mut large_modules {
        module_group
            .tests
            .sort_by_key(|test| Reverse((test_weight(test), test.duration)));
        let mut min_partition_idx = find_lightest_partition(&partitions);
        for test_info in module_group.tests.drain(..) {
            let weight = test_weight(&test_info);
            // Excluded tests sort last and stay with a worker that loads the module.
            if !test_info.identity.excluded {
                min_partition_idx = find_lightest_partition(&partitions);
            }
            partitions[min_partition_idx].add_test(test_info, weight);
        }
    }

    if prioritize_failures {
        for partition in &mut partitions {
            partition.prioritize_failures(last_failed_cache, previous_durations);
        }
    }

    (partitions, benchmarks)
}

/// Suite time another worker must save before starting it pays off.
///
/// With `n` workers a suite takes about `total / n + n * cost`, which is lowest at
/// `sqrt(total / cost)`.
// Receipt: on 14 cores, 49 released test suites ran at 1, 2, 4, 8 and 14 workers.
// Suites with under 50 ms of recorded tests were fastest with one or two workers,
// those with 120-300 ms with four, and those with 440 ms to 1.1 s with eight. A cost
// of 10 ms gives 1-2, 3-5 and 7-10.
pub const WORKER_COST: Duration = Duration::from_millis(10);

/// Returns how many workers, up to `limit`, recorded durations suggest using.
///
/// Returns `limit` when most tests that may run have no recorded duration, and when
/// any is a benchmark, because benchmarks need a worker of their own.
pub fn worthwhile_workers(test_infos: &[TestInfo], limit: usize) -> usize {
    let runnable = || test_infos.iter().filter(|test| !test.identity.excluded);
    let measured = runnable().filter(|test| test.duration.is_some()).count();
    let unmeasured = runnable().count() - measured;
    if measured <= unmeasured || runnable().any(|test| test.identity.benchmark) {
        return limit;
    }

    let recorded: u128 = runnable()
        .filter_map(|test| Some(duration_weight(test.duration?, test.measured_cases)))
        .sum();
    let total = recorded + unmeasured as u128 * estimate_unmeasured_weight(test_infos);

    // `n` workers beat `n + 1` until the total reaches `n * (n + 1)` costs.
    (1..limit)
        .find(|&workers| total < (workers * (workers + 1)) as u128 * WORKER_COST.as_micros())
        .unwrap_or(limit)
}

/// Most test functions for which a suite without duration history starts with one worker.
// Receipt: on 14 cores, first runs of 62 released test suites were compared with pytest.
// Starting every worker lost only in suites of up to 104 test functions, and won in all
// 19 with 125 or more.
const SMALL_SUITE_TESTS: usize = 120;

/// Whether the first run of these tests may finish soonest with few workers.
///
/// Suites with benchmarks are excluded because those need a worker of their own.
pub fn may_be_quick(test_infos: &[TestInfo]) -> bool {
    let runnable = || test_infos.iter().filter(|test| !test.identity.excluded);
    let functions: HashSet<_> = runnable().map(|test| Arc::as_ptr(&test.identity)).collect();

    functions.len() <= SMALL_SUITE_TESTS && !runnable().any(|test| test.identity.benchmark)
}

/// Assign shuffled tests by stable identity-derived worker index.
pub(super) fn partition_shuffled_tests(
    test_infos: Vec<TestInfo>,
    num_workers: usize,
    seed: u64,
) -> Vec<Partition> {
    let mut partitions: Vec<Partition> = (0..num_workers).map(|_| Partition::new()).collect();
    if partitions.is_empty() {
        return partitions;
    }

    for test_info in test_infos {
        let key = if test_info.identity.keep_module {
            seeded_order_key(seed, &test_info.identity.module_name)
        } else {
            seeded_order_key(seed, &test_info.qualified_name())
        };
        let partition_index = seeded_partition_index(key, partitions.len());
        partitions[partition_index].add_test(test_info, 1);
    }
    partitions
}

/// Worker time each test costs outside its recorded duration, in microseconds.
// Receipt: on 14 cores, 253,352 parametrized tests with empty bodies cost about
// 14 µs of worker CPU time each with one worker, and 24 µs each with 14.
const TEST_OVERHEAD_MICROS: u128 = 25;

/// Converts a recorded duration to a scheduling weight in microseconds.
///
/// Recorded durations omit naming, isolation, and reporting. Without that
/// overhead, workers holding many trivial tests would finish long after workers
/// holding a few slow ones.
fn duration_weight(duration: Duration, cases: usize) -> u128 {
    duration.as_micros() + cases as u128 * TEST_OVERHEAD_MICROS
}

fn estimate_unmeasured_weight(tests: &[TestInfo]) -> u128 {
    let (total, count) = tests
        .iter()
        .filter_map(|test| Some((test.duration?, test.measured_cases)))
        .fold((0u128, 0u128), |(total, count), (duration, cases)| {
            (
                total + duration_weight(duration, cases),
                count + cases as u128,
            )
        });
    total.checked_div(count).unwrap_or(1)
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "the remainder is below a worker count that already fits usize"
)]
fn seeded_partition_index(key: u64, num_workers: usize) -> usize {
    (key % num_workers as u64) as usize
}

fn find_lightest_partition(partitions: &[Partition]) -> usize {
    partitions
        .iter()
        .enumerate()
        .min_by_key(|(_, partition)| partition.weight())
        .map_or(0, |(index, _)| index)
}

/// Matches exact cases and legacy function keys, including runtime-expanded
/// failures for functions whose case count is opaque to the controller. The
/// borrowed function index is built only when exact and function keys miss.
fn is_cached_failure<'a>(
    test: &TestInfo,
    last_failed: &'a HashSet<TestCacheKey>,
    failed_function_roots: &OnceCell<HashSet<(&'a str, Option<usize>)>>,
) -> bool {
    last_failed.contains(test.qualified_name().as_str())
        || last_failed.contains(test.identity.function_root.as_ref())
        || failed_function_roots
            .get_or_init(|| {
                last_failed
                    .iter()
                    .flat_map(|key| {
                        let function = key.test_function_name();
                        [
                            Some((function, None)),
                            key.fixture_case_group()
                                .map(|group| (function, Some(group))),
                        ]
                        .into_iter()
                        .flatten()
                    })
                    .collect()
            })
            .contains(&(test.identity.function_root.as_ref(), test.case_index))
}
