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
}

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
        })
    }

    pub(super) fn request(
        self: &Rc<Self>,
        py: Python<'_>,
        owner: Option<FixtureIdentity>,
        scope: FixtureScope,
        param: Option<&Py<PyAny>>,
    ) -> PyResult<Py<PyAny>> {
        let state = Py::new(
            py,
            FixtureRequestState {
                context: Rc::clone(self),
                owner,
                scope,
            },
        )?;
        let request = request_module(py)?
            .getattr("FixtureRequest")?
            .call1((state,))?;
        if let Some(param) = param {
            request.setattr("param", param)?;
        }
        Ok(request.unbind())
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
}

pub(super) fn lookup_error(py: Python<'_>, message: &str) -> PyErr {
    request_module(py)
        .and_then(|module| module.getattr("_lookup_error"))
        .and_then(|class| class.call1((message,)))
        .map_or_else(|error| error, PyErr::from_value)
}

fn request_module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    py.import("karva._fixtures.request")
}
