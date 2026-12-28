//! Fixture setup, caching, and teardown for package-runner scopes.

use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};
use std::sync::Arc;

use camino::{Utf8Path, Utf8PathBuf};
use karva_diagnostic::{Diagnostic, FixtureFailure, FixtureUsage, Severity, TestExecutionOutcome};
use pyo3::exceptions::{PyLookupError, PyRuntimeError};
use pyo3::prelude::*;
use pyo3::types::PyIterator;

use crate::diagnostic::{fixture_resolution_diagnostic, request_finalizer_diagnostic};
use crate::discovery::models::definition::FunctionDefinition;
use crate::extensions::fixtures::{
    Finalizer, FixtureDependency, FixtureId, FixtureIdentity, FixturePlan, FixtureScope,
    HasFixtures, NormalizedFixture,
};
use crate::extensions::tags::parametrize::FixtureParameter;
use crate::extensions::tags::skip::{extract_skip_reason, is_skip_exception};
use crate::runner::fixture_resolver::FixturePlanCompiler;
use crate::runner::scoped_storage::ScopeKey;
use crate::runner::{FixtureArguments, FixtureCache};
use crate::utils::{is_framework_execution_error, run_coroutine};
use crate::warnings::rescan_registries;

use super::PackageRunner;
use super::failure::TestError;
use super::outcome::function_body_started;
use super::request::{RequestContext, RequestGuard};

impl PackageRunner<'_, '_> {
    /// Resolves and runs auto-use fixtures at the start of one scope.
    ///
    /// `current` is the fixture provider for the scope: the session package,
    /// a test module, or a package. Resolution failures
    /// trigger cleanup for the partially initialized scope before returning.
    pub(super) fn run_auto_use_fixtures<'a>(
        &'a self,
        py: Python<'_>,
        parents: &'a [&'a crate::discovery::DiscoveredPackage],
        current: &'a (dyn HasFixtures<'a> + 'a),
        current_package: &'a Utf8Path,
        scope: FixtureScope,
    ) -> Result<(), TestError> {
        rescan_registries();
        let module_owner = self.active_module.clone();
        let scope_key = scope_key(scope, current_package, module_owner.as_deref(), None);
        let mut compiler = FixturePlanCompiler::new(
            parents,
            current,
            current_package,
            &self.indirect_fixtures,
            &[],
        );
        let mut auto_use_fixtures = match compiler.get_normalized_auto_use_fixtures(py, scope) {
            Ok(fixtures) => fixtures,
            Err(error) => {
                return Err(TestError::new(fixture_resolution_diagnostic(error))
                    .with_related(self.clean_up_scope(py, scope_key)));
            }
        };
        auto_use_fixtures.retain(|id| !compiler.fixture(*id).needs_test_context());
        let fixture_plan = compiler.finish(py);

        // Commit the preceding result before a broader-scope fixture can
        // terminate the worker. Empty scopes leave delivery to the next test
        // checkpoint, which combines both frames in one socket flush.
        if !auto_use_fixtures.is_empty() {
            self.context.flush_test_results();
        }
        let failures = self.fixtures.run_fixtures(
            py,
            &fixture_plan,
            &auto_use_fixtures,
            FixtureUsage::AutoUse,
            FixtureInputs {
                module_owner: module_owner.as_deref(),
                ..FixtureInputs::default()
            },
        );
        let Some(failures) = FixtureSetupError::from_vec(failures) else {
            return Ok(());
        };

        Err(failures
            .into_test_error(py, self.context.is_verbose())
            .with_related(self.clean_up_scope(py, scope_key)))
    }

    /// Runs function-scoped finalizers and clears their cached fixture values.
    pub(super) fn clean_up_test_attempt(
        &self,
        py: Python<'_>,
        function_finalizers: Option<&crate::runner::package_runner::request::FinalizerCallbacks>,
    ) -> Vec<Diagnostic> {
        let mut diagnostics = Vec::new();
        if let Some(finalizers) = function_finalizers {
            diagnostics.extend(run_request_finalizers(py, finalizers));
        }
        diagnostics.extend(self.clean_up_scope(py, ScopeKey::Function));
        diagnostics
    }

    /// Releases cached fixture instances in reverse setup order.
    fn clean_up_scope(&self, py: Python<'_>, scope: ScopeKey<'_>) -> Vec<Diagnostic> {
        let order = self.fixtures.cache.borrow_mut().take_order(scope);
        for fixture in order
            .into_iter()
            .rev()
            .filter_map(|fixture| fixture.upgrade())
        {
            self.fixtures.retire(py, &fixture);
        }
        self.fixtures.cache.borrow_mut().clear(scope);
        self.fixtures.cleanup_diagnostics.take()
    }

    /// Cleans one scope and promotes teardown failures to run diagnostics.
    pub(super) fn report_scope_cleanup(&mut self, py: Python<'_>, scope: ScopeKey<'_>) {
        rescan_registries();
        if self.fixtures.cache.borrow().has_values(scope) {
            self.context.flush_test_results();
        }
        for diagnostic in self.clean_up_scope(py, scope) {
            self.state.add_run_diagnostic(diagnostic);
        }
    }

    /// Builds test-call arguments and runs every function-scoped fixture group.
    pub(super) fn prepare_test_fixtures(
        &self,
        py: Python<'_>,
        input: &super::variant::VariantInput<'_>,
        test_instance: Option<&Py<PyAny>>,
        mut before_function_scope: Option<&mut dyn FnMut() -> bool>,
    ) -> PreparedFixtures {
        let fixture_plan = &input.fixtures.plan;
        let takes_request = input.test.required_fixtures().contains(&"request")
            && !input.params.contains_key("request");
        let uses_request = takes_request
            || !input.indirect.is_empty()
            || input
                .fixtures
                .dependencies
                .iter()
                .chain(&*input.fixtures.use_dependencies)
                .chain(&*input.fixtures.auto_use)
                .any(|id| fixture_plan.fixture(*id).needs_test_context());
        let request = if uses_request {
            match RequestContext::new(
                py,
                input,
                self.context.cwd(),
                &self.fixtures,
                self.active_module.as_deref(),
                input.class_owner.as_deref(),
                test_instance,
            ) {
                Ok(request) => Some(request),
                Err(error) => {
                    return PreparedFixtures {
                        function_arguments: FixtureArguments::default(),
                        setup_outcome: Some(request_setup_error(&error).into_outcome()),
                        function_finalizers: None,
                        request_guards: Vec::new(),
                    };
                }
            }
        } else {
            None
        };
        let active_request = request.as_ref();
        let fixture_inputs = FixtureInputs {
            module_owner: self.active_module.as_deref(),
            class_owner: input.class_owner.as_deref(),
            request: active_request,
            direct: Some(&input.params),
            test_instance,
        };
        let mut requests: Vec<_> = input
            .fixtures
            .auto_use
            .iter()
            .map(|&id| (id, FixtureUsage::AutoUse))
            .chain(
                input
                    .fixtures
                    .use_dependencies
                    .iter()
                    .map(|&id| (id, FixtureUsage::UseFixtures)),
            )
            .chain(
                input
                    .fixtures
                    .dependencies
                    .iter()
                    .map(|&id| (id, FixtureUsage::Required)),
            )
            .collect();
        let mut fixture_call_errors = Vec::new();
        let mut function_arguments = FixtureArguments::default();
        let mut setup_scopes_by_fixture = HashMap::new();

        // Run broader dependencies before function-scoped fixtures when method
        // hooks or autouse fixtures need a boundary. Keep the existing lazy
        // path for ordinary tests.
        let setup_scopes = if before_function_scope.is_some() || !input.fixtures.auto_use.is_empty()
        {
            FixtureScope::Function.scopes_above()
        } else {
            let has_function_auto_use = input.fixtures.auto_use.iter().any(|&id| {
                fixture_setup_order(
                    fixture_plan,
                    id,
                    active_request,
                    &mut setup_scopes_by_fixture,
                )
                .scope
                    == FixtureScope::Function
            });
            if has_function_auto_use {
                FixtureScope::Function.scopes_above()
            } else {
                &[FixtureScope::Function]
            }
        };
        for &scope in setup_scopes.iter().rev() {
            if scope == FixtureScope::Function {
                if !fixture_call_errors.is_empty() {
                    break;
                }
                if before_function_scope
                    .as_mut()
                    .is_some_and(|before| !before())
                {
                    return PreparedFixtures {
                        function_finalizers: request
                            .map(|request| Rc::clone(&request.function_finalizers)),
                        function_arguments: FixtureArguments::default(),
                        setup_outcome: None,
                        request_guards: Vec::new(),
                    };
                }
            }
            let mut pass = SetupPass {
                scope,
                visited: HashSet::new(),
                setup_scopes: &mut setup_scopes_by_fixture,
            };
            requests.retain(|&(id, usage)| {
                let fixture = fixture_plan.fixture(id);
                let run_request = scope == FixtureScope::Function
                    || fixture_setup_order(fixture_plan, id, active_request, pass.setup_scopes)
                        .scope
                        == scope;
                let result = if run_request {
                    self.fixtures
                        .run_fixture(py, fixture_plan, id, fixture_inputs)
                        .map(|value| {
                            if fixture.function_name() == "anyio_backend" {
                                function_arguments.anyio_backend = Some(value.clone_ref(py));
                            }
                            if usage == FixtureUsage::Required {
                                function_arguments
                                    .insert(fixture.function_name().to_string(), value);
                            }
                        })
                } else {
                    self.fixtures.prepare_dependencies_at_scope(
                        py,
                        fixture_plan,
                        id,
                        &mut pass,
                        fixture_inputs,
                    )
                };
                if let Err(error) = result {
                    fixture_call_errors.push(PreparedFixtureFailure::new(
                        fixture.function_name(),
                        usage,
                        error,
                    ));
                    return false;
                }
                !run_request
            });
        }

        for (name, value) in &input.params {
            if name == "anyio_backend" {
                function_arguments.anyio_backend = Some(value.clone_ref(py));
            }
            if input.test.accepts_parameter(name) {
                function_arguments.insert(name.clone(), value.clone_ref(py));
            }
        }

        let mut request_guards = Vec::new();
        let test_request = if takes_request && let Some(request) = &request {
            request
                .request(
                    py,
                    None,
                    FixtureScope::Function,
                    None,
                    Some(Rc::clone(&request.function_finalizers)),
                )
                .map(|(value, guard, _)| {
                    request_guards.push(guard);
                    function_arguments.insert("request".to_owned(), value);
                })
        } else {
            Ok(())
        };
        let setup_outcome = match test_request {
            Err(error) => Some(request_setup_error(&error).into_outcome()),
            Ok(()) => FixtureSetupError::from_vec(fixture_call_errors).map(|error| {
                error.into_setup_outcome(py, &input.indirect, self.context.is_verbose())
            }),
        };
        PreparedFixtures {
            function_arguments,
            setup_outcome,
            function_finalizers: request.map(|request| Rc::clone(&request.function_finalizers)),
            request_guards,
        }
    }
}

/// Scope caches and active setup stack for this worker.
#[derive(Default)]
pub(super) struct FixtureRuntime {
    cache: RefCell<FixtureCache>,
    active: RefCell<Vec<FixtureSetup>>,
    cleanup_diagnostics: RefCell<Vec<Diagnostic>>,
}

struct FixtureSetup {
    identity: FixtureIdentity,
    dependencies: Vec<Rc<FixtureInstance>>,
}

/// One cached setup result and the dependency edges governing its teardown.
pub(in crate::runner) struct FixtureInstance {
    identity: FixtureIdentity,
    scope: FixtureScope,
    package_owner: Utf8PathBuf,
    module_owner: Option<Utf8PathBuf>,
    class_owner: Option<Utf8PathBuf>,
    parameter: Option<FixtureParameter>,
    result: Result<Py<PyAny>, Box<FixtureCallError>>,
    has_parameters: bool,
    finalizer: RefCell<Option<Finalizer>>,
    request_guards: Vec<Rc<RequestGuard>>,
    dependencies: Vec<Weak<Self>>,
    dependents: RefCell<Vec<Weak<Self>>>,
    retired: Cell<bool>,
}

impl FixtureInstance {
    pub(in crate::runner) fn identity(&self) -> &FixtureIdentity {
        &self.identity
    }

    pub(in crate::runner) fn scope_key(&self) -> ScopeKey<'_> {
        scope_key(
            self.scope,
            &self.package_owner,
            self.module_owner.as_deref(),
            self.class_owner.as_deref(),
        )
    }

    /// A different case can invalidate a fixture through a transitive dynamic dependency.
    fn matches_parameters(&self, py: Python<'_>, request: Option<&RequestContext>) -> bool {
        if !self.has_parameters && request.is_none_or(|request| request.indirect.is_empty()) {
            return true;
        }
        let name = self.identity.name().function_name();
        let parameter = request.and_then(|request| request.indirect.get(name));
        let matches = match (self.parameter.as_ref(), parameter) {
            (None, None) => true,
            (Some(left), Some(right)) => {
                left.scope == right.scope && left.value.bind(py).is(right.value.bind(py))
            }
            _ => false,
        };
        matches
            && self.dependencies.iter().all(|dependency| {
                dependency
                    .upgrade()
                    .is_some_and(|dependency| dependency.matches_parameters(py, request))
            })
    }

    #[expect(clippy::result_large_err)]
    fn value(&self, py: Python<'_>) -> Result<Py<PyAny>, FixtureCallError> {
        self.result
            .as_ref()
            .map(|value| value.clone_ref(py))
            .map_err(|error| error.clone_ref(py))
    }
}

impl FixtureRuntime {
    fn retire(&self, py: Python<'_>, fixture: &FixtureInstance) {
        if fixture.retired.replace(true) {
            return;
        }
        let dependents = fixture.dependents.take();
        for dependent in dependents
            .into_iter()
            .rev()
            .filter_map(|dependent| dependent.upgrade())
        {
            self.retire(py, &dependent);
        }
        let finalizer = fixture.finalizer.take();
        if let Some(finalizer) = finalizer {
            let diagnostics = finalizer.run(py);
            self.cleanup_diagnostics.borrow_mut().extend(diagnostics);
        }
        for guard in &fixture.request_guards {
            guard.deactivate();
        }
        self.cache.borrow_mut().remove(fixture);
    }

    fn remember_dependency(&self, fixture: &Rc<FixtureInstance>) {
        if let Some(parent) = self.active.borrow_mut().last_mut()
            && !parent
                .dependencies
                .iter()
                .any(|dependency| Rc::ptr_eq(dependency, fixture))
        {
            parent.dependencies.push(Rc::clone(fixture));
        }
    }

    /// Prepares only dependencies at the current setup scope.
    #[expect(clippy::result_large_err)]
    fn prepare_dependencies_at_scope(
        &self,
        py: Python<'_>,
        plan: &FixturePlan,
        id: FixtureId,
        pass: &mut SetupPass<'_>,
        inputs: FixtureInputs<'_>,
    ) -> Result<(), FixtureCallError> {
        let request = inputs.request;
        let fixture = plan.fixture(id);
        let effective_scope = fixture_scope(fixture, request);
        match fixture_setup_order(plan, id, request, pass.setup_scopes)
            .scope
            .cmp(&pass.scope)
        {
            Ordering::Equal => return self.run_fixture(py, plan, id, inputs).map(drop),
            Ordering::Greater => return Ok(()),
            Ordering::Less => {}
        }
        if pass.visited.contains(&id)
            || (request.is_none_or(|request| request.indirect.is_empty())
                && fixture.broadest_scope < pass.scope)
        {
            return Ok(());
        }
        let key = scope_key(
            effective_scope,
            fixture.package_owner(),
            inputs.module_owner,
            inputs.class_owner,
        );
        if self
            .cache
            .borrow()
            .get(fixture.identity(), key)
            .is_some_and(|cached| cached.matches_parameters(py, request.map(Rc::as_ref)))
        {
            return Ok(());
        }
        for dependency in fixture.dependencies() {
            if !effective_scope.can_use(dependency.scope(plan)) {
                // Full setup reports the mismatch before evaluating later arguments.
                break;
            }
            if let Some(id) = dependency.fixture_id() {
                self.prepare_dependencies_at_scope(py, plan, id, pass, inputs)
                    .map_err(|error| error.with_dependent(fixture))?;
                if !fixture_setup_order(plan, id, request, pass.setup_scopes).compatible {
                    break;
                }
            }
        }
        pass.visited.insert(id);
        Ok(())
    }

    /// Runs one fixture. Cache borrows end before entering user Python.
    #[expect(clippy::result_large_err)]
    pub(super) fn run_fixture(
        &self,
        py: Python<'_>,
        fixture_plan: &FixturePlan,
        fixture_id: FixtureId,
        inputs: FixtureInputs<'_>,
    ) -> Result<Py<PyAny>, FixtureCallError> {
        let request = inputs.request;
        let module_owner = inputs.module_owner;
        let fixture = fixture_plan.fixture(fixture_id);
        let effective_scope = fixture_scope(fixture, request);
        let scope = scope_key(
            effective_scope,
            fixture.package_owner(),
            module_owner,
            inputs.class_owner,
        );
        let parameter = request.and_then(|request| request.indirect.get(fixture.function_name()));
        if fixture.parameters.is_some() && parameter.is_none() {
            let message = format!(
                "fixture '{}' has no parameter defined for this test",
                fixture.function_name()
            );
            return Err(FixtureCallError::new(
                fixture,
                PyLookupError::new_err(message),
                FixtureArguments::default(),
            ));
        }
        let cached = self.cache.borrow().get(fixture.identity(), scope);
        if let Some(cached) = cached {
            if cached.matches_parameters(py, request.map(Rc::as_ref)) {
                self.remember_dependency(&cached);
                let value = cached.value(py)?;
                if let Some(request) = request {
                    request.record_fixture_name(fixture.function_name());
                }
                return Ok(value);
            }
            self.retire(py, &cached);
        }
        if request.is_some()
            && self
                .active
                .borrow()
                .iter()
                .any(|active| &active.identity == fixture.identity())
        {
            let message = format!(
                "recursive dependency involving fixture '{}'",
                fixture.function_name()
            );
            return Err(FixtureCallError::new(
                fixture,
                PyLookupError::new_err(message),
                FixtureArguments::default(),
            ));
        }

        self.active.borrow_mut().push(FixtureSetup {
            identity: fixture.identity().clone(),
            dependencies: Vec::new(),
        });
        let mut finalizer = None;
        let mut request_guards = Vec::new();
        let result = self.call_fixture(
            py,
            fixture_plan,
            fixture,
            inputs,
            &mut finalizer,
            &mut request_guards,
        );
        let dependencies = self
            .active
            .borrow_mut()
            .pop()
            .map_or_else(Vec::new, |setup| setup.dependencies);
        if result.is_err() && finalizer.is_none() && parameter.is_none() {
            return result;
        }
        let instance = Rc::new(FixtureInstance {
            identity: fixture.identity().clone(),
            scope: effective_scope,
            package_owner: fixture.package_owner().to_path_buf(),
            module_owner: if effective_scope == FixtureScope::Module {
                module_owner.map(Utf8Path::to_path_buf)
            } else {
                None
            },
            class_owner: if effective_scope == FixtureScope::Class {
                inputs.class_owner.map(Utf8Path::to_path_buf)
            } else {
                None
            },
            parameter: parameter.cloned(),
            result: result.map_err(Box::new),
            has_parameters: parameter.is_some()
                || dependencies.iter().any(|item| item.has_parameters),
            finalizer: RefCell::new(finalizer),
            request_guards,
            dependencies: dependencies.iter().map(Rc::downgrade).collect(),
            dependents: RefCell::default(),
            retired: Cell::new(false),
        });
        if effective_scope != FixtureScope::Function {
            for dependency in dependencies {
                let mut dependents = dependency.dependents.borrow_mut();
                dependents.retain(|dependent| dependent.strong_count() != 0);
                dependents.push(Rc::downgrade(&instance));
            }
        }
        self.cache.borrow_mut().insert(&instance);
        self.remember_dependency(&instance);
        let value = instance.value(py)?;
        if let Some(request) = request {
            request.record_fixture_name(fixture.function_name());
        }
        Ok(value)
    }

    #[expect(clippy::result_large_err)]
    fn call_fixture(
        &self,
        py: Python<'_>,
        fixture_plan: &FixturePlan,
        fixture: &NormalizedFixture,
        inputs: FixtureInputs<'_>,
        finalizer: &mut Option<Finalizer>,
        request_guards: &mut Vec<Rc<RequestGuard>>,
    ) -> Result<Py<PyAny>, FixtureCallError> {
        let request = inputs.request;
        let mut arguments = Vec::new();
        let scope = fixture_scope(fixture, request);
        for dependency in fixture.dependencies() {
            let dependency_scope = dependency.scope(fixture_plan);
            let (kind, name) = match dependency {
                FixtureDependency::Fixture(id) => {
                    ("fixture", fixture_plan.fixture(*id).function_name())
                }
                FixtureDependency::Parameter(name) => ("parameter", name.as_ref()),
            };
            if !scope.can_use(dependency_scope) {
                let message = format!(
                    "ScopeMismatch: {}-scoped fixture '{}' cannot access {}-scoped {kind} '{name}'",
                    scope.name(),
                    fixture.function_name(),
                    dependency_scope.name(),
                );
                return Err(FixtureCallError::new(
                    fixture,
                    PyLookupError::new_err(message),
                    FixtureArguments::from_fixture_values(arguments),
                ));
            }
            let value = match dependency {
                FixtureDependency::Fixture(id) => self
                    .run_fixture(py, fixture_plan, *id, inputs)
                    .map_err(|error| error.with_dependent(fixture))?,
                FixtureDependency::Parameter(_) => {
                    let Some(value) = inputs.direct.and_then(|direct| direct.get(name)) else {
                        return Err(FixtureCallError::new(
                            fixture,
                            PyLookupError::new_err(format!("parameter '{name}' is unavailable")),
                            FixtureArguments::from_fixture_values(arguments),
                        ));
                    };
                    value.clone_ref(py)
                }
            };
            arguments.push((name, value));
        }

        let mut request_callbacks = None;
        let result = (|| {
            if fixture.takes_request()
                && let Some(request) = request
            {
                let (value, guard, callbacks) = request.request(
                    py,
                    Some(fixture.identity().clone()),
                    request.fixture_scope(fixture),
                    request
                        .indirect
                        .get(fixture.function_name())
                        .map(|param| param.value.as_ref()),
                    None,
                )?;
                request_guards.push(guard);
                request_callbacks = Some(callbacks);
                arguments.push(("request", value));
            }
            let method_instance = if fixture.is_method {
                if fixture.method_instance.is_none() {
                    fixture
                        .method_class
                        .as_ref()
                        .map(|class| class.clone_ref(py))
                } else if scope == FixtureScope::Function {
                    inputs.test_instance.map(|instance| instance.clone_ref(py))
                } else {
                    let Some(class) = fixture.method_class.as_ref() else {
                        return Err(PyRuntimeError::new_err(format!(
                            "class fixture '{}' has no owning test class",
                            fixture.function_name()
                        )));
                    };
                    let Some(cell) = fixture.method_instance.as_ref() else {
                        return Err(PyRuntimeError::new_err(format!(
                            "class fixture '{}' has no retained instance",
                            fixture.function_name()
                        )));
                    };
                    let mut retained = cell.borrow_mut();
                    Some(if let Some(instance) = retained.as_ref() {
                        instance.clone_ref(py)
                    } else {
                        let instance = class.call0(py)?;
                        *retained = Some(instance.clone_ref(py));
                        instance
                    })
                }
            } else {
                None
            };
            let result = fixture.call(py, &arguments, method_instance.as_ref())?;
            get_value_and_generator(py, fixture, result)
        })();
        let (value, generator) = match result {
            Ok((value, generator)) => (Ok(value), generator),
            Err(error) => (Err(error), None),
        };
        if generator.is_some() || request_callbacks.is_some() {
            *finalizer = Some(Finalizer {
                generator,
                is_async: fixture.statement().is_async && fixture.anyio.is_none(),
                definition: Rc::clone(fixture.definition()),
                callbacks: request_callbacks,
            });
        }
        value.map_err(|error| {
            FixtureCallError::new(
                fixture,
                error,
                FixtureArguments::from_fixture_values(arguments),
            )
        })
    }

    /// Runs fixtures whose values are not passed to the test call.
    fn run_fixtures(
        &self,
        py: Python<'_>,
        fixture_plan: &FixturePlan,
        fixture_ids: &[FixtureId],
        usage: FixtureUsage,
        inputs: FixtureInputs<'_>,
    ) -> Vec<PreparedFixtureFailure> {
        fixture_ids
            .iter()
            .filter_map(|fixture_id| {
                let error = self
                    .run_fixture(py, fixture_plan, *fixture_id, inputs)
                    .err()?;
                Some(PreparedFixtureFailure::new(
                    fixture_plan.fixture(*fixture_id).function_name(),
                    usage,
                    error,
                ))
            })
            .collect()
    }
}

/// Runs test-level request callbacks in reverse registration order.
fn run_request_finalizers(
    py: Python<'_>,
    callbacks: &crate::runner::package_runner::request::FinalizerCallbacks,
) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    while let Some(callback) = { callbacks.borrow_mut().pop() } {
        if let Err(error) = callback.bind(py).call0() {
            diagnostics.push(request_finalizer_diagnostic(py, &error));
        }
    }
    diagnostics
}

/// Case values and lifetime context shared by one fixture setup traversal.
#[derive(Clone, Copy, Default)]
pub(super) struct FixtureInputs<'a> {
    pub(super) module_owner: Option<&'a Utf8Path>,
    pub(super) class_owner: Option<&'a Utf8Path>,
    pub(super) request: Option<&'a Rc<RequestContext>>,
    pub(super) direct: Option<&'a HashMap<String, Arc<Py<PyAny>>>>,
    pub(super) test_instance: Option<&'a Py<PyAny>>,
}

pub(super) fn request_setup_error(error: &PyErr) -> TestError {
    TestError::new(Diagnostic::new(
        "fixture-request",
        Severity::Error,
        format!("Failed to initialize fixture request: {error}"),
    ))
}

/// Shared traversal state for one pass through the fixture graph.
struct SetupPass<'a> {
    scope: FixtureScope,
    visited: HashSet<FixtureId>,
    setup_scopes: &'a mut HashMap<FixtureId, SetupOrder>,
}

/// Earliest setup pass and whether scope validation can reach later siblings.
#[derive(Clone, Copy)]
struct SetupOrder {
    scope: FixtureScope,
    compatible: bool,
}

fn fixture_setup_order(
    plan: &FixturePlan,
    id: FixtureId,
    request: Option<&Rc<RequestContext>>,
    orders: &mut HashMap<FixtureId, SetupOrder>,
) -> SetupOrder {
    let fixture = plan.fixture(id);
    let mut order = SetupOrder {
        scope: fixture_scope(fixture, request),
        compatible: true,
    };
    if request.is_none() || !fixture.needs_test_context() {
        return order;
    }
    if let Some(order) = orders.get(&id) {
        return *order;
    }

    let effective = order.scope;
    for dependency in fixture.dependencies() {
        if !effective.can_use(dependency.scope(plan)) {
            order.compatible = false;
            break;
        }
        if let Some(id) = dependency.fixture_id() {
            let dependency = fixture_setup_order(plan, id, request, orders);
            order.scope = order.scope.min(dependency.scope);
            if !dependency.compatible {
                order.compatible = false;
                break;
            }
        }
    }
    orders.insert(id, order);
    order
}

fn fixture_scope(
    fixture: &NormalizedFixture,
    request: Option<&Rc<RequestContext>>,
) -> FixtureScope {
    request.map_or_else(|| fixture.scope(), |request| request.fixture_scope(fixture))
}

fn scope_key<'a>(
    scope: FixtureScope,
    package_owner: &'a Utf8Path,
    module_owner: Option<&'a Utf8Path>,
    class_owner: Option<&'a Utf8Path>,
) -> ScopeKey<'a> {
    match scope {
        FixtureScope::Session => ScopeKey::Session,
        FixtureScope::Package => ScopeKey::Package(package_owner),
        FixtureScope::Module => ScopeKey::Module(module_owner.map_or(package_owner, |path| path)),
        FixtureScope::Class => class_owner.map_or(ScopeKey::Function, ScopeKey::Class),
        FixtureScope::Function => ScopeKey::Function,
    }
}

/// Fixture state prepared for one test attempt.
pub(super) struct PreparedFixtures {
    /// Keyword arguments passed to the Python test function.
    pub(super) function_arguments: FixtureArguments,
    /// A terminal setup outcome prevents the test body from running.
    pub(super) setup_outcome: Option<TestExecutionOutcome>,
    pub(super) function_finalizers:
        Option<crate::runner::package_runner::request::FinalizerCallbacks>,
    pub(super) request_guards: Vec<Rc<RequestGuard>>,
}

/// Raw fixture call error paired with its relationship to the blocked test.
struct PreparedFixtureFailure {
    /// Python call failure and source context for diagnostic rendering.
    error: FixtureCallError,

    /// Requested fixture and dependency chain exposed to result consumers.
    fixture_failure: FixtureFailure,
}

/// One or more fixture failures from a single setup phase.
///
/// Splitting the first failure from the remainder makes the primary diagnostic
/// invariant explicit and removes unchecked indexing from error reporting.
struct FixtureSetupError {
    /// Failure promoted to the primary diagnostic.
    first: PreparedFixtureFailure,

    /// Additional failures produced during the same setup phase.
    related: Vec<PreparedFixtureFailure>,
}

impl FixtureSetupError {
    fn from_vec(failures: Vec<PreparedFixtureFailure>) -> Option<Self> {
        let mut failures = failures.into_iter();
        Some(Self {
            first: failures.next()?,
            related: failures.collect(),
        })
    }

    /// Renders raw Python failures into one test-owned execution error.
    fn into_test_error(self, py: Python<'_>, verbose: bool) -> TestError {
        let (diagnostic, fixture_failure) = render_fixture_failure(py, self.first, verbose);
        let mut related = Vec::with_capacity(self.related.len());
        let mut fixture_failures = Vec::with_capacity(self.related.len() + 1);
        fixture_failures.push(fixture_failure);
        for failure in self.related {
            let (diagnostic, fixture_failure) = render_fixture_failure(py, failure, verbose);
            related.push(diagnostic);
            fixture_failures.push(fixture_failure);
        }
        TestError::from_fixture_failures(diagnostic, related, fixture_failures)
    }

    /// Classify before rendering diagnostics, while Python exception types are available.
    fn into_setup_outcome(
        self,
        py: Python<'_>,
        parameters: &HashMap<String, FixtureParameter>,
        verbose: bool,
    ) -> TestExecutionOutcome {
        let failure = &self.first.error;
        let error = &failure.error;
        if self.related.is_empty() {
            if is_skip_exception(py, error) {
                return TestExecutionOutcome::Skipped {
                    reason: extract_skip_reason(py, error),
                };
            }
            if let Some(policy) = parameters
                .get(&failure.fixture_name)
                .and_then(|parameter| parameter.setup_xfail.as_ref())
                && policy.matches(py, error)
                && !is_framework_execution_error(py, error)
                && function_body_started(py, error, failure.definition.statement().name.as_str())
                    .unwrap_or(false)
            {
                return TestExecutionOutcome::ExpectedFailure {
                    reason: policy.reason(),
                };
            }
        }
        self.into_test_error(py, verbose).into_outcome()
    }
}

impl PreparedFixtureFailure {
    fn new(requested_fixture: &str, usage: FixtureUsage, error: FixtureCallError) -> Self {
        let mut dependency_chain = vec![requested_fixture.to_string()];
        dependency_chain.extend(
            error
                .dependency_chain
                .iter()
                .rev()
                .map(|entry| entry.name.clone())
                .filter(|name| name != requested_fixture),
        );
        if dependency_chain
            .last()
            .is_none_or(|name| name != &error.fixture_name)
        {
            dependency_chain.push(error.fixture_name.clone());
        }
        Self {
            fixture_failure: FixtureFailure::new(
                requested_fixture.to_string(),
                usage,
                dependency_chain,
            ),
            error,
        }
    }
}

fn render_fixture_failure(
    py: Python<'_>,
    failure: PreparedFixtureFailure,
    verbose: bool,
) -> (Diagnostic, FixtureFailure) {
    (
        crate::diagnostic::fixture_failure_diagnostic(py, failure.error, verbose),
        failure.fixture_failure,
    )
}

/// Failure raised while preparing or calling a fixture.
pub struct FixtureCallError {
    /// Name of the fixture that directly failed.
    pub(crate) fixture_name: String,
    /// Python exception raised by fixture setup.
    pub(crate) error: PyErr,
    /// Immutable fixture identity, syntax, and source.
    pub(crate) definition: Rc<FunctionDefinition>,
    /// Arguments already prepared for the failing fixture.
    pub(crate) arguments: FixtureArguments,
    /// Intermediate fixtures between the requested fixture and failing fixture.
    ///
    /// Entries are appended bottom-up while the error unwinds.
    pub(crate) dependency_chain: Vec<FixtureChainEntry>,
}

/// Intermediate fixture in a dependency path leading to a setup failure.
#[derive(Clone)]
pub struct FixtureChainEntry {
    /// Fixture name shown in dependency diagnostics.
    pub(crate) name: String,
    /// Immutable fixture identity, syntax, and source.
    pub(crate) definition: Rc<FunctionDefinition>,
}

impl FixtureCallError {
    fn new(fixture: &NormalizedFixture, error: PyErr, arguments: FixtureArguments) -> Self {
        Self {
            fixture_name: fixture.function_name().to_string(),
            error,
            definition: Rc::clone(fixture.definition()),
            arguments,
            dependency_chain: Vec::new(),
        }
    }

    fn clone_ref(&self, py: Python<'_>) -> Self {
        Self {
            fixture_name: self.fixture_name.clone(),
            error: self.error.clone_ref(py),
            definition: Rc::clone(&self.definition),
            arguments: self.arguments.clone_ref(py),
            dependency_chain: self.dependency_chain.clone(),
        }
    }

    #[must_use]
    fn with_dependent(mut self, fixture: &NormalizedFixture) -> Self {
        self.dependency_chain.push(FixtureChainEntry {
            name: fixture.function_name().to_string(),
            definition: Rc::clone(fixture.definition()),
        });
        self
    }
}

/// Advances generator setup to its first yield, retaining the generator for teardown.
fn get_value_and_generator(
    py: Python<'_>,
    fixture: &NormalizedFixture,
    fixture_call_result: Py<PyAny>,
) -> PyResult<(Py<PyAny>, Option<Py<PyAny>>)> {
    if fixture.is_generator && fixture.statement().is_async && fixture.anyio.is_none() {
        let anext_coroutine = fixture_call_result.bind(py).call_method0("__anext__")?;
        let value = run_coroutine(py, anext_coroutine.unbind())?;
        Ok((value, Some(fixture_call_result)))
    } else if fixture.is_generator || fixture.anyio.is_some() {
        let mut iterator = fixture_call_result
            .bind(py)
            .cast::<PyIterator>()
            .map_err(|_| {
                pyo3::exceptions::PyTypeError::new_err(format!(
                    "Generator fixture `{}` did not return an iterator",
                    fixture.function_name(),
                ))
            })?
            .clone();
        let value = iterator.next().transpose()?.ok_or_else(|| {
            pyo3::exceptions::PyRuntimeError::new_err("Generator fixture yielded no value")
        })?;
        Ok((value.unbind(), Some(fixture_call_result)))
    } else {
        Ok((fixture_call_result, None))
    }
}
