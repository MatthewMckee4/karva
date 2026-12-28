//! Convert collected modules into partitioning metadata.

use std::cmp::Ordering;
use std::sync::Arc;
use std::time::Duration;

use karva_python_semantic::{FunctionDurations, TestDurations};

use super::pruning::StaticFilter;

/// Test metadata needed to filter, group, weight, and dispatch one test.
#[derive(Debug, Clone)]
pub struct TestInfo {
    /// Function-level metadata shared by cases collected from one function.
    pub(super) identity: Arc<TestIdentity>,

    /// Wall-clock runtime from previous run, when cached.
    pub(super) duration: Option<Duration>,

    /// Stable expansion index for a statically countable parameter case.
    pub(super) case_index: Option<usize>,

    /// Cases covered by `duration`: more than one when an uncounted function
    /// ran as several cases last time.
    pub(super) measured_cases: usize,
}

impl TestInfo {
    /// Name used for last-failed filtering, seeded order, and slices.
    pub(super) fn qualified_name(&self) -> String {
        let function = &self.identity.function_root;
        self.case_index.map_or_else(
            || function.to_string(),
            |index| format!("{function}[{index}]"),
        )
    }

    /// Orders tests as their qualified names would, without building the names.
    pub(super) fn name_order(&self, other: &Self) -> Ordering {
        let (function, other_function) =
            (&self.identity.function_root, &other.identity.function_root);
        if Arc::ptr_eq(function, other_function) {
            return match (self.case_index, other.case_index) {
                (Some(index), Some(other_index)) => case_name_order(index, other_index),
                (index, other_index) => index.cmp(&other_index),
            };
        }
        if function.starts_with(other_function.as_ref())
            || other_function.starts_with(function.as_ref())
        {
            return self.qualified_name().cmp(&other.qualified_name());
        }
        function.cmp(other_function)
    }
}

/// Orders `[a]` and `[b]` as text: `[10]` precedes `[1]`, because `0` precedes `]`.
fn case_name_order(a: usize, b: usize) -> Ordering {
    let digits = |index: usize| index.checked_ilog10().unwrap_or(0);
    let (a_digits, b_digits) = (digits(a), digits(b));
    let shared = a_digits.min(b_digits);

    (a / 10_usize.pow(a_digits - shared))
        .cmp(&(b / 10_usize.pow(b_digits - shared)))
        .then_with(|| b_digits.cmp(&a_digits))
}

/// Lists every case below `count` in [`case_name_order`].
pub(super) fn name_ordered_cases(count: usize) -> Vec<usize> {
    /// Adds the cases whose digits start with those of `prefix`, longest first.
    fn push_prefixed(prefix: usize, count: usize, cases: &mut Vec<usize>) {
        if prefix >= count {
            return;
        }
        for digit in 0..10 {
            push_prefixed(
                prefix.saturating_mul(10).saturating_add(digit),
                count,
                cases,
            );
        }
        cases.push(prefix);
    }

    let mut cases = Vec::with_capacity(count);
    if count > 0 {
        cases.push(0);
    }
    for digit in 1..10 {
        push_prefixed(digit, count, &mut cases);
    }
    cases
}

/// Scheduling identity shared by every case collected from one function.
#[derive(Debug)]
pub(super) struct TestIdentity {
    /// Whether this module must run in the isolated benchmark phase.
    pub(super) benchmark: bool,

    /// Shared unittest lifecycle prevents splitting the module.
    pub(super) keep_module: bool,

    /// Importable module name shared by all tests in a module for load balancing.
    pub(super) module_name: Arc<str>,

    /// Worker CLI selector without a statically known parameter-case suffix.
    pub(super) selector: Arc<str>,

    /// Qualified name without a statically known `[idx]` suffix.
    pub(super) function_root: Arc<str>,

    /// Number of cases counted from source, when they are scheduled separately.
    pub(super) counted_cases: Option<usize>,

    /// Whether the active filter provably rejects every case this can report.
    pub(super) excluded: bool,
}

/// Recursively collect test metadata from package and subpackages.
pub(super) fn collect_test_paths_recursive(
    package: &karva_collector::CollectedPackage,
    test_infos: &mut Vec<TestInfo>,
    previous_durations: &TestDurations,
    filter: &mut StaticFilter<'_>,
) {
    collect_with_benchmark_policy(package, test_infos, previous_durations, filter, false);
}

/// Inherits benchmark isolation from package configuration modules.
fn collect_with_benchmark_policy(
    package: &karva_collector::CollectedPackage,
    test_infos: &mut Vec<TestInfo>,
    previous_durations: &TestDurations,
    filter: &mut StaticFilter<'_>,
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
        let evidence = filter.name_evidence(module);
        for (index, test_fn_def) in module.test_function_defs.iter().enumerate() {
            let function_name = module.test_selector(index, test_fn_def);
            let qualified_function: Arc<str> = format!("{module_name}::{function_name}").into();
            let selected_cases = module.selected_cases(index);
            let counted_cases = if selected_cases.is_some() {
                None
            } else {
                module
                    .count_parametrize_cases(test_fn_def)
                    .filter(|count| *count > 0 && !filter.may_generate_tests(module_path))
            };
            let identity = Arc::new(TestIdentity {
                benchmark,
                keep_module: module.has_unittest,
                module_name: Arc::clone(&module_name),
                selector: format!("{module_path}::{function_name}").into(),
                counted_cases,
                excluded: filter.excludes(module, test_fn_def, evidence, &qualified_function),
                function_root: qualified_function,
            });
            let previous = previous_durations.function(&identity.function_root);
            let whole = previous.and_then(FunctionDurations::whole);
            let measured_case =
                |index| previous.and_then(|durations: &FunctionDurations| durations.case(index));

            if let Some(selected) = selected_cases {
                test_infos.extend(selected.iter().map(|&index| TestInfo {
                    identity: Arc::clone(&identity),
                    duration: measured_case(index),
                    case_index: Some(index),
                    measured_cases: 1,
                }));
            } else if let Some(case_count) = counted_cases {
                let fallback_duration = u32::try_from(case_count)
                    .ok()
                    .and_then(|case_count| whole?.checked_div(case_count));
                // Every run sorts tests by name, which costs little when they already are.
                test_infos.extend(name_ordered_cases(case_count).into_iter().map(|index| {
                    TestInfo {
                        identity: Arc::clone(&identity),
                        duration: measured_case(index).or(fallback_duration),
                        case_index: Some(index),
                        measured_cases: 1,
                    }
                }));
            } else {
                // Uncounted functions are scheduled whole, but their results are
                // recorded by case.
                let measured = whole
                    .map(|duration| (duration, 1))
                    .or_else(|| previous.map(FunctionDurations::total));
                test_infos.push(TestInfo {
                    identity,
                    duration: measured.map(|(duration, _)| duration),
                    case_index: None,
                    measured_cases: measured.map_or(1, |(_, cases)| cases),
                });
            }
        }

        for doctest in &module.doctests {
            let function_name = doctest.name.as_str();
            let qualified_function: Arc<str> = format!("{module_name}::{function_name}").into();
            let identity = Arc::new(TestIdentity {
                benchmark,
                keep_module: module.has_unittest,
                module_name: Arc::clone(&module_name),
                selector: format!("{module_path}::{function_name}").into(),
                function_root: qualified_function,
                counted_cases: None,
                excluded: false,
            });
            test_infos.push(TestInfo {
                duration: previous_durations
                    .function(&identity.function_root)
                    .and_then(FunctionDurations::whole),
                identity,
                case_index: None,
                measured_cases: 1,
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
