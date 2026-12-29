//! Worker assignment state and crash-recovery filtering.

mod balancing;
mod collection;
mod handover;
mod ordering;
mod pruning;
mod recovery;

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

#[cfg(test)]
use balancing::partition_shuffled_tests;
pub use balancing::{WORKER_COST, may_be_quick, partition_tests, select_tests, worthwhile_workers};
use collection::{TestIdentity, TestInfo};
use karva_ipc::{FunctionSelector, TestSelectors};
use karva_python_semantic::{TestCacheKey, TestDurations};
#[cfg(test)]
use ordering::order_tests_for_partitioning;
pub use pruning::{StaticFilter, prune_excluded_modules};
pub use recovery::{CompletedTestIndex, UnattributedCrashRecovery};

/// Ordering strategy for partition inputs.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum TestOrdering {
    /// Randomize unmeasured tests to avoid sticky first-run imbalance.
    RandomizeUnmeasured,

    /// Randomize every selected test reproducibly and ignore duration history.
    SeededShuffle(u64),

    /// Use qualified-name ordering for deterministic benchmark inputs.
    Stable,
}

/// Worker assignment produced by module-aware load balancing.
#[derive(Debug, Clone)]
pub struct Partition {
    /// Compact test identities paired with stable crash-recovery indices.
    tests: Vec<ScheduledTest>,

    /// Runtime-expanded cases a replacement worker must not execute again.
    resume_skip: Vec<TestCacheKey>,

    /// Next attempt numbers for cases retried after terminating their interpreter.
    resume_attempts: Vec<(TestCacheKey, u32)>,

    /// Cumulative scheduling weight, in microseconds for duration-based balancing.
    weight: u128,

    /// Completed cases in this assignment when its recovery worker was spawned.
    unattributed_retry_baseline: Option<usize>,
}

/// One scheduled test identity retained while its worker generation runs.
#[derive(Debug, Clone)]
struct ScheduledTest {
    /// Function identity shared by every case collected from one test function.
    identity: Arc<TestIdentity>,

    /// Stable expansion index for a statically countable parameter case.
    case_index: Option<usize>,
}

impl ScheduledTest {
    /// Materializes the recovery key only on an exceptional worker-crash path.
    fn cache_key(&self) -> TestCacheKey {
        self.case_index.map_or_else(
            || TestCacheKey::function_name(&self.identity.function_root),
            |index| TestCacheKey::parameter_case_name(&self.identity.function_root, index),
        )
    }
}

impl Partition {
    fn new() -> Self {
        Self {
            tests: Vec::new(),
            resume_skip: Vec::new(),
            resume_attempts: Vec::new(),
            weight: 0,
            unattributed_retry_baseline: None,
        }
    }

    fn add_test(&mut self, test: TestInfo, test_weight: u128) {
        self.tests.push(ScheduledTest {
            identity: test.identity,
            case_index: test.case_index,
        });
        self.weight += test_weight;
    }

    fn weight(&self) -> u128 {
        self.weight
    }

    /// Returns worker IPC selectors in execution order.
    #[cfg(test)]
    fn test_paths(&self) -> impl ExactSizeIterator<Item = String> + '_ {
        self.tests.iter().map(|test| {
            test.case_index.map_or_else(
                || test.identity.selector.to_string(),
                |index| format!("{}[{index}]", test.identity.selector),
            )
        })
    }

    /// Materializes scheduled keys for collector-to-recovery parity tests.
    #[cfg(test)]
    fn cache_keys(&self) -> impl Iterator<Item = TestCacheKey> + '_ {
        self.tests.iter().map(ScheduledTest::cache_key)
    }

    /// Materializes worker selectors for the outbound IPC handshake.
    pub(super) fn worker_test_selectors(&self) -> TestSelectors {
        let mut selectors = TestSelectors::default();
        let mut positions = HashMap::new();
        for test in &self.tests {
            // Cases of one function share its identity, which is cheaper to hash
            // than the selector.
            let position = *positions
                .entry(Arc::as_ptr(&test.identity))
                .or_insert_with(|| {
                    selectors.add_function(FunctionSelector {
                        selector: Arc::clone(&test.identity.selector),
                        counted_cases: test.identity.counted_cases,
                    })
                });
            selectors.push(position, test.case_index);
        }
        selectors
    }

    /// Number of selectors assigned to this worker generation.
    pub(super) fn test_count(&self) -> usize {
        self.tests.len()
    }

    /// Whether this assignment contains a cached failure eligible for priority scheduling.
    pub(super) fn has_cached_failure(&self, last_failed: &HashSet<TestCacheKey>) -> bool {
        let groups = failed_fixture_groups(last_failed);
        self.tests
            .iter()
            .any(|test| is_scheduled_failure(test, last_failed, &groups))
    }

    /// Whether this assignment has any worker selectors.
    pub(super) fn is_empty(&self) -> bool {
        self.tests.is_empty()
    }

    /// Puts cached failures first, shortest measured failure first, then other
    /// tests longest first. Unmeasured tests lead each group.
    /// Equal keys retain assignment order; cache lookups run once per test.
    fn prioritize_failures(
        &mut self,
        last_failed: &HashSet<TestCacheKey>,
        previous_durations: &TestDurations,
    ) {
        let groups = failed_fixture_groups(last_failed);
        self.tests.sort_by_cached_key(|test| {
            let failed = is_scheduled_failure(test, last_failed, &groups);
            let duration = scheduled_duration(test, previous_durations);
            if failed {
                (Reverse(failed), duration, None)
            } else {
                (Reverse(failed), None, duration.map(Reverse))
            }
        });
    }

    /// Returns function identities represented by this assignment.
    pub(super) fn function_roots(&self) -> impl Iterator<Item = &str> {
        self.tests
            .iter()
            .map(|test| test.identity.function_root.as_ref())
    }

    /// Attempts forwarded to replacement worker generations.
    pub(super) fn resume_attempts(&self) -> &[(TestCacheKey, u32)] {
        &self.resume_attempts
    }

    /// Runtime-expanded cases already handled by an earlier worker generation.
    pub(super) fn resume_skip(&self) -> &[TestCacheKey] {
        &self.resume_skip
    }
}

fn failed_fixture_groups(last_failed: &HashSet<TestCacheKey>) -> HashSet<(&str, usize)> {
    last_failed
        .iter()
        .filter_map(|key| Some((key.test_function_name(), key.fixture_case_group()?)))
        .collect()
}

fn is_scheduled_failure(
    test: &ScheduledTest,
    last_failed: &HashSet<TestCacheKey>,
    groups: &HashSet<(&str, usize)>,
) -> bool {
    let key = test.cache_key();
    last_failed.contains(&key)
        || last_failed.contains(&TestCacheKey::function_name(key.test_function_name()))
        || test
            .case_index
            .is_some_and(|case| groups.contains(&(key.test_function_name(), case)))
}

fn scheduled_duration(
    test: &ScheduledTest,
    previous_durations: &TestDurations,
) -> Option<Duration> {
    let durations = previous_durations.function(&test.identity.function_root)?;
    test.case_index
        .and_then(|index| durations.case(index))
        .or_else(|| durations.whole())
}

/// Counts controller scheduling units, expanding only statically countable cases.
pub fn scheduled_test_count(package: &karva_collector::CollectedPackage) -> usize {
    let direct = package
        .modules
        .values()
        .map(|module| {
            module
                .test_function_defs
                .iter()
                .enumerate()
                .map(|(index, test)| {
                    module.selected_cases(index).map_or_else(
                        || module.count_parametrize_cases(test).unwrap_or(1).max(1),
                        <[usize]>::len,
                    )
                })
                .fold(module.doctests.len(), usize::saturating_add)
        })
        .fold(0usize, usize::saturating_add);
    package
        .packages
        .values()
        .map(scheduled_test_count)
        .fold(direct, usize::saturating_add)
}

#[cfg(test)]
mod tests;
