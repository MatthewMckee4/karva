//! Creates the read-only fixture context only for tests that need it.

use super::variant::VariantInput;
use crate::extensions::fixtures::{
    FixtureDependency, FixtureIdentity, FixtureScope, NormalizedFixture,
};
use crate::extensions::tags::parametrize::FixtureParameter;
use pyo3::prelude::*;
use pyo3::types::{PyAnyMethods, PyModule};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// Shared metadata for one invocation, including all indirect parameter values.
pub(super) struct RequestContext {
    names: RefCell<Vec<String>>,
    pub(super) indirect: HashMap<String, FixtureParameter>,
    pub(super) function_finalizers: FinalizerCallbacks,
}

/// Callbacks registered through the function-level `request` object.
pub(super) type FinalizerCallbacks = Rc<RefCell<Vec<Py<PyAny>>>>;

impl RequestContext {
    pub(super) fn new(input: &VariantInput<'_>) -> Rc<Self> {
        let plan = &input.fixtures.plan;
        let test = input.test;
        let mut names = input.params.keys().cloned().collect::<Vec<_>>();
        names.sort_unstable();
        let mut seen = HashSet::new();
        let mut pending = input
            .fixtures
            .auto_use
            .iter()
            .chain(&*input.fixtures.use_dependencies)
            .chain(&*input.fixtures.dependencies)
            .copied()
            .collect::<Vec<_>>();
        pending.reverse();
        while let Some(id) = pending.pop() {
            if !seen.insert(id) {
                continue;
            }
            let fixture = plan.fixture(id);
            names.push(fixture.function_name().to_owned());
            if fixture.takes_request() && !names.iter().any(|name| name == "request") {
                names.push("request".to_owned());
            }
            pending.extend(
                fixture
                    .dependencies()
                    .iter()
                    .rev()
                    .filter_map(FixtureDependency::fixture_id),
            );
        }
        if test.required_fixtures().contains(&"request")
            && !names.iter().any(|name| name == "request")
        {
            names.push("request".to_owned());
        }
        Rc::new(Self {
            names: RefCell::new(names),
            indirect: input.indirect.clone(),
            function_finalizers: Rc::new(RefCell::new(Vec::new())),
        })
    }

    pub(super) fn request(
        self: &Rc<Self>,
        py: Python<'_>,
        owner: Option<FixtureIdentity>,
        scope: FixtureScope,
        param: Option<&Py<PyAny>>,
        callbacks: Option<FinalizerCallbacks>,
    ) -> PyResult<(Py<PyAny>, FinalizerCallbacks)> {
        let finalizers = callbacks.unwrap_or_else(|| Rc::new(RefCell::new(Vec::new())));
        let state = Py::new(
            py,
            FixtureRequestState {
                context: Rc::clone(self),
                owner,
                scope,
                finalizers: Rc::clone(&finalizers),
            },
        )?;
        let request = request_module(py)?
            .getattr("FixtureRequest")?
            .call1((state,))?;
        if let Some(param) = param {
            request.setattr("param", param)?;
        }
        Ok((request.unbind(), finalizers))
    }

    pub(super) fn fixture_scope(&self, fixture: &NormalizedFixture) -> FixtureScope {
        self.indirect
            .get(fixture.function_name())
            .and_then(|param| param.scope)
            .unwrap_or_else(|| fixture.scope())
    }

    pub(super) fn record_fixture_name(&self, name: &str) {
        let mut names = self.names.borrow_mut();
        if !names.iter().any(|existing| existing == name) {
            names.push(name.to_owned());
        }
    }
}

/// Python backing state for a read-only fixture request.
#[pyclass(unsendable, module = "karva._karva", name = "_FixtureRequestState")]
pub struct FixtureRequestState {
    context: Rc<RequestContext>,
    owner: Option<FixtureIdentity>,
    scope: FixtureScope,
    finalizers: FinalizerCallbacks,
}

#[pymethods]
impl FixtureRequestState {
    #[getter]
    fn scope(&self) -> &'static str {
        self.scope.name()
    }

    #[getter]
    fn fixturename(&self) -> Option<&str> {
        self.owner
            .as_ref()
            .map(|owner| owner.name().function_name())
    }

    #[getter]
    fn fixturenames(&self) -> Vec<String> {
        self.context.names.borrow().clone()
    }

    fn add_finalizer(&self, finalizer: Py<PyAny>) {
        self.finalizers.borrow_mut().push(finalizer);
    }

    fn take_finalizers(&self, py: Python<'_>) -> Vec<Py<PyAny>> {
        self.finalizers
            .borrow_mut()
            .drain(..)
            .map(|finalizer| finalizer.clone_ref(py))
            .collect()
    }
}

fn request_module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    py.import("karva._fixtures.request")
}
