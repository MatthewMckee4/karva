//! Package-tree orchestration and run-wide execution state.

use crate::extensions::tags::skip::{extract_skip_reason, is_skip_exception};
use camino::Utf8PathBuf;
use karva_diagnostic::{Diagnostic, Severity, TestExecutionOutcome};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use karva_coverage_runtime::CoverageSession;
use karva_python_semantic::{ParameterCase, QualifiedFunctionName, QualifiedTestName};
use pyo3::prelude::*;

use crate::diagnostic::invalid_parametrize_diagnostic;
use crate::discovery::{DiscoveredModule, DiscoveredPackage, DiscoveredTestFunction};
use crate::extensions::fixtures::FixtureScope;
use crate::output_capture::{PythonStdinCapture, StdinCapture};
use crate::runner::fixture_resolver::{FixturePlanCompiler, indirect_fixture_definition};
use crate::runner::scoped_storage::ScopeKey;
use crate::runner::test_iterator::{
    CompiledTestPlan, PendingTestPlan, TestVariant, TestVariantIterator,
};
use crate::unhandled_exceptions::UnhandledExceptionCapture;
use crate::{Context, RunState};
use fixture::FixtureRuntime;

mod failure;
mod fixture;
mod outcome;
mod request;
mod variant;

pub(super) use fixture::FixtureInstance;
pub use fixture::{FixtureCallError, FixtureChainEntry};
pub use request::FixtureRequestState;

use failure::TestError;

type TestPlanKey = (Utf8PathBuf, String);
type CompiledTestPlans = HashMap<TestPlanKey, CompiledTestPlan>;
type VariantIterators<'a> = HashMap<TestPlanKey, TestVariantIterator<'a>>;

struct TestContext<'a> {
    package: &'a DiscoveredPackage,
    parents: Vec<&'a DiscoveredPackage>,
    module: &'a DiscoveredModule,
    test: &'a DiscoveredTestFunction,
    class_owner: Option<Utf8PathBuf>,
    case_index: Option<usize>,
    /// First consumer of a shared fixture, or this test's original position.
    order: usize,
    /// Number of parameter values shared with the other consumers in this group.
    rounds: usize,
    /// Local combinations consumed before switching to the next test.
    batch: usize,
    /// Whether a shared fixture's values decide the order of this test's cases.
    interleaved: bool,
}

/// Tracks selected-test counts and start order for scope cleanup.
struct ScopeLifetimeState {
    module_remaining: HashMap<Utf8PathBuf, usize>,
    class_remaining: HashMap<Utf8PathBuf, usize>,
    package_remaining: HashMap<Utf8PathBuf, usize>,
    started_modules: HashSet<Utf8PathBuf>,
    started_classes: HashSet<Utf8PathBuf>,
    started_packages: HashSet<Utf8PathBuf>,
    module_start_order: Vec<Utf8PathBuf>,
    class_start_order: Vec<Utf8PathBuf>,
    unittest: HashMap<Utf8PathBuf, Py<PyAny>>,
    blocked: HashMap<Utf8PathBuf, TestExecutionOutcome>,
    class_objects: HashMap<Utf8PathBuf, Py<PyAny>>,
    package_start_order: Vec<Utf8PathBuf>,
}

impl ScopeLifetimeState {
    fn new(contexts: &[TestContext<'_>]) -> Self {
        let mut state = Self {
            module_remaining: HashMap::new(),
            class_remaining: HashMap::new(),
            package_remaining: HashMap::new(),
            started_modules: HashSet::new(),
            started_classes: HashSet::new(),
            started_packages: HashSet::new(),
            module_start_order: Vec::new(),
            class_start_order: Vec::new(),
            unittest: HashMap::new(),
            blocked: HashMap::new(),
            class_objects: HashMap::new(),
            package_start_order: Vec::new(),
        };
        for context in contexts {
            *state
                .module_remaining
                .entry(context.module.path().clone())
                .or_default() += 1;
            if let Some(class) = &context.class_owner {
                *state.class_remaining.entry(class.clone()).or_default() += 1;
            }
            let mut chain = context.parents.clone();
            chain.push(context.package);
            for package in chain {
                *state
                    .package_remaining
                    .entry(package.path().clone())
                    .or_default() += 1;
            }
        }
        state
    }
}

/// Executes one discovered package tree inside an attached Python interpreter.
///
/// This type owns only run-wide state: fixture caches, coverage context, and
/// failure-budget accounting. Package traversal stays in this module; fixture
/// lifecycle and individual test-variant lifecycle live in child modules.
pub struct PackageRunner<'context, 'settings> {
    /// Shared immutable settings and reporting services for this test run.
    context: &'context Context<'settings>,
    /// Result accumulator exclusively owned by this runner during execution.
    state: &'context mut RunState,
    /// Fixture values and finalizers retained until their declared scope completes.
    fixtures: Rc<FixtureRuntime>,
    /// Active coverage session for this worker, when coverage is enabled.
    coverage: Option<&'context CoverageSession>,
    /// Worker-wide capture whose attempt attribution follows this runner.
    exception_capture: &'context UnhandledExceptionCapture,
    /// Whether the controller knows that shared setup is done.
    first_test_reported: bool,
    /// Failed variants observed so far, used to enforce `max-fail`.
    failed_count: u32,

    /// Module whose scoped fixtures are currently being prepared or executed.
    active_module: Option<Utf8PathBuf>,
    indirect_fixtures: HashSet<QualifiedFunctionName>,
    /// Process stdin guard shared by all captured test attempts in this worker.
    stdin_capture: Option<StdinCapture>,
    /// Python stdin guard shared by all captured test attempts in this worker.
    python_stdin_capture: Option<PythonStdinCapture>,
}

impl<'context, 'settings> PackageRunner<'context, 'settings> {
    /// Creates an empty runner for one discovered package tree.
    pub(crate) fn new(
        context: &'context Context<'settings>,
        state: &'context mut RunState,
        coverage: Option<&'context CoverageSession>,
        exception_capture: &'context UnhandledExceptionCapture,
    ) -> Self {
        Self {
            context,
            state,
            fixtures: Rc::default(),
            coverage,
            exception_capture,
            first_test_reported: false,
            failed_count: 0,
            active_module: None,
            indirect_fixtures: HashSet::new(),
            stdin_capture: None,
            python_stdin_capture: None,
        }
    }

    /// Returns whether failure count reached configured scheduling budget.
    fn max_fail_reached(&self) -> bool {
        self.context
            .settings()
            .test()
            .max_fail
            .is_exceeded_by(self.failed_count)
    }

    /// Claims all of a test's cases, returning whether this worker reports any.
    fn claim_test(&self, test: &DiscoveredTestFunction) -> bool {
        self.context.claims().is_none_or(|claims| {
            let name = test.name();
            claims.claim_function(name.module_path().path(), name.function_name())
        })
    }

    /// Claims what must run here once `context` starts, returning whether anything must.
    ///
    /// Cases run in order can still be handed over one by one. Tests that share a
    /// `unittest` module or take turns with a shared fixture stay together.
    fn start_test(&self, context: &TestContext<'_>) -> bool {
        let Some(claims) = self.context.claims() else {
            return true;
        };
        let path = context.module.path();
        if context.module.unittest_module.is_some() {
            claims.claim_file(path);
        }
        if !context.interleaved && context.test.cases.indices.is_some() {
            claims.claim_first_case(path, context.test.name().function_name())
        } else {
            self.claim_test(context.test)
        }
    }

    /// Tells the controller once that setup shared by every worker is done.
    fn report_first_test_ready(&mut self) {
        if self.context.claims().is_some() && !self.first_test_reported {
            self.first_test_reported = true;
            self.context.reporter().report_first_test_ready();
        }
    }

    /// Whether this worker kept a case after claiming its whole function.
    fn owns_case(&self, context: &TestContext<'_>, variant: &TestVariant<'_>) -> bool {
        let (Some(claims), Some(case), Some(_)) = (
            self.context.claims(),
            variant.case,
            &context.test.cases.indices,
        ) else {
            return true;
        };
        let (ParameterCase::Index(case) | ParameterCase::Fixture([case, _])) = case;
        claims.claim_case(
            context.module.path(),
            context.test.name().function_name(),
            case,
        )
    }

    /// Adds one failed variant to `max-fail` accounting.
    fn record_outcome(&mut self, passed: bool) {
        if !passed {
            self.failed_count = self.failed_count.saturating_add(1);
        }
    }

    /// Registers a discovery or setup error against one test.
    fn register_error_test(&mut self, test: &DiscoveredTestFunction, error: TestError) {
        self.context.register_test_case_result(
            &QualifiedTestName::new(test.name().clone()),
            error.into_outcome(),
            std::time::Duration::ZERO,
            None,
        );
        self.record_outcome(false);
    }

    /// Registers one shared module error against tests not blocked by `max-fail`.
    fn register_error_module_tests(&mut self, module: &DiscoveredModule, error: &TestError) {
        for test in module.test_functions() {
            if !self.claim_test(test) {
                continue;
            }
            self.register_error_test(test, error.clone());
            if self.max_fail_reached() {
                return;
            }
        }
    }

    /// Registers one shared package error throughout its remaining test tree.
    fn register_error_package_tests(&mut self, package: &DiscoveredPackage, error: &TestError) {
        for module in package.modules().values() {
            self.register_error_module_tests(module, error);
            if self.max_fail_reached() {
                return;
            }
        }
        for child_package in package.packages().values() {
            self.register_error_package_tests(child_package, error);
            if self.max_fail_reached() {
                return;
            }
        }
    }

    /// Validates every parametrized test before starting session fixtures.
    ///
    /// Validation is deliberately a separate tree pass: once session setup
    /// begins, invalid parametrization must not leave partially run fixtures.
    fn validate_parametrization(
        &mut self,
        package: &DiscoveredPackage,
        parents: &[&DiscoveredPackage],
    ) -> bool {
        let mut valid = true;
        let mut child_parents = parents.to_vec();
        child_parents.push(package);

        let indirect_fixtures = HashSet::new();
        for module in package.modules().values() {
            for test in module.test_functions() {
                let mut compiler = FixturePlanCompiler::new(
                    &child_parents,
                    module,
                    package.path(),
                    &indirect_fixtures,
                    &test.class_fixtures,
                );
                let Some(statement) = test.function_statement() else {
                    continue;
                };
                let mut fixture_parameters = None;
                if let Err(error) = test.tags.validate_parametrize(test.cases.counted, |name| {
                    test.accepts_parameter(name)
                        || fixture_parameters
                            .get_or_insert_with(|| compiler.fixture_parameter_names(test))
                            .contains(name)
                }) {
                    if !self.claim_test(test) {
                        continue;
                    }
                    let diagnostic = invalid_parametrize_diagnostic(
                        test.source_file().clone(),
                        statement,
                        &error,
                    );
                    self.register_error_test(test, TestError::new(diagnostic));
                    valid = false;
                    if self.max_fail_reached() {
                        return false;
                    }
                }
            }
        }

        for child_package in package.packages().values() {
            valid &= self.validate_parametrization(child_package, &child_parents);
            if self.max_fail_reached() {
                return false;
            }
        }

        valid
    }

    fn collect_indirect_fixtures(
        package: &DiscoveredPackage,
        parents: &[&DiscoveredPackage],
        fixtures: &mut HashSet<QualifiedFunctionName>,
    ) {
        let mut chain = parents.to_vec();
        chain.push(package);
        for module in package.modules().values() {
            let names = module
                .test_functions()
                .iter()
                .flat_map(|test| test.tags.indirect_fixture_names());
            fixtures.extend(
                names
                    .filter_map(|name| indirect_fixture_definition(&chain, module, name))
                    .cloned(),
            );
        }
        for package in package.packages().values() {
            Self::collect_indirect_fixtures(package, &chain, fixtures);
        }
    }

    /// Compiles every test fixture graph before any fixture code executes.
    fn compile_test_plans(
        py: Python<'_>,
        package: &DiscoveredPackage,
        parents: &[&DiscoveredPackage],
        plans: &mut CompiledTestPlans,
        indirect_fixtures: &HashSet<QualifiedFunctionName>,
    ) {
        let mut child_parents = parents.to_vec();
        child_parents.push(package);

        for module in package.modules().values() {
            let mut shared_compiler = FixturePlanCompiler::new(
                &child_parents,
                module,
                package.path(),
                indirect_fixtures,
                &[],
            );
            let mut shared_plans = Vec::new();
            for test in module.test_functions() {
                if test.class_fixtures.is_empty() {
                    shared_plans.push((
                        test.name().to_string(),
                        PendingTestPlan::compile(py, test, &mut shared_compiler),
                    ));
                    continue;
                }
                let mut compiler = FixturePlanCompiler::new(
                    &child_parents,
                    module,
                    package.path(),
                    indirect_fixtures,
                    &test.class_fixtures,
                );
                let plan = PendingTestPlan::compile(py, test, &mut compiler);
                let needs_request =
                    test.required_fixtures().contains(&"request") || plan.needs_request(&compiler);
                if needs_request {
                    compiler.resolve_dynamic_fixtures(py);
                }
                let fixture_plan = Rc::new(compiler.finish(py));
                plans.insert(
                    (module.path().clone(), test.name().to_string()),
                    plan.finish(fixture_plan),
                );
            }
            let has_request = module
                .test_functions()
                .iter()
                .any(|test| test.required_fixtures().contains(&"request"));
            if has_request
                || shared_plans
                    .iter()
                    .any(|(_, plan)| plan.needs_request(&shared_compiler))
            {
                shared_compiler.resolve_dynamic_fixtures(py);
            }

            let fixture_plan = Rc::new(shared_compiler.finish(py));
            for (name, plan) in shared_plans {
                plans.insert(
                    (module.path().clone(), name),
                    plan.finish(Rc::clone(&fixture_plan)),
                );
            }
        }

        for child_package in package.packages().values() {
            Self::compile_test_plans(py, child_package, &child_parents, plans, indirect_fixtures);
        }
    }

    /// Executes all discovered tests and session-scoped fixture teardown.
    pub(crate) fn execute(&mut self, py: Python<'_>, session: &DiscoveredPackage) {
        if !self.validate_parametrization(session, &[]) {
            return;
        }

        let mut test_plans = HashMap::new();
        Self::collect_indirect_fixtures(session, &[], &mut self.indirect_fixtures);
        Self::compile_test_plans(py, session, &[], &mut test_plans, &self.indirect_fixtures);

        if let Err(error) =
            self.run_auto_use_fixtures(py, &[], session, session.path(), FixtureScope::Session)
        {
            self.register_error_package_tests(session, &error);
            return;
        }

        self.execute_ordered(py, session, &mut test_plans);
        self.report_scope_cleanup(py, ScopeKey::Session);
        self.finish_python_stdin_capture(py);
        self.finish_stdin_capture(py);
    }

    /// Starts the worker-wide file descriptor stdin guard on the first captured test.
    fn ensure_stdin_capture(&mut self, py: Python<'_>) {
        if self.stdin_capture.is_none() {
            match StdinCapture::start(py) {
                Ok(capture) => self.stdin_capture = Some(capture),
                Err(error) => tracing::warn!("failed to start stdin capture: {error}"),
            }
        }
        if let Some(capture) = &self.stdin_capture
            && let Err(error) = capture.activate(py)
        {
            tracing::warn!("failed to activate stdin capture: {error}");
        }
    }

    /// Starts the worker-wide Python stdin guard on the first captured test.
    fn ensure_python_stdin_capture(&mut self, py: Python<'_>) -> PyResult<()> {
        if self.python_stdin_capture.is_none() {
            self.python_stdin_capture = Some(PythonStdinCapture::start(py)?);
        }
        if let Some(capture) = &self.python_stdin_capture {
            capture.activate(py)?;
        }
        Ok(())
    }

    /// Restores Python's original stdin after all captured tests finish.
    fn finish_python_stdin_capture(&mut self, py: Python<'_>) {
        if let Some(capture) = self.python_stdin_capture.take()
            && let Err(error) = capture.finish(py)
        {
            tracing::warn!("failed to finish Python stdin capture: {error}");
        }
    }

    /// Restores the inherited file descriptor after all captured tests finish.
    fn finish_stdin_capture(&mut self, py: Python<'_>) {
        if let Some(capture) = self.stdin_capture.take()
            && let Err(error) = capture.finish(py)
        {
            tracing::warn!("failed to finish stdin capture: {error}");
        }
    }

    fn collect_test_contexts<'a>(
        package: &'a DiscoveredPackage,
        parents: &[&'a DiscoveredPackage],
        contexts: &mut Vec<TestContext<'a>>,
    ) {
        let mut child_parents = parents.to_vec();
        child_parents.push(package);
        for module in package.modules().values() {
            for test in module.test_functions() {
                contexts.push(TestContext {
                    package,
                    parents: parents.to_vec(),
                    module,
                    test,
                    class_owner: class_owner_for_test(test),
                    case_index: None,
                    order: contexts.len(),
                    rounds: 1,
                    batch: 1,
                    interleaved: false,
                });
            }
        }
        for child in package.packages().values() {
            Self::collect_test_contexts(child, &child_parents, contexts);
        }
    }

    fn ordered_test_contexts(session: &DiscoveredPackage) -> Vec<TestContext<'_>> {
        let mut discovered = Vec::new();
        Self::collect_test_contexts(session, &[], &mut discovered);
        let order = session.test_order();
        if order.is_empty() {
            return discovered;
        }
        let context_by_key = discovered
            .iter()
            .enumerate()
            .map(|(index, context)| {
                (
                    (
                        context.module.path().clone(),
                        context.test.name().function_name().to_owned(),
                    ),
                    index,
                )
            })
            .collect::<HashMap<_, _>>();
        let mut ordered = Vec::with_capacity(order.len());
        for (path, name, case_index) in order {
            if let Some(&index) = context_by_key.get(&(path.clone(), name.clone())) {
                let context = &discovered[index];
                ordered.push(TestContext {
                    package: context.package,
                    parents: context.parents.clone(),
                    module: context.module,
                    test: context.test,
                    class_owner: context.class_owner.clone(),
                    case_index: *case_index,
                    order: ordered.len(),
                    rounds: 1,
                    batch: 1,
                    interleaved: false,
                });
            }
        }
        ordered
    }

    fn execute_one_test<'a>(
        &mut self,
        py: Python<'_>,
        context: &TestContext<'a>,
        test_plans: &mut CompiledTestPlans,
        variant_iterators: &mut VariantIterators<'a>,
    ) -> bool
    where
        'settings: 'a,
    {
        let test = context.test;
        let key = (context.module.path().clone(), test.name().to_string());
        if !variant_iterators.contains_key(&key) {
            let Some(test_plan) = test_plans.remove(&key) else {
                return false;
            };
            variant_iterators.insert(
                key.clone(),
                TestVariantIterator::new(test, test_plan, self.context.claims()),
            );
        }
        let Some(iterator) = variant_iterators.get_mut(&key) else {
            return false;
        };
        if let Some(index) = context.case_index {
            let mut passed = true;
            let mut ran = false;
            for index in iterator.case_range(index) {
                let Some(variant) = iterator.next_case(index) else {
                    break;
                };
                ran = true;
                let variant_passed = self.execute_test_variant(py, variant);
                self.record_outcome(variant_passed);
                passed &= variant_passed;
                if self.max_fail_reached() {
                    break;
                }
            }
            return ran && passed;
        }
        let batch = if context.rounds > 1 {
            context.batch
        } else {
            usize::MAX
        };
        let mut passed = true;
        for variant in iterator.take(batch) {
            // Interleaved cases are generated for every value, including released ones.
            if context.interleaved && !self.owns_case(context, &variant) {
                continue;
            }
            let variant_passed = self.execute_test_variant(py, variant);
            self.record_outcome(variant_passed);
            passed &= variant_passed;
            if self.max_fail_reached() {
                break;
            }
        }
        passed
    }

    fn cleanup_finished_scopes(
        &mut self,
        py: Python<'_>,
        context: &TestContext<'_>,
        scopes: &mut ScopeLifetimeState,
    ) {
        if let Some(class) = &context.class_owner
            && let Some(remaining) = scopes.class_remaining.get_mut(class)
        {
            *remaining = remaining.saturating_sub(1);
            if *remaining == 0 && scopes.started_classes.remove(class) {
                self.finish_class(py, class, scopes);
                scopes.class_start_order.retain(|path| path != class);
            }
        }
        if let Some(remaining) = scopes.module_remaining.get_mut(context.module.path()) {
            *remaining = remaining.saturating_sub(1);
            if *remaining == 0 && scopes.started_modules.remove(context.module.path()) {
                self.report_scope_cleanup(py, ScopeKey::Module(context.module.path()));
                self.finish_unittest(py, context.module.path(), scopes);
                self.active_module = None;
                scopes
                    .module_start_order
                    .retain(|path| path != context.module.path());
            }
        }
        let mut package_chain = context.parents.clone();
        package_chain.push(context.package);
        for package in package_chain.into_iter().rev() {
            if let Some(remaining) = scopes.package_remaining.get_mut(package.path()) {
                *remaining = remaining.saturating_sub(1);
                if *remaining == 0 && scopes.started_packages.remove(package.path()) {
                    self.report_scope_cleanup(py, ScopeKey::Package(package.path()));
                    scopes
                        .package_start_order
                        .retain(|path| path != package.path());
                }
            }
        }
    }

    fn cleanup_all_started_scopes(&mut self, py: Python<'_>, scopes: &mut ScopeLifetimeState) {
        let classes = std::mem::take(&mut scopes.class_start_order);
        for class in classes.into_iter().rev() {
            self.finish_class(py, &class, scopes);
        }
        scopes.started_classes.clear();
        for module in std::mem::take(&mut scopes.module_start_order)
            .into_iter()
            .rev()
        {
            self.finish_unittest(py, &module, scopes);
            self.report_scope_cleanup(py, ScopeKey::Module(&module));
        }
        scopes.started_modules.clear();
        for package in scopes.package_start_order.drain(..).rev() {
            self.report_scope_cleanup(py, ScopeKey::Package(&package));
        }
        scopes.started_packages.clear();
        self.active_module = None;
    }

    /// Bring consumers of a scoped parameter together at its first use, keeping
    /// unrelated tests in order. Fixture names resolve within the current module.
    fn group_shared_fixtures(contexts: &mut [TestContext<'_>], plans: &CompiledTestPlans) {
        for module in contexts.chunk_by_mut(|a, b| a.module.path() == b.module.path()) {
            let mut first = HashMap::new();
            for context in module.iter_mut() {
                let key = (
                    context.module.path().clone(),
                    context.test.name().to_string(),
                );
                if let Some(schedule) = plans.get(&key).and_then(CompiledTestPlan::shared_schedule)
                {
                    let class = schedule
                        .axes
                        .iter()
                        .any(|(_, scope, _)| *scope == FixtureScope::Class)
                        .then(|| context.class_owner.clone())
                        .flatten();
                    context.order = *first
                        .entry((schedule.axes.clone(), class))
                        .or_insert(context.order);
                    context.rounds = schedule.rounds();
                    context.batch = schedule.batch;
                    context.interleaved = true;
                }
            }
            if !first.is_empty() {
                module.sort_by_key(|context| context.order);
            }
        }
    }

    fn start_class(
        py: Python<'_>,
        context: &TestContext<'_>,
        scopes: &mut ScopeLifetimeState,
        failed_classes: &mut HashMap<Utf8PathBuf, TestError>,
    ) -> Option<TestError> {
        let class = context.class_owner.as_ref()?;
        if !scopes.started_classes.insert(class.clone()) {
            return failed_classes.get(class).cloned();
        }
        scopes.class_start_order.push(class.clone());
        let class_object = context.test.class_object(py)?;
        if context.test.is_unittest() {
            Self::start_unittest(py, class, &class_object, scopes);
            return None;
        }
        match DiscoveredTestFunction::run_class_hook(py, class_object.bind(py), "setup_class") {
            Ok(_) => {
                scopes
                    .class_objects
                    .insert(class.clone(), class_object.clone_ref(py));
                None
            }
            Err(error) => {
                let test_error = class_hook_error(class, "setup_class", &error);
                failed_classes.insert(class.clone(), test_error.clone());
                Some(test_error)
            }
        }
    }

    /// Cache setup failures and skips so no later method runs in a broken scope.
    fn start_unittest(
        py: Python<'_>,
        path: &Utf8PathBuf,
        owner: &Py<PyAny>,
        scopes: &mut ScopeLifetimeState,
    ) {
        let result = py.import("karva._unittest").and_then(|adapter| {
            let scope = adapter.getattr("Scope")?.call1((owner,))?;
            scope.call_method0("start")?;
            Ok(scope.unbind())
        });
        match result {
            Ok(scope) => {
                scopes.unittest.insert(path.clone(), scope);
            }
            Err(error) => {
                let outcome = if is_skip_exception(py, &error) {
                    TestExecutionOutcome::Skipped {
                        reason: extract_skip_reason(py, &error),
                    }
                } else {
                    TestExecutionOutcome::error(Diagnostic::new(
                        "unittest-lifecycle",
                        Severity::Error,
                        format!("unittest setup failed for `{path}`: {error}"),
                    ))
                };
                scopes.blocked.insert(path.clone(), outcome);
            }
        }
    }

    fn finish_unittest(
        &mut self,
        py: Python<'_>,
        path: &Utf8PathBuf,
        scopes: &mut ScopeLifetimeState,
    ) {
        if let Some(scope) = scopes.unittest.remove(path)
            && let Err(error) = scope.call_method0(py, "finish")
        {
            self.state.add_run_diagnostic(Diagnostic::new(
                "unittest-lifecycle",
                Severity::Error,
                format!("unittest teardown failed for `{path}`: {error}"),
            ));
        }
    }

    fn finish_class(
        &mut self,
        py: Python<'_>,
        class: &Utf8PathBuf,
        scopes: &mut ScopeLifetimeState,
    ) {
        self.report_scope_cleanup(py, ScopeKey::Class(class));
        self.finish_unittest(py, class, scopes);
        let Some(class_object) = scopes.class_objects.remove(class) else {
            return;
        };
        if let Err(error) =
            DiscoveredTestFunction::run_class_hook(py, class_object.bind(py), "teardown_class")
        {
            self.state
                .add_run_diagnostic(class_hook_diagnostic(class, "teardown_class", &error));
        }
    }

    /// Executes the selected tests in scheduler order, preserving each fixture scope.
    fn execute_ordered(
        &mut self,
        py: Python<'_>,
        session: &DiscoveredPackage,
        test_plans: &mut CompiledTestPlans,
    ) -> bool {
        let contexts = if self.context.settings().test().failed_first {
            Self::ordered_test_contexts(session)
        } else {
            let mut contexts = Vec::new();
            Self::collect_test_contexts(session, &[], &mut contexts);
            if test_plans
                .values()
                .any(|plan| plan.shared_schedule().is_some())
            {
                Self::group_shared_fixtures(&mut contexts, test_plans);
            }
            contexts
        };
        let mut scopes = ScopeLifetimeState::new(&contexts);
        let mut failed_modules = HashMap::<Utf8PathBuf, TestError>::new();
        let mut failed_packages = HashMap::<Utf8PathBuf, TestError>::new();
        let mut failed_classes = HashMap::<Utf8PathBuf, TestError>::new();
        let mut variant_iterators = VariantIterators::new();
        let mut passed = true;

        // Keep the active scoped value alive across consumers. Advance each
        // iterator once per parameter without materializing the Cartesian product.
        let schedule = contexts
            .chunk_by(|a, b| a.order == b.order)
            .flat_map(|group| {
                let rounds = group.first().map_or(1, |item| item.rounds);
                (0..rounds).flat_map(move |round| {
                    group
                        .iter()
                        .map(move |context| (context, round + 1 == rounds))
                })
            });
        let mut active_package = None;
        let mut has_defaults = false;
        for (context, last_round) in schedule {
            if !self.start_test(context) {
                if last_round {
                    self.cleanup_finished_scopes(py, context, &mut scopes);
                }
                continue;
            }
            let mut package_error = None;
            let mut package_chain = context.parents.clone();
            package_chain.push(context.package);
            if active_package != Some(context.package.path()) {
                match request::set_option_defaults(py, &package_chain, has_defaults) {
                    Ok(active) => {
                        active_package = Some(context.package.path());
                        has_defaults = active;
                    }
                    Err(error) => package_error = Some(fixture::request_setup_error(&error)),
                }
            }
            for (index, package) in package_chain.iter().enumerate() {
                if let Some(error) = failed_packages.get(package.path()) {
                    package_error = Some(error.clone());
                    break;
                }
                if scopes.started_packages.insert(package.path().clone()) {
                    scopes.package_start_order.push(package.path().clone());
                    let result = self.run_auto_use_fixtures(
                        py,
                        &package_chain[..index],
                        *package,
                        package.path(),
                        FixtureScope::Package,
                    );
                    if let Err(error) = result {
                        failed_packages.insert(package.path().clone(), error.clone());
                        package_error = Some(error);
                        break;
                    }
                }
            }

            let module = context.module.path();
            if package_error.is_none() {
                self.active_module = Some(module.clone());
                if scopes.started_modules.insert(module.clone()) {
                    scopes.module_start_order.push(module.clone());
                    if let Some(owner) = &context.module.unittest_module {
                        Self::start_unittest(py, module, owner.as_any(), &mut scopes);
                    }
                    let mut parents = context.parents.clone();
                    parents.push(context.package);
                    if !scopes.blocked.contains_key(module)
                        && let Err(error) = self.run_auto_use_fixtures(
                            py,
                            &parents,
                            context.module,
                            context.package.path(),
                            FixtureScope::Module,
                        )
                    {
                        failed_modules.insert(module.clone(), error);
                    }
                }
            }

            let mut error = package_error.or_else(|| failed_modules.get(module).cloned());
            if error.is_none()
                && !scopes.blocked.contains_key(module)
                && context.class_owner.is_some()
            {
                let key = (module.clone(), context.test.name().to_string());
                if !test_plans
                    .get(&key)
                    .is_some_and(CompiledTestPlan::is_skipped)
                {
                    error = Self::start_class(py, context, &mut scopes, &mut failed_classes);
                }
            }
            let test_passed = if let Some(error) = error {
                self.claim_test(context.test);
                self.register_error_test(context.test, error);
                false
            } else if let Some(outcome) = scopes.blocked.get(module).or_else(|| {
                context
                    .class_owner
                    .as_ref()
                    .and_then(|class| scopes.blocked.get(class))
            }) {
                let skipped = matches!(outcome, TestExecutionOutcome::Skipped { .. });
                self.claim_test(context.test);
                self.context.register_test_case_result(
                    &QualifiedTestName::new(context.test.name().clone()),
                    outcome.clone(),
                    std::time::Duration::ZERO,
                    None,
                );
                self.record_outcome(skipped);
                skipped
            } else {
                self.execute_one_test(py, context, test_plans, &mut variant_iterators)
            };
            passed &= test_passed;
            if last_round {
                self.cleanup_finished_scopes(py, context, &mut scopes);
            }
            if self.max_fail_reached() {
                break;
            }
        }
        self.cleanup_all_started_scopes(py, &mut scopes);
        passed
    }
}

fn class_owner_for_test(test: &DiscoveredTestFunction) -> Option<Utf8PathBuf> {
    let (class, _) = test.name().function_name().split_once("::")?;
    Some(Utf8PathBuf::from(format!(
        "{}::{class}",
        test.name().module_path().path()
    )))
}

fn class_hook_diagnostic(class: &Utf8PathBuf, hook: &str, error: &PyErr) -> Diagnostic {
    Diagnostic::new(
        "class-lifecycle",
        Severity::Error,
        format!("Class `{class}` {hook} failed: {error}"),
    )
}

fn class_hook_error(class: &Utf8PathBuf, hook: &str, error: &PyErr) -> TestError {
    TestError::new(class_hook_diagnostic(class, hook, error))
}
