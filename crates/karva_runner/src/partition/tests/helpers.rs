use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use camino::Utf8PathBuf;
use karva_cli::PartitionSelection;
use karva_collector::{CollectedPackage, CollectionSettings, collect_file_for_scheduling};
use karva_metadata::filter::FiltersetSet;
use karva_python_semantic::{TestCacheKey, TestDurations};
use ruff_python_ast::PythonVersion;

use super::super::collection::{TestIdentity, TestInfo};
use super::super::{Partition, StaticFilter, TestOrdering, partition_tests, select_tests};
use crate::orchestration::{FailurePriority, LastFailedSelection};

/// Selects and partitions tests as an unfiltered run does.
#[expect(
    clippy::too_many_arguments,
    reason = "partitioning combines independent scheduling inputs"
)]
pub(super) fn partition_collected_tests(
    package: &CollectedPackage,
    num_workers: usize,
    previous_durations: &TestDurations,
    last_failed_cache: &HashSet<TestCacheKey>,
    last_failed: LastFailedSelection,
    failed_first: FailurePriority,
    partition_selection: Option<PartitionSelection>,
    test_ordering: TestOrdering,
    defer_benchmarks: bool,
) -> (Vec<Partition>, Option<Partition>) {
    let selected = select_tests(
        package,
        previous_durations,
        last_failed_cache,
        last_failed,
        partition_selection,
        &mut StaticFilter::new(&FiltersetSet::default(), &package.path, settings()),
    );
    partition_tests(
        selected,
        num_workers,
        previous_durations,
        last_failed_cache,
        failed_first,
        test_ordering,
        defer_benchmarks,
    )
}

pub(super) fn settings() -> CollectionSettings<'static> {
    CollectionSettings {
        python_version: PythonVersion::PY312,
        python_classes: None,
        test_function_prefix: "test_",
        respect_ignore_files: true,
        collect_fixtures: false,
        collect_imported_tests: false,
        collect_doctests: false,
    }
}

pub(super) fn test_info(qualified_name: &str) -> TestInfo {
    test_info_with_duration(qualified_name, None)
}

pub(super) fn test_info_with_duration(
    qualified_name: &str,
    duration: Option<Duration>,
) -> TestInfo {
    let (function_root, case_index) = qualified_name
        .rsplit_once('[')
        .and_then(|(function_root, suffix)| {
            suffix
                .strip_suffix(']')
                .and_then(|index| index.parse::<usize>().ok())
                .map(|index| (function_root, Some(index)))
        })
        .unwrap_or((qualified_name, None));
    TestInfo {
        identity: Arc::new(TestIdentity {
            benchmark: false,
            keep_module: false,
            module_name: Arc::from("test_module"),
            selector: function_root.into(),
            function_root: Arc::from(function_root),
            counted_cases: None,
            excluded: false,
        }),
        duration,
        case_index,
        measured_cases: 1,
    }
}

pub(super) fn collected_package(
    source: &str,
) -> (tempfile::TempDir, Utf8PathBuf, CollectedPackage) {
    let (temp_dir, mut test_paths, package) =
        collected_package_with_files([("test_sample.py", source)]);
    let test_path = test_paths
        .remove("test_sample.py")
        .expect("test path should exist");

    (temp_dir, test_path, package)
}

pub(super) fn collected_package_with_files<const N: usize>(
    files: [(&str, &str); N],
) -> (
    tempfile::TempDir,
    HashMap<String, Utf8PathBuf>,
    CollectedPackage,
) {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let root = Utf8PathBuf::from_path_buf(temp_dir.path().to_path_buf())
        .expect("temp path should be UTF-8");
    let settings = settings();
    let mut package = CollectedPackage::new(root);
    let mut test_paths = HashMap::new();

    for (name, source) in files {
        let test_path = package.path.join(name);
        let directory = test_path.parent().expect("test file has a parent");
        std::fs::create_dir_all(directory).expect("create test directory");
        std::fs::write(&test_path, source).expect("write test file");
        let module = collect_file_for_scheduling(&test_path, &package.path, &settings, &[])
            .expect("collect test file")
            .expect("test file should collect");
        package.add_module(module);
        test_paths.insert(name.to_string(), test_path);
    }

    (temp_dir, test_paths, package)
}
