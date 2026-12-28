//! Convert collected modules into partitioning metadata.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use karva_metadata::filter::{FiltersetSet, StaticTestName};
use karva_python_semantic::TestCacheKey;

/// Test metadata needed to filter, group, weight, and dispatch one test.
#[derive(Debug, Clone)]
pub struct TestInfo {
    /// Function-level metadata shared by cases collected from one function.
    pub(super) identity: Arc<TestIdentity>,

    /// Qualified name of test, used for last-failed filtering.
    pub(super) qualified_name: String,

    /// Wall-clock runtime from previous run, when cached.
    pub(super) duration: Option<Duration>,

    /// Stable expansion index for a statically countable parameter case.
    pub(super) case_index: Option<usize>,
}

/// Scheduling identity shared by every case collected from one function.
#[derive(Debug)]
pub(super) struct TestIdentity {
    /// Whether this module must run in the isolated benchmark phase.
    pub(super) benchmark: bool,

    /// Importable module name shared by all tests in a module for load balancing.
    pub(super) module_name: Arc<str>,

    /// Worker CLI selector without a statically known parameter-case suffix.
    pub(super) selector: Arc<str>,

    /// Qualified name without a statically known `[idx]` suffix.
    pub(super) function_root: Arc<str>,

    /// Whether the active filter rejects every case, judging by name alone.
    pub(super) excluded: bool,

    /// Whether source alone establishes the results of every test in the module.
    pub(super) predictable: bool,
}

/// Recursively collect test metadata from package and subpackages.
pub(super) fn collect_test_paths_recursive(
    package: &karva_collector::CollectedPackage,
    test_infos: &mut Vec<TestInfo>,
    previous_durations: &HashMap<TestCacheKey, Duration>,
    filter: &FiltersetSet,
) {
    collect_with_benchmark_policy(package, test_infos, previous_durations, filter, false);
}

/// Inherits benchmark isolation from package configuration modules.
fn collect_with_benchmark_policy(
    package: &karva_collector::CollectedPackage,
    test_infos: &mut Vec<TestInfo>,
    previous_durations: &HashMap<TestCacheKey, Duration>,
    filter: &FiltersetSet,
    inherited_benchmark: bool,
) {
    let inherited_benchmark = inherited_benchmark
        || package
            .configuration_module
            .as_ref()
            .is_some_and(karva_collector::CollectedModule::uses_benchmark);
    for module in package.modules.values() {
        let benchmark = inherited_benchmark || module.uses_benchmark();
        let module_name: Arc<str> = module.path.module_name().into();
        let module_path = module.path.path();
        let predictable = module.has_predictable_results();
        for (index, test_fn_def) in module.test_function_defs.iter().enumerate() {
            let function_name = module.test_selector(index, test_fn_def);
            let qualified_function: Arc<str> = format!("{module_name}::{function_name}").into();
            let identity = Arc::new(TestIdentity {
                benchmark,
                module_name: Arc::clone(&module_name),
                selector: format!("{module_path}::{function_name}").into(),
                excluded: filter.excludes(if module.has_exact_test_name(test_fn_def) {
                    StaticTestName::Exact(&qualified_function)
                } else {
                    StaticTestName::MaybeParametrized(&qualified_function)
                }),
                function_root: qualified_function,
                predictable,
            });
            let case_count = module.count_parametrize_cases(test_fn_def);

            if let Some(selected) = module.selected_cases(index) {
                for &idx in selected {
                    let qualified_name = format!("{}[{idx}]", identity.function_root);
                    test_infos.push(TestInfo {
                        identity: Arc::clone(&identity),
                        duration: previous_durations.get(qualified_name.as_str()).copied(),
                        qualified_name,
                        case_index: Some(idx),
                    });
                }
            } else if let Some(case_count) = case_count
                && case_count > 0
            {
                let fallback_duration = u32::try_from(case_count).ok().and_then(|case_count| {
                    previous_durations
                        .get(identity.function_root.as_ref())
                        .and_then(|duration| duration.checked_div(case_count))
                });
                for idx in 0..case_count {
                    let qualified_name = format!("{}[{idx}]", identity.function_root);
                    let duration = previous_durations
                        .get(qualified_name.as_str())
                        .copied()
                        .or(fallback_duration);
                    test_infos.push(TestInfo {
                        identity: Arc::clone(&identity),
                        qualified_name,
                        duration,
                        case_index: Some(idx),
                    });
                }
            } else {
                let duration = previous_durations
                    .get(identity.function_root.as_ref())
                    .copied();
                test_infos.push(TestInfo {
                    qualified_name: identity.function_root.to_string(),
                    identity,
                    duration,
                    case_index: None,
                });
            }
        }

        for doctest in &module.doctests {
            let function_name = doctest.name.as_str();
            let qualified_function: Arc<str> = format!("{module_name}::{function_name}").into();
            let identity = Arc::new(TestIdentity {
                benchmark,
                module_name: Arc::clone(&module_name),
                selector: format!("{module_path}::{function_name}").into(),
                function_root: qualified_function,
                excluded: false,
                predictable,
            });
            test_infos.push(TestInfo {
                duration: previous_durations
                    .get(identity.function_root.as_ref())
                    .copied(),
                qualified_name: identity.function_root.to_string(),
                identity,
                case_index: None,
            });
        }
    }

    for subpackage in package.packages.values() {
        collect_with_benchmark_policy(
            subpackage,
            test_infos,
            previous_durations,
            filter,
            inherited_benchmark,
        );
    }
}
