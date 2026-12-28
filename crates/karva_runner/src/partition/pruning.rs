//! Removal of modules whose tests the active filter provably rejects.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use camino::{Utf8Path, Utf8PathBuf};
use karva_collector::{
    CollectedModule, CollectionSettings, NameEvidence, collect_file_for_scheduling,
};
use karva_metadata::filter::{FiltersetSet, StaticTestName};
use karva_python_semantic::{ModulePath, QualifiedFunctionName, QualifiedTestName};
use ruff_python_ast::StmtFunctionDef;

use super::collection::TestInfo;

#[derive(Clone, Copy)]
struct Configuration {
    evidence: NameEvidence,
    may_generate_tests: bool,
}

/// Decides from source alone which tests a filter excludes.
///
/// Anything not known to keep a test's name leaves the test in place, so a run
/// can only load more than it needs. Files are read at most once.
pub struct StaticFilter<'a> {
    filter: &'a FiltersetSet,

    /// Project root, which Python searches before any other import location.
    root: &'a Utf8Path,

    settings: CollectionSettings<'a>,

    /// What each directory inherits from its own and enclosing `conftest.py`.
    configurations: HashMap<Utf8PathBuf, Configuration>,

    /// Whether a project file hides the installed module of the same name.
    shadowed: HashMap<String, bool>,
}

impl<'a> StaticFilter<'a> {
    pub fn new(
        filter: &'a FiltersetSet,
        root: &'a Utf8Path,
        settings: CollectionSettings<'a>,
    ) -> Self {
        Self {
            filter,
            root,
            settings,
            configurations: HashMap::new(),
            shadowed: HashMap::new(),
        }
    }

    /// Combines a module's own evidence with every fixture source it inherits.
    pub(super) fn name_evidence(&mut self, module: &CollectedModule) -> NameEvidence {
        if self.filter.is_empty() {
            return NameEvidence::Unknown;
        }
        let inherited = module
            .path
            .path()
            .parent()
            .map_or(NameEvidence::Unknown, |directory| {
                self.configuration(directory).evidence
            });
        self.own_evidence(module).max(inherited)
    }

    /// Whether no result of `function` can match, however it is parametrized.
    pub(super) fn excludes(
        &self,
        module: &CollectedModule,
        function: &StmtFunctionDef,
        evidence: NameEvidence,
        name: &str,
    ) -> bool {
        match evidence {
            NameEvidence::Exact if module.has_exact_test_name(function) => {
                self.filter.excludes(StaticTestName::Exact(name))
            }
            NameEvidence::Exact | NameEvidence::MaybeParametrized => self
                .filter
                .excludes(StaticTestName::MaybeParametrized(name)),
            NameEvidence::Unknown => false,
        }
    }

    fn own_evidence(&mut self, module: &CollectedModule) -> NameEvidence {
        let evidence = module.name_evidence();
        if evidence == NameEvidence::Exact
            && module.trusted_modules().any(|name| self.is_shadowed(name))
        {
            NameEvidence::MaybeParametrized
        } else {
            evidence
        }
    }

    fn is_shadowed(&mut self, module: &str) -> bool {
        if let Some(shadowed) = self.shadowed.get(module) {
            return *shadowed;
        }
        let path = self.root.join(module);
        let shadowed = path.is_dir() || path.with_extension("py").exists();
        self.shadowed.insert(module.to_owned(), shadowed);
        shadowed
    }

    /// File and function selections may omit ancestor conftests from the collected tree.
    pub(super) fn may_generate_tests(&mut self, path: &Utf8Path) -> bool {
        path.parent()
            .is_some_and(|dir| self.configuration(dir).may_generate_tests)
    }

    fn configuration(&mut self, directory: &Utf8Path) -> Configuration {
        if let Some(evidence) = self.configurations.get(directory) {
            return *evidence;
        }
        let path = directory.join("conftest.py");
        let mut may_generate_tests = false;
        let own = if path.exists() {
            match collect_file_for_scheduling(&path, self.root, &self.settings, &[]) {
                Ok(Some(module)) => {
                    may_generate_tests = module.may_generate_tests();
                    self.own_evidence(&module)
                }
                Ok(None) | Err(_) => NameEvidence::Unknown,
            }
        } else {
            NameEvidence::Exact
        };
        let inherited = match directory.parent() {
            _ if directory == self.root => NameEvidence::Exact,
            Some(parent) => {
                let inherited = self.configuration(parent);
                may_generate_tests |= inherited.may_generate_tests;
                inherited.evidence
            }
            None => NameEvidence::Unknown,
        };
        let evidence = Configuration {
            evidence: own.max(inherited),
            may_generate_tests,
        };
        self.configurations.insert(directory.to_owned(), evidence);
        evidence
    }
}

/// Removes modules in which every selected test is excluded by the filter, and
/// returns the skipped results their workers would have reported, in name order.
///
/// Whole modules are the unit because a module that must load anyway can still
/// change its own results, for example by failing to import.
pub fn prune_excluded_modules(tests: &mut Vec<TestInfo>) -> Vec<QualifiedTestName> {
    if !tests.iter().any(|test| test.identity.excluded) {
        return Vec::new();
    }

    let loaded: HashSet<Arc<str>> = tests
        .iter()
        .filter(|test| !test.identity.excluded)
        .map(|test| Arc::clone(&test.identity.module_name))
        .collect();
    let mut pruned: Vec<TestInfo> = tests
        .extract_if(.., |test| !loaded.contains(&test.identity.module_name))
        .collect();
    pruned.sort_by(TestInfo::name_order);
    pruned.iter().map(TestInfo::test_name).collect()
}

impl TestInfo {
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
