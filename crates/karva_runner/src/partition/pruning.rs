//! Removal of modules whose tests the active filter provably rejects.

use std::collections::HashSet;
use std::sync::Arc;

use karva_python_semantic::{ModulePath, QualifiedFunctionName, QualifiedTestName};

use super::collection::TestInfo;

/// Removes modules in which every selected test is excluded by the filter, and
/// returns the skipped results their workers would have reported, in name order.
///
/// Whole modules are the unit because a module that must load anyway can still
/// change its own results, for example by failing to import.
pub fn prune_excluded_modules(tests: &mut Vec<TestInfo>) -> Vec<QualifiedTestName> {
    if !tests.iter().any(TestInfo::is_prunable) {
        return Vec::new();
    }

    let loaded: HashSet<Arc<str>> = tests
        .iter()
        .filter(|test| !test.is_prunable())
        .map(|test| Arc::clone(&test.identity.module_name))
        .collect();
    let mut pruned: Vec<TestInfo> = tests
        .extract_if(.., |test| !loaded.contains(&test.identity.module_name))
        .collect();
    pruned.sort_by(|a, b| a.qualified_name.cmp(&b.qualified_name));
    pruned.iter().map(TestInfo::test_name).collect()
}

impl TestInfo {
    fn is_prunable(&self) -> bool {
        self.identity.excluded && self.identity.predictable
    }

    /// Rebuilds the identity a worker reports before resolving parameters.
    fn test_name(&self) -> QualifiedTestName {
        let selector = self.identity.selector.as_ref();
        let (path, function) = selector.rsplit_once("::").unwrap_or(("", selector));
        QualifiedTestName::new(QualifiedFunctionName::new(
            function.to_string(),
            ModulePath::new_with_name(path, self.identity.module_name.to_string()),
        ))
        .with_case_index(self.case_index)
    }
}
