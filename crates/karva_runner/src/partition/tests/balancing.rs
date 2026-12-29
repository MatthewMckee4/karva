use std::collections::HashSet;
use std::time::Duration;

use indoc::indoc;
use rstest::rstest;

use karva_python_semantic::{TestCacheKey, TestDurations};

use super::super::{Partition, TestOrdering, scheduled_test_count, worthwhile_workers};
use super::helpers::{
    collected_package, collected_package_with_files, partition_collected_tests,
    test_info_with_duration,
};
use crate::orchestration::{FailurePriority, LastFailedSelection};

#[test]
fn stable_partitioning_preserves_module_order_after_grouping() {
    let (_temp_dir, test_paths, package) = collected_package_with_files([
        ("test_c.py", "def test_1(): pass\n"),
        ("test_a.py", "def test_1(): pass\n"),
        ("test_b.py", "def test_1(): pass\n"),
    ]);

    let (partitions, _) = partition_collected_tests(
        &package,
        2,
        &TestDurations::default(),
        &HashSet::new(),
        LastFailedSelection::All,
        FailurePriority::Normal,
        None,
        TestOrdering::Stable,
        false,
    );

    assert_eq!(
        partitions[0].test_paths().collect::<Vec<_>>(),
        [
            format!("{}::test_1", test_paths["test_a.py"]),
            format!("{}::test_1", test_paths["test_c.py"]),
        ]
    );
    assert_eq!(
        partitions[1].test_paths().collect::<Vec<_>>(),
        [format!("{}::test_1", test_paths["test_b.py"])]
    );
}

#[test]
fn partial_duration_history_spreads_unmeasured_modules_across_workers() {
    let (_temp_dir, _test_paths, package) = collected_package_with_files([
        ("test_a.py", "def test_measured(): pass\n"),
        ("test_b.py", "def test_measured(): pass\n"),
        ("test_c.py", "def test_measured(): pass\n"),
        ("test_d.py", "def test_measured(): pass\n"),
        ("test_e.py", "def test_measured(): pass\n"),
        ("test_f.py", "def test_unmeasured(): pass\n"),
        ("test_g.py", "def test_unmeasured(): pass\n"),
        ("test_h.py", "def test_unmeasured(): pass\n"),
        ("test_i.py", "def test_unmeasured(): pass\n"),
        ("test_j.py", "def test_unmeasured(): pass\n"),
    ]);
    let durations = ['a', 'b', 'c', 'd', 'e']
        .into_iter()
        .map(|module| {
            (
                TestCacheKey::function_name(&format!("test_{module}::test_measured")),
                Duration::from_millis(10),
            )
        })
        .collect();

    let (partitions, _) = partition_collected_tests(
        &package,
        2,
        &durations,
        &HashSet::new(),
        LastFailedSelection::All,
        FailurePriority::Normal,
        None,
        TestOrdering::Stable,
        false,
    );

    assert_eq!(
        partitions
            .iter()
            .map(Partition::test_count)
            .collect::<Vec<_>>(),
        [5, 5]
    );
}

#[rstest]
fn sub_microsecond_modules_spread_across_workers(#[values(0, 1, 250, 999)] nanos: u64) {
    let (_temp_dir, _test_paths, package) = collected_package_with_files([
        ("test_a.py", "def test_cheap(): pass\n"),
        ("test_b.py", "def test_cheap(): pass\n"),
        ("test_c.py", "def test_cheap(): pass\n"),
        ("test_d.py", "def test_cheap(): pass\n"),
        ("test_e.py", "def test_cheap(): pass\n"),
        ("test_f.py", "def test_cheap(): pass\n"),
    ]);
    let durations = ['a', 'b', 'c', 'd', 'e', 'f']
        .into_iter()
        .map(|module| {
            (
                TestCacheKey::function_name(&format!("test_{module}::test_cheap")),
                Duration::from_nanos(nanos),
            )
        })
        .collect();

    let (partitions, _) = partition_collected_tests(
        &package,
        3,
        &durations,
        &HashSet::new(),
        LastFailedSelection::All,
        FailurePriority::Normal,
        None,
        TestOrdering::Stable,
        false,
    );

    assert_eq!(
        partitions
            .iter()
            .map(Partition::test_count)
            .collect::<Vec<_>>(),
        [2, 2, 2]
    );
}

#[test]
fn sub_microsecond_modules_spread_alongside_a_heavy_module() {
    let (_temp_dir, _test_paths, package) = collected_package_with_files([
        ("test_a.py", "def test_cheap(): pass\n"),
        ("test_b.py", "def test_cheap(): pass\n"),
        ("test_c.py", "def test_cheap(): pass\n"),
        ("test_d.py", "def test_cheap(): pass\n"),
        ("test_e.py", "def test_cheap(): pass\n"),
        ("test_heavy.py", "def test_heavy(): pass\n"),
    ]);
    let mut durations: TestDurations = ['a', 'b', 'c', 'd', 'e']
        .into_iter()
        .map(|module| {
            (
                TestCacheKey::function_name(&format!("test_{module}::test_cheap")),
                Duration::from_nanos(250),
            )
        })
        .collect();
    durations.insert(
        &TestCacheKey::function_name("test_heavy::test_heavy"),
        Duration::from_millis(10),
    );

    let (partitions, _) = partition_collected_tests(
        &package,
        3,
        &durations,
        &HashSet::new(),
        LastFailedSelection::All,
        FailurePriority::Normal,
        None,
        TestOrdering::Stable,
        false,
    );

    assert_eq!(
        partitions
            .iter()
            .map(Partition::test_count)
            .collect::<Vec<_>>(),
        [2, 2, 2]
    );
}

#[test]
fn literal_parametrize_cases_split_across_workers() {
    let (_temp_dir, _test_path, package) = collected_package(indoc! {r"
        import karva

        @karva.tags.parametrize('value', [0, 1, 2, 3, 4, 5])
        def test_value(value): pass
    "});

    let (partitions, _) = partition_collected_tests(
        &package,
        2,
        &TestDurations::default(),
        &HashSet::new(),
        LastFailedSelection::All,
        FailurePriority::Normal,
        None,
        TestOrdering::Stable,
        false,
    );

    assert_eq!(scheduled_test_count(&package), 6);
    assert!(partitions.iter().all(|partition| !partition.is_empty()));
    assert_eq!(
        partitions.iter().map(Partition::test_count).sum::<usize>(),
        6
    );
    let mut cache_keys = partitions
        .iter()
        .flat_map(Partition::cache_keys)
        .collect::<Vec<_>>();
    cache_keys.sort();
    assert_eq!(
        cache_keys,
        (0..6)
            .map(|index| TestCacheKey::function_name(&format!("test_sample::test_value[{index}]")))
            .collect::<Vec<_>>()
    );
}

#[test]
fn pytest_marks_do_not_prevent_literal_cases_from_splitting() {
    let (_temp_dir, test_path, package) = collected_package(indoc! {r"
        import pytest

        @pytest.mark.parametrize('value', [1, 2, 3, 4])
        @pytest.mark.skipif(False, reason='example')
        @pytest.mark.dev_server
        def test_value(value): pass
    "});

    let (partitions, _) = partition_collected_tests(
        &package,
        2,
        &TestDurations::default(),
        &HashSet::new(),
        LastFailedSelection::All,
        FailurePriority::Normal,
        None,
        TestOrdering::Stable,
        false,
    );

    let mut selectors: Vec<_> = partitions.iter().flat_map(Partition::test_paths).collect();
    selectors.sort();
    assert!(partitions.iter().all(|partition| !partition.is_empty()));
    assert_eq!(
        selectors,
        [
            format!("{test_path}::test_value[0]"),
            format!("{test_path}::test_value[1]"),
            format!("{test_path}::test_value[2]"),
            format!("{test_path}::test_value[3]"),
        ]
    );
}

#[test]
fn failed_first_places_cached_parametrize_case_first() {
    let (_temp_dir, test_path, package) = collected_package(indoc! {r"
        import karva

        @karva.tags.parametrize('value', [0, 1, 2])
        def test_value(value): pass
    "});
    let failed = HashSet::from([TestCacheKey::function_name("test_sample::test_value[1]")]);

    let (partitions, _) = partition_collected_tests(
        &package,
        1,
        &TestDurations::default(),
        &failed,
        LastFailedSelection::All,
        FailurePriority::FailedFirst,
        None,
        TestOrdering::Stable,
        false,
    );

    assert_eq!(
        partitions[0].test_paths().collect::<Vec<_>>(),
        [
            format!("{test_path}::test_value[1]"),
            format!("{test_path}::test_value[0]"),
            format!("{test_path}::test_value[2]"),
        ]
    );
}

#[test]
fn dynamic_parametrize_cases_remain_one_unit() {
    let (_temp_dir, test_path, package) = collected_package(indoc! {r"
        import karva

        @karva.tags.parametrize('value', range(6))
        def test_value(value): pass
    "});

    let (partitions, _) = partition_collected_tests(
        &package,
        2,
        &TestDurations::default(),
        &HashSet::new(),
        LastFailedSelection::All,
        FailurePriority::Normal,
        None,
        TestOrdering::Stable,
        false,
    );

    assert_eq!(scheduled_test_count(&package), 1);
    assert_eq!(
        partitions
            .iter()
            .flat_map(Partition::test_paths)
            .collect::<Vec<_>>(),
        [format!("{test_path}::test_value")]
    );
}

#[test]
fn last_failed_case_selects_opaque_dynamic_parameter_function() {
    let (_temp_dir, test_path, package) = collected_package(indoc! {r"
        import karva

        @karva.tags.parametrize('value', range(6))
        def test_value(value): pass
    "});
    let last_failed = HashSet::from([TestCacheKey::function_name("test_sample::test_value[2]")]);

    let (partitions, _) = partition_collected_tests(
        &package,
        1,
        &TestDurations::default(),
        &last_failed,
        LastFailedSelection::LastFailed,
        FailurePriority::Normal,
        None,
        TestOrdering::Stable,
        false,
    );

    assert_eq!(
        partitions
            .iter()
            .flat_map(Partition::test_paths)
            .collect::<Vec<_>>(),
        [format!("{test_path}::test_value")]
    );
}

#[test]
fn one_literal_parametrize_case_uses_indexed_selector_and_legacy_duration() {
    let (_temp_dir, test_path, package) = collected_package(indoc! {r"
        import karva

        @karva.tags.parametrize('value', [1])
        def test_value(value): pass
    "});
    let durations = TestDurations::from([(
        TestCacheKey::function_name("test_sample::test_value"),
        Duration::from_millis(10),
    )]);

    let (partitions, _) = partition_collected_tests(
        &package,
        1,
        &durations,
        &HashSet::new(),
        LastFailedSelection::All,
        FailurePriority::Normal,
        None,
        TestOrdering::Stable,
        false,
    );

    assert_eq!(
        partitions[0].test_paths().collect::<Vec<_>>(),
        [format!("{test_path}::test_value[0]")]
    );
    assert_eq!(partitions[0].weight(), 10_025);
}

#[test]
fn literal_parametrize_cases_share_legacy_function_duration() {
    let (_temp_dir, _test_path, package) = collected_package(indoc! {r"
        import karva

        @karva.tags.parametrize('value', [0, 1, 2, 3, 4, 5])
        def test_value(value): pass
    "});
    let durations = TestDurations::from([(
        TestCacheKey::function_name("test_sample::test_value"),
        Duration::from_millis(60),
    )]);

    let (partitions, _) = partition_collected_tests(
        &package,
        2,
        &durations,
        &HashSet::new(),
        LastFailedSelection::All,
        FailurePriority::Normal,
        None,
        TestOrdering::Stable,
        false,
    );

    assert_eq!(
        partitions.iter().map(Partition::weight).sum::<u128>(),
        60_150
    );
}

#[test]
fn failed_first_prioritizes_cached_failures_without_filtering_tests() {
    let (_temp_dir, test_path, package) = collected_package(indoc! {r"
        def test_a(): pass
        def test_b(): pass
        def test_c(): pass
    "});
    let last_failed = HashSet::from([TestCacheKey::function_name("test_sample::test_b")]);
    let durations = TestDurations::from([
        (
            TestCacheKey::function_name("test_sample::test_a"),
            Duration::from_millis(30),
        ),
        (
            TestCacheKey::function_name("test_sample::test_b"),
            Duration::from_millis(1),
        ),
        (
            TestCacheKey::function_name("test_sample::test_c"),
            Duration::from_millis(20),
        ),
    ]);

    let (partitions, _) = partition_collected_tests(
        &package,
        1,
        &durations,
        &last_failed,
        LastFailedSelection::All,
        FailurePriority::FailedFirst,
        None,
        TestOrdering::Stable,
        false,
    );

    assert_eq!(
        partitions[0].test_paths().collect::<Vec<_>>(),
        [
            format!("{test_path}::test_b"),
            format!("{test_path}::test_a"),
            format!("{test_path}::test_c"),
        ]
    );
}

#[test]
fn last_failed_and_failed_first_select_and_prioritize_together() {
    let (_temp_dir, test_path, package) = collected_package(indoc! {r"
        def test_a(): pass
        def test_b(): pass
        def test_c(): pass
    "});
    let last_failed = HashSet::from([
        TestCacheKey::function_name("test_sample::test_b"),
        TestCacheKey::function_name("test_sample::test_c"),
    ]);

    let (partitions, _) = partition_collected_tests(
        &package,
        1,
        &TestDurations::default(),
        &last_failed,
        LastFailedSelection::LastFailed,
        FailurePriority::FailedFirst,
        None,
        TestOrdering::Stable,
        false,
    );

    assert_eq!(
        partitions[0].test_paths().collect::<Vec<_>>(),
        [
            format!("{test_path}::test_b"),
            format!("{test_path}::test_c"),
        ]
    );
}

#[test]
fn failed_first_keeps_partition_selection_before_priority_ordering() {
    let (_temp_dir, test_path, package) = collected_package(indoc! {r"
        def test_a(): pass
        def test_b(): pass
        def test_c(): pass
        def test_d(): pass
    "});
    let selection = "slice:1/2".parse().expect("valid partition selection");
    let last_failed = HashSet::from([TestCacheKey::function_name("test_sample::test_b")]);

    let (partitions, _) = partition_collected_tests(
        &package,
        1,
        &TestDurations::default(),
        &last_failed,
        LastFailedSelection::All,
        FailurePriority::FailedFirst,
        Some(selection),
        TestOrdering::Stable,
        false,
    );

    assert_eq!(
        partitions[0].test_paths().collect::<Vec<_>>(),
        [
            format!("{test_path}::test_a"),
            format!("{test_path}::test_c")
        ]
    );
}

#[test]
fn failed_first_reorders_across_module_groups() {
    let (_temp_dir, test_paths, package) = collected_package_with_files([
        ("test_pass.py", "def test_pass(): pass\n"),
        ("test_fail.py", "def test_fail(): pass\n"),
    ]);
    let last_failed = HashSet::from([TestCacheKey::function_name("test_fail::test_fail")]);
    let durations = TestDurations::from([
        (
            TestCacheKey::function_name("test_pass::test_pass"),
            Duration::from_micros(1),
        ),
        (
            TestCacheKey::function_name("test_fail::test_fail"),
            Duration::from_millis(10),
        ),
    ]);

    let (partitions, _) = partition_collected_tests(
        &package,
        1,
        &durations,
        &last_failed,
        LastFailedSelection::All,
        FailurePriority::FailedFirst,
        None,
        TestOrdering::Stable,
        false,
    );

    assert_eq!(
        partitions[0].test_paths().collect::<Vec<_>>(),
        [
            format!("{}::test_fail", test_paths["test_fail.py"]),
            format!("{}::test_pass", test_paths["test_pass.py"]),
        ]
    );
}

#[test]
fn exact_case_duration_overrides_legacy_fallback() {
    let (_temp_dir, _test_path, package) = collected_package(indoc! {r"
        import karva

        @karva.tags.parametrize('value', [0, 1, 2])
        def test_value(value): pass
    "});
    let durations = TestDurations::from([
        (
            TestCacheKey::function_name("test_sample::test_value"),
            Duration::from_millis(60),
        ),
        (
            TestCacheKey::parameter_case_name("test_sample::test_value", 1),
            Duration::from_millis(5),
        ),
    ]);

    let (partitions, _) = partition_collected_tests(
        &package,
        1,
        &durations,
        &HashSet::new(),
        LastFailedSelection::All,
        FailurePriority::Normal,
        None,
        TestOrdering::Stable,
        false,
    );

    assert_eq!(partitions[0].weight(), 45_075);
    assert_eq!(
        partitions[0].cache_keys().collect::<Vec<_>>(),
        [0, 2, 1]
            .map(|index| { TestCacheKey::parameter_case_name("test_sample::test_value", index) })
    );
}

#[test]
fn module_marks_keep_function_parametrize_atomic() {
    let (_temp_dir, test_path, package) = collected_package(indoc! {r"
        import karva

        pytestmark = marks

        @karva.tags.parametrize('value', [0, 1, 2])
        def test_value(value): pass
    "});
    let (partitions, _) = partition_collected_tests(
        &package,
        2,
        &TestDurations::default(),
        &HashSet::new(),
        LastFailedSelection::All,
        FailurePriority::Normal,
        None,
        TestOrdering::Stable,
        false,
    );

    assert_eq!(scheduled_test_count(&package), 1);
    assert_eq!(
        partitions
            .iter()
            .flat_map(Partition::test_paths)
            .collect::<Vec<_>>(),
        [format!("{test_path}::test_value")],
    );
}

/// Trivial tests cost worker time that their recorded durations leave out.
#[test]
fn many_trivial_tests_weigh_as_much_as_one_slow_test() {
    let trivial = (0..400)
        .map(|index| format!("def test_{index}(): pass"))
        .collect::<Vec<_>>()
        .join("\n");
    let (_directory, _paths, package) = collected_package_with_files([
        ("test_slow.py", "def test_slow(): pass\n"),
        ("test_trivial.py", &trivial),
    ]);
    let durations = (0..400)
        .map(|index| {
            (
                TestCacheKey::function_name(&format!("test_trivial::test_{index}")),
                Duration::from_nanos(500),
            )
        })
        .chain([(
            TestCacheKey::function_name("test_slow::test_slow"),
            Duration::from_millis(10),
        )])
        .collect::<TestDurations>();

    let (partitions, _) = partition_collected_tests(
        &package,
        2,
        &durations,
        &HashSet::new(),
        LastFailedSelection::All,
        FailurePriority::Normal,
        None,
        TestOrdering::Stable,
        false,
    );

    let mut counts = partitions
        .iter()
        .map(Partition::test_count)
        .collect::<Vec<_>>();
    counts.sort_unstable();
    assert_eq!(counts, [1, 400]);
}

/// Without a recorded duration, a failure ended before it ran, so it must not
/// take the place of real work. Tests with no result may still be slow.
#[rstest]
#[case::failed_last_time(true, [1, 21])]
#[case::never_run(false, [11, 11])]
fn untimed_failures_do_not_count_as_average_tests(
    #[case] failed_last_time: bool,
    #[case] expected: [usize; 2],
) {
    let untimed = (0..20)
        .map(|index| format!("def test_{index}(missing): pass"))
        .collect::<Vec<_>>()
        .join("\n");
    let (_directory, _paths, package) = collected_package_with_files([
        ("test_timed.py", "def test_a(): pass\ndef test_b(): pass\n"),
        ("test_untimed.py", &untimed),
    ]);
    let durations = ["test_timed::test_a", "test_timed::test_b"]
        .map(|name| {
            (
                TestCacheKey::function_name(name),
                Duration::from_millis(100),
            )
        })
        .into_iter()
        .collect::<TestDurations>();
    let last_failed = (0..20)
        .filter(|_| failed_last_time)
        .map(|index| TestCacheKey::function_name(&format!("test_untimed::test_{index}")))
        .collect::<HashSet<_>>();

    let (partitions, _) = partition_collected_tests(
        &package,
        2,
        &durations,
        &last_failed,
        LastFailedSelection::All,
        FailurePriority::Normal,
        None,
        TestOrdering::Stable,
        false,
    );

    let mut counts = partitions
        .iter()
        .map(Partition::test_count)
        .collect::<Vec<_>>();
    counts.sort_unstable();
    assert_eq!(counts, expected);
}

#[rstest]
#[case::below_one_worker_cost(100, 100, 1)]
#[case::moderate(1_000, 120, 4)]
#[case::large(1_000, 975, 10)]
#[case::beyond_the_limit(1_000, 60_000, 14)]
fn worthwhile_workers_follow_the_recorded_total(
    #[case] tests: usize,
    #[case] average_micros: u64,
    #[case] expected: usize,
) {
    let tests: Vec<_> = (0..tests)
        .map(|index| {
            test_info_with_duration(
                &format!("test_a::test_{index}"),
                Some(Duration::from_micros(average_micros)),
            )
        })
        .collect();

    assert_eq!(worthwhile_workers(&tests, 14), expected);
}

#[rstest]
#[case::no_history(0, 10, 8)]
#[case::half_measured(5, 5, 8)]
#[case::mostly_measured(9, 1, 1)]
fn worthwhile_workers_need_history_for_most_tests(
    #[case] measured: usize,
    #[case] unmeasured: usize,
    #[case] expected: usize,
) {
    let tests: Vec<_> = (0..measured + unmeasured)
        .map(|index| {
            test_info_with_duration(
                &format!("test_a::test_{index}"),
                (index < measured).then_some(Duration::from_micros(10)),
            )
        })
        .collect();

    assert_eq!(worthwhile_workers(&tests, 8), expected);
}
