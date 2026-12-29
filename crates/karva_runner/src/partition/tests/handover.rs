use std::collections::{BTreeSet, HashSet};

use karva_python_semantic::{TestCacheKey, TestDurations};
use rstest::rstest;

use super::super::{CompletedTestIndex, Partition, TestOrdering};
use super::helpers::test_info;

fn partition(tests: usize) -> Partition {
    let mut partition = Partition::new();
    for index in 0..tests {
        partition.add_test(test_info(&format!("test_module::test_{index}")), 1);
    }
    partition
}

fn completed(tests: usize) -> HashSet<TestCacheKey> {
    (0..tests)
        .map(|index| TestCacheKey::function_name(&format!("test_module::test_{index}")))
        .collect()
}

fn shares(
    partition: &Partition,
    completed: &HashSet<TestCacheKey>,
    workers: usize,
) -> Vec<Vec<usize>> {
    let completed = CompletedTestIndex::new(completed);
    partition.shares_for_new_workers(
        &partition.unfinished(&completed),
        &completed,
        workers,
        &TestDurations::default(),
        TestOrdering::Stable,
    )
}

#[test]
fn unfinished_tests_are_divided_evenly() {
    let shares = shares(&partition(14), &completed(2), 4);

    assert_eq!(shares.iter().map(Vec::len).collect::<Vec<_>>(), [3, 3, 3]);

    let positions: BTreeSet<_> = shares.concat().into_iter().collect();
    assert_eq!(positions.len(), 9);
    assert!(positions.iter().all(|position| (2..14).contains(position)));
}

#[test]
fn busy_worker_keeps_nothing_when_others_can_take_everything() {
    let shares = shares(&partition(4), &completed(1), 4);

    assert_eq!(shares.iter().map(Vec::len).collect::<Vec<_>>(), [1, 1, 1]);
}

/// Every test stays with exactly one worker, whatever the first one had started.
#[rstest]
fn only_released_tests_move(#[values(0, 1, 5, 9)] refused: usize) {
    let mut partition = partition(12);
    let shares = shares(&partition, &HashSet::new(), 4);
    let released = &shares.concat()[refused..];

    let moved = partition.hand_over(&shares, released);

    assert_eq!(
        moved.iter().map(Partition::test_count).sum::<usize>(),
        released.len()
    );
    assert!(moved.iter().all(|partition| !partition.is_empty()));

    let mut tests: Vec<_> = moved
        .iter()
        .chain([&partition])
        .flat_map(Partition::test_paths)
        .collect();
    tests.sort();
    tests.dedup();
    assert_eq!(tests.len(), 12);
    assert_eq!(partition.test_count(), 12 - released.len());
}
