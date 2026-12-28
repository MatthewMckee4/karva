use std::collections::HashSet;
use std::time::Duration;

use karva_python_semantic::{TestCacheKey, TestDurations};
use rstest::rstest;

use super::super::collection::{TestInfo, name_ordered_cases};
use super::super::{Partition, TestOrdering, order_tests_for_partitioning};
use super::helpers::{test_info, test_info_with_duration};

#[test]
fn deterministic_partitioning_sorts_by_qualified_name() {
    let mut tests = vec![
        test_info("test_module::test_c"),
        test_info("test_module::test_a"),
        test_info("test_module::test_b"),
    ];

    order_tests_for_partitioning(&mut tests, TestOrdering::Stable);

    let ordered_names: Vec<_> = tests.iter().map(TestInfo::qualified_name).collect();
    assert_eq!(
        ordered_names,
        [
            "test_module::test_a",
            "test_module::test_b",
            "test_module::test_c"
        ]
    );
}

#[test]
fn duration_backed_partitioning_starts_from_qualified_name_order() {
    let duration = Some(std::time::Duration::from_millis(1));
    let mut tests = vec![
        test_info_with_duration("test_module::test_c", duration),
        test_info_with_duration("test_module::test_a", duration),
        test_info_with_duration("test_module::test_b", duration),
    ];

    order_tests_for_partitioning(&mut tests, TestOrdering::RandomizeUnmeasured);

    let ordered_names: Vec<_> = tests.iter().map(TestInfo::qualified_name).collect();
    assert_eq!(
        ordered_names,
        [
            "test_module::test_a",
            "test_module::test_b",
            "test_module::test_c"
        ]
    );
}

#[test]
fn seeded_ordering_is_reproducible() {
    let tests = vec![
        test_info("test_module::test_d"),
        test_info("test_module::test_a"),
        test_info("test_module::test_c"),
        test_info("test_module::test_b"),
    ];
    let mut first = tests.clone();
    let mut repeated = tests.clone();
    let mut different_seed = tests;

    order_tests_for_partitioning(&mut first, TestOrdering::SeededShuffle(170_938));
    order_tests_for_partitioning(&mut repeated, TestOrdering::SeededShuffle(170_938));
    order_tests_for_partitioning(&mut different_seed, TestOrdering::SeededShuffle(170_939));

    let names = |tests: &[TestInfo]| {
        tests
            .iter()
            .map(TestInfo::qualified_name)
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&first), names(&repeated));
    assert_ne!(names(&first), names(&different_seed));
}

#[test]
fn seeded_partitioning_reproduces_worker_assignment_and_order() {
    let mut tests = vec![
        test_info("test_module::test_f"),
        test_info("test_module::test_a"),
        test_info("test_module::test_e"),
        test_info("test_module::test_b"),
        test_info("test_module::test_d"),
        test_info("test_module::test_c"),
    ];
    order_tests_for_partitioning(&mut tests, TestOrdering::SeededShuffle(170_938));

    let first = super::super::partition_shuffled_tests(tests.clone(), 2, 170_938);
    let repeated = super::super::partition_shuffled_tests(tests, 2, 170_938);

    assert!(first[0].test_paths().eq(repeated[0].test_paths()));
    assert!(first[1].test_paths().eq(repeated[1].test_paths()));
    assert_eq!(first.iter().map(Partition::test_count).sum::<usize>(), 6);
}

#[test]
fn failed_first_runs_short_failures_first_and_preserves_other_priorities() {
    let mut partition = Partition::new();
    for name in [
        "test_module::test_pass_tie_b",
        "test_module::test_pass_slow",
        "test_module::test_fail_slow",
        "test_module::test_fail_fast",
        "test_module::test_fail_tie",
        "test_module::test_pass_unknown",
        "test_module::test_fail_unknown",
        "test_module::test_pass_tie_a",
    ] {
        partition.add_test(test_info(name), 1);
    }
    let failed = HashSet::from([
        TestCacheKey::function_name("test_module::test_fail_fast"),
        TestCacheKey::function_name("test_module::test_fail_slow"),
        TestCacheKey::function_name("test_module::test_fail_tie"),
        TestCacheKey::function_name("test_module::test_fail_unknown"),
    ]);
    let durations = TestDurations::from([
        (
            TestCacheKey::function_name("test_module::test_fail_slow"),
            Duration::from_millis(40),
        ),
        (
            TestCacheKey::function_name("test_module::test_fail_tie"),
            Duration::from_millis(1),
        ),
        (
            TestCacheKey::function_name("test_module::test_pass_slow"),
            Duration::from_millis(30),
        ),
        (
            TestCacheKey::function_name("test_module::test_pass_tie_a"),
            Duration::from_millis(20),
        ),
        (
            TestCacheKey::function_name("test_module::test_pass_tie_b"),
            Duration::from_millis(20),
        ),
        (
            TestCacheKey::function_name("test_module::test_fail_fast"),
            Duration::from_millis(1),
        ),
    ]);

    partition.prioritize_failures(&failed, &durations);

    assert_eq!(
        partition.test_paths().collect::<Vec<_>>(),
        [
            "test_module::test_fail_unknown",
            "test_module::test_fail_fast",
            "test_module::test_fail_tie",
            "test_module::test_fail_slow",
            "test_module::test_pass_unknown",
            "test_module::test_pass_slow",
            "test_module::test_pass_tie_b",
            "test_module::test_pass_tie_a",
        ]
    );
}

#[rstest]
fn cases_are_listed_in_name_order(#[values(0, 1, 2, 9, 10, 11, 100, 101, 1_234)] count: usize) {
    let mut expected = (0..count).collect::<Vec<_>>();
    expected.sort_by_key(|index| format!("[{index}]"));

    assert_eq!(name_ordered_cases(count), expected);
}

/// Case order decides scheduling ties, so it must match the qualified names.
#[test]
fn name_order_matches_qualified_names() {
    let names = [
        "test_module::test_a",
        "test_module::test_a[0]",
        "test_module::test_a[1]",
        "test_module::test_a[2]",
        "test_module::test_a[10]",
        "test_module::test_a[12]",
        "test_module::test_a[100]",
        "test_module::test_a[119]",
        "test_module::test_ab",
        "test_module::test_ab[1]",
        "test_module::test_b[3]",
    ];

    for a in names {
        for b in names {
            assert_eq!(
                test_info(a).name_order(&test_info(b)),
                a.cmp(b),
                "`{a}` compared with `{b}`"
            );
        }
    }
}
