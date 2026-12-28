use std::collections::{HashMap, HashSet};
use std::time::Duration;

use indoc::indoc;
use rstest::rstest;

use karva_python_semantic::TestCacheKey;

use super::super::collection::TestInfo;
use super::super::{Partition, TestOrdering, partition_tests, scheduled_test_count};
use super::helpers::{
    collected_package, collected_package_with_files, module_tests, partition_collected_tests,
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
        &HashMap::new(),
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
    let mut durations: HashMap<_, _> = ['a', 'b', 'c', 'd', 'e']
        .into_iter()
        .map(|module| {
            (
                TestCacheKey::function_name(&format!("test_{module}::test_cheap")),
                Duration::from_nanos(250),
            )
        })
        .collect();
    durations.insert(
        TestCacheKey::function_name("test_heavy::test_heavy"),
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
        &HashMap::new(),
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
        &HashMap::new(),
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
        &HashMap::new(),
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
        &HashMap::new(),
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
        &HashMap::new(),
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
    let durations = HashMap::from([(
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
    assert_eq!(partitions[0].weight(), 10_000);
}

#[test]
fn literal_parametrize_cases_share_legacy_function_duration() {
    let (_temp_dir, _test_path, package) = collected_package(indoc! {r"
        import karva

        @karva.tags.parametrize('value', [0, 1, 2, 3, 4, 5])
        def test_value(value): pass
    "});
    let durations = HashMap::from([(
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
        60_000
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
    let durations = HashMap::from([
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
        &HashMap::new(),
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
        &HashMap::new(),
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
    let durations = HashMap::from([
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
    let durations = HashMap::from([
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

    assert_eq!(partitions[0].weight(), 45_000);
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
        &HashMap::new(),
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

fn partition_modules(tests: Vec<TestInfo>, workers: usize) -> Vec<Partition> {
    let (partitions, _) = partition_tests(
        tests,
        workers,
        &HashMap::new(),
        &HashSet::new(),
        FailurePriority::Normal,
        TestOrdering::Stable,
        false,
    );
    partitions
}

/// Counts how often any module is loaded across all workers.
fn module_loads(partitions: &[Partition]) -> usize {
    partitions
        .iter()
        .map(|partition| {
            partition
                .function_roots()
                .filter_map(|root| root.split_once("::"))
                .map(|(module, _)| module)
                .collect::<HashSet<_>>()
                .len()
        })
        .sum()
}

#[rstest]
fn modules_split_only_where_a_worker_is_full(
    #[values(2, 3, 5, 8, 13, 14, 16)] workers: usize,
    #[values(1, 2, 7, 13, 14, 15, 28, 29, 40)] modules: usize,
) {
    let tests = (0..modules)
        .flat_map(|module| {
            module_tests(
                &format!("m{module:02}"),
                &[Some(Duration::from_millis(3)); 20],
            )
        })
        .collect();

    let partitions = partition_modules(tests, workers);

    assert_eq!(
        partitions.iter().map(Partition::test_count).sum::<usize>(),
        modules * 20
    );
    if modules * 2 >= workers {
        // Each worker adds at most one split where it fills up and one leftover
        // test where an equal share is not a whole number of tests.
        assert!(module_loads(&partitions) <= modules + 2 * workers);
    }
    if modules <= workers * 2 {
        // An equal share, the allowance, and one indivisible test. Smaller
        // modules are never split, so they can exceed this.
        let heaviest = partitions.iter().map(Partition::test_count).max();
        assert!(heaviest <= Some((modules * 20).div_ceil(workers) * 11 / 10 + 1));
    }
}

#[test]
fn setup_time_in_recorded_durations_does_not_split_modules() {
    // The first test of each module carries a fixture setup that varies by 5%.
    let tests = (0..14)
        .flat_map(|module| {
            let mut durations = [Some(Duration::from_micros(300)); 20];
            durations[0] = Some(Duration::from_millis(500 + module % 5 * 6));
            module_tests(&format!("m{module:02}"), &durations)
        })
        .collect();

    assert_eq!(module_loads(&partition_modules(tests, 14)), 14);
}

/// Thirteen equal modules are each 1.08 shares of 14 workers. Finishing them
/// whole idles a worker, which only pays off when a split would repeat setup.
#[rstest]
#[case::shared_setup(Duration::from_millis(500), 13)]
#[case::nothing_shared(Duration::from_micros(300), 14)]
fn workers_stay_idle_only_to_avoid_repeating_setup(
    #[case] first_test: Duration,
    #[case] busy_workers: usize,
) {
    let tests = (0..13)
        .flat_map(|module| {
            let mut durations = [Some(Duration::from_micros(300)); 200];
            durations[0] = Some(first_test);
            module_tests(&format!("m{module:02}"), &durations)
        })
        .collect();

    let partitions = partition_modules(tests, 14);

    let busy = partitions
        .iter()
        .filter(|partition| !partition.is_empty())
        .count();
    assert_eq!(busy, busy_workers);
}

/// Half the tests need a recorded duration before a module is kept together.
#[rstest]
#[case(0, 16)]
#[case(9, 16)]
#[case(10, 4)]
fn unmeasured_modules_spread_out(#[case] measured: usize, #[case] expected_loads: usize) {
    let mut durations = [None; 20];
    durations[..measured].fill(Some(Duration::from_millis(3)));
    let tests = (0..4)
        .flat_map(|module| module_tests(&format!("m{module}"), &durations))
        .collect();

    assert_eq!(module_loads(&partition_modules(tests, 4)), expected_loads);
}

#[test]
fn one_large_module_still_reaches_every_worker() {
    let tests = module_tests("big", &[Some(Duration::from_millis(5)); 140]);

    let counts: Vec<_> = partition_modules(tests, 14)
        .iter()
        .map(Partition::test_count)
        .collect();

    assert_eq!(counts, [10; 14]);
}
