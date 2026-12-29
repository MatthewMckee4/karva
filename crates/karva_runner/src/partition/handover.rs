//! Moving unstarted tests from a running worker to new ones.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use karva_python_semantic::TestDurations;

use super::collection::TestInfo;
use super::recovery::CompletedTestIndex;
use super::{Partition, ScheduledTest, TestOrdering, partition_tests, scheduled_duration};
use crate::orchestration::FailurePriority;

impl Partition {
    /// Lists the positions of tests that have not reported any result.
    pub fn unfinished(&self, completed: &CompletedTestIndex<'_>) -> Vec<usize> {
        self.tests
            .iter()
            .enumerate()
            .filter(|(_, test)| !completed.has_result(test))
            .map(|(position, _)| position)
            .collect()
    }

    /// Divides `unfinished` tests between this worker and `workers - 1` new ones.
    ///
    /// Returns one list of positions for each new worker, leaving out this worker's
    /// own share. That share is empty when there are fewer tests than workers, because
    /// this one is still busy. Otherwise it is the one with the most tests from modules
    /// that this worker has started to run.
    pub fn shares_for_new_workers(
        &self,
        unfinished: &[usize],
        completed: &CompletedTestIndex<'_>,
        workers: usize,
        previous_durations: &TestDurations,
        ordering: TestOrdering,
    ) -> Vec<Vec<usize>> {
        let mut positions: HashMap<_, Vec<usize>> = HashMap::new();
        let mut tests = Vec::with_capacity(unfinished.len());
        for &position in unfinished {
            let test = &self.tests[position];
            positions
                .entry(schedule_key(test))
                .or_default()
                .push(position);
            tests.push(TestInfo {
                identity: Arc::clone(&test.identity),
                duration: scheduled_duration(test, previous_durations),
                case_index: test.case_index,
                measured_cases: 1,
            });
        }
        let (partitions, _) = partition_tests(
            tests,
            workers,
            previous_durations,
            &HashSet::new(),
            FailurePriority::Normal,
            ordering,
            false,
        );

        let started_modules: HashSet<_> = self
            .tests
            .iter()
            .filter(|test| completed.has_result(test))
            .map(|test| &test.identity.module_name)
            .collect();
        let own_share = partitions
            .iter()
            .enumerate()
            .max_by_key(|(_, partition)| {
                let started = partition
                    .tests
                    .iter()
                    .filter(|test| started_modules.contains(&test.identity.module_name));
                (
                    // A worker with nothing more to do can at least finish its test.
                    partition.is_empty(),
                    started.count(),
                )
            })
            .map(|(index, _)| index);

        partitions
            .iter()
            .enumerate()
            .filter(|(index, partition)| Some(*index) != own_share && !partition.is_empty())
            .map(|(_, partition)| {
                partition
                    .tests
                    .iter()
                    .filter_map(|test| positions.get_mut(&schedule_key(test))?.pop())
                    .collect()
            })
            .collect()
    }

    /// Splits this assignment into the tests at `released` positions, grouped as in
    /// `shares`, and leaves the rest here.
    pub fn hand_over(&mut self, shares: &[Vec<usize>], released: &[usize]) -> Vec<Self> {
        let released: HashSet<_> = released.iter().copied().collect();
        let partitions = shares
            .iter()
            .map(|share| Self {
                tests: share
                    .iter()
                    .filter(|position| released.contains(position))
                    .filter_map(|&position| self.tests.get(position).cloned())
                    .collect(),
                resume_skip: self.resume_skip.clone(),
                resume_attempts: self.resume_attempts.clone(),
                weight: 0,
                unattributed_retry_baseline: None,
            })
            .filter(|partition| !partition.is_empty())
            .collect();
        let mut position = 0;
        self.tests.retain(|_| {
            let keep = !released.contains(&position);
            position += 1;
            keep
        });
        partitions
    }
}

/// Identifies one scheduled test without building its name.
fn schedule_key(test: &ScheduledTest) -> (*const super::TestIdentity, Option<usize>) {
    (Arc::as_ptr(&test.identity), test.case_index)
}
