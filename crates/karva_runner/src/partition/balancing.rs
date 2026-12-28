//! Module-aware worker load balancing.

use std::cell::OnceCell;
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use karva_cli::PartitionSelection;
use karva_metadata::filter::FiltersetSet;
use karva_python_semantic::TestCacheKey;

use super::collection::{TestInfo, collect_test_paths_recursive};
use super::ordering::{order_tests_for_partitioning, seeded_order_key};
use super::{Partition, TestOrdering};
use crate::orchestration::{FailurePriority, LastFailedSelection};

/// Tests sharing one module import, weighted as a unit before large groups split.
#[derive(Debug)]
struct ModuleGroup {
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
    previous_durations: &HashMap<TestCacheKey, Duration>,
    last_failed_cache: &HashSet<TestCacheKey>,
    last_failed: LastFailedSelection,
    partition_selection: Option<PartitionSelection>,
    filter: &FiltersetSet,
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
        test_infos.sort_by(|a, b| a.qualified_name.cmp(&b.qualified_name));
        let mut position = 0usize;
        test_infos.retain(|info| {
            let keep = selection.contains_test(position, &info.qualified_name);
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
/// Measured tests weigh their duration in microseconds and unmeasured tests the
/// mean of the selected measured tests, both at least one so every test counts.
/// Tests the filter excludes weigh nothing because workers only skip them.
///
/// When a filter excludes tests, unseeded runs use no more workers than there
/// are tests that may run or modules that must load.
///
/// With `defer_benchmarks`, the second partition contains selected benchmark
/// modules for serial execution; their durations do not affect ordinary balancing.
pub fn partition_tests(
    mut test_infos: Vec<TestInfo>,
    num_workers: usize,
    previous_durations: &HashMap<TestCacheKey, Duration>,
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
                let weight = test.duration.map_or(1, duration_weight);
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
    let test_weight = |test: &TestInfo| {
        if test.identity.excluded {
            return 0;
        }
        test.duration.map_or(unmeasured_weight, duration_weight)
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
        if let Some(&index) = module_indices.get(&test_info.identity.module_name) {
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
    let (mut small_modules, mut large_modules): (Vec<_>, Vec<_>) = module_groups
        .into_iter()
        .partition(|module| !module.may_run || module.weight() < split_threshold);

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
        let key = seeded_order_key(seed, &test_info.qualified_name);
        let partition_index = seeded_partition_index(key, partitions.len());
        partitions[partition_index].add_test(test_info, 1);
    }
    partitions
}

/// Converts a recorded duration to a scheduling weight in microseconds.
///
/// The one-microsecond minimum keeps sub-microsecond tests from weighing
/// nothing, which would pile them all onto the first worker. Recorded durations
/// omit module imports, failure diagnostics, and reporting, so no test is free.
fn duration_weight(duration: Duration) -> u128 {
    duration.as_micros().max(1)
}

fn estimate_unmeasured_weight(tests: &[TestInfo]) -> u128 {
    let (total, count) = tests
        .iter()
        .filter_map(|test| test.duration)
        .fold((0u128, 0u128), |(total, count), duration| {
            (total + duration_weight(duration), count + 1)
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
    last_failed.contains(test.qualified_name.as_str())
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
