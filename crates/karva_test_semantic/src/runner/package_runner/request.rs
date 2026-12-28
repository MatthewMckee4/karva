//! Creates the read-only fixture context only for tests that need it.

use super::variant::VariantInput;
use crate::extensions::fixtures::{
    FixtureDependency, FixtureIdentity, FixtureScope, NormalizedFixture,
};
use crate::extensions::tags::parametrize::FixtureParameter;
use camino::Utf8Path;
use pyo3::prelude::*;
use pyo3::types::{PyAnyMethods, PyModule};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// Shared metadata for one invocation, including all indirect parameter values.
pub(super) struct RequestContext {
    names: RefCell<Vec<String>>,
    pub(super) indirect: HashMap<String, FixtureParameter>,
    node_name: String,
    nodeid: String,
    node_markers: Vec<Py<PyAny>>,
    class_node_name: Option<String>,
    class_nodeid: Option<String>,
    class_markers: Vec<Py<PyAny>>,
    module_nodeid: String,
    package_nodeid: String,
    module_markers: Vec<Py<PyAny>>,
    /// Finalizers registered through the function-level request object.
    pub(super) function_finalizers: FinalizerCallbacks,
}

/// Callbacks registered through the function-level `request` object.
pub(super) type FinalizerCallbacks = Rc<RefCell<Vec<Py<PyAny>>>>;

impl RequestContext {
    pub(super) fn new(
        py: Python<'_>,
        input: &VariantInput<'_>,
        cwd: &Utf8Path,
    ) -> PyResult<Rc<Self>> {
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
        let selector = input.test.name().function_name();
        let node_name = selector
            .rsplit_once("::")
            .map_or(selector, |(_, method)| method)
            .to_owned();
        let node_name = input
            .identity
            .node_id
            .as_ref()
            .map_or_else(|| node_name.clone(), |id| format!("{node_name}[{id}]"));
        let module_path = input.test.name().module_path().path().clone();
        let relative_module_path = module_path.strip_prefix(cwd).unwrap_or(&module_path);
        let module_nodeid = relative_module_path.as_str().replace('\\', "/");
        let package_nodeid = relative_module_path
            .parent()
            .filter(|parent| !parent.as_str().is_empty())
            .map_or_else(String::new, |parent| parent.as_str().replace('\\', "/"));
        let nodeid = format!(
            "{}::{selector}{}",
            module_nodeid,
            input
                .identity
                .node_id
                .as_ref()
                .map_or(String::new(), |id| format!("[{id}]"))
        );
        let (class_node_name, class_nodeid) = selector
            .rsplit_once("::")
            .map(|(class_selector, _)| {
                let class_name = class_selector
                    .rsplit_once("::")
                    .map_or(class_selector, |(_, name)| name)
                    .to_owned();
                (class_name, format!("{module_nodeid}::{class_selector}"))
            })
            .unzip();
        Ok(Rc::new(Self {
            names: RefCell::new(names),
            indirect: input.indirect.clone(),
            node_name,
            nodeid,
            node_markers: input
                .tags
                .marker_objects(py)?
                .into_iter()
                .chain(input.test.markers(py))
                .collect(),
            class_node_name,
            class_nodeid,
            class_markers: input.test.class_markers(py),
            module_nodeid,
            package_nodeid,
            module_markers: input.test.module_markers(py),
            function_finalizers: Rc::new(RefCell::new(Vec::new())),
        }))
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
        let (node_name, nodeid, node_markers) = self.node_for_scope(py, scope);
        let state = Py::new(
            py,
            FixtureRequestState {
                context: Rc::clone(self),
                owner,
                scope,
                finalizers: Rc::clone(&finalizers),
                node_name,
                nodeid,
                node_markers,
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

    fn node_for_scope(
        &self,
        py: Python<'_>,
        scope: FixtureScope,
    ) -> (String, String, Vec<Py<PyAny>>) {
        match scope {
            FixtureScope::Function => (
                self.node_name.clone(),
                self.nodeid.clone(),
                self.node_markers
                    .iter()
                    .map(|marker| marker.clone_ref(py))
                    .collect(),
            ),
            FixtureScope::Module => (
                self.module_nodeid
                    .rsplit('/')
                    .next()
                    .unwrap_or_default()
                    .to_owned(),
                self.module_nodeid.clone(),
                self.module_markers
                    .iter()
                    .map(|marker| marker.clone_ref(py))
                    .collect(),
            ),
            FixtureScope::Package => (
                self.package_nodeid
                    .rsplit('/')
                    .next()
                    .unwrap_or_default()
                    .to_owned(),
                self.package_nodeid.clone(),
                Vec::new(),
            ),
            FixtureScope::Class => match (&self.class_node_name, &self.class_nodeid) {
                (Some(name), Some(nodeid)) => (
                    name.clone(),
                    nodeid.clone(),
                    self.class_markers
                        .iter()
                        .map(|marker| marker.clone_ref(py))
                        .collect(),
                ),
                _ => (
                    self.node_name.clone(),
                    self.nodeid.clone(),
                    self.node_markers
                        .iter()
                        .map(|marker| marker.clone_ref(py))
                        .collect(),
                ),
            },
            FixtureScope::Session => (String::new(), String::new(), Vec::new()),
        }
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
    node_name: String,
    nodeid: String,
    node_markers: Vec<Py<PyAny>>,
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

    #[getter]
    fn node_name(&self) -> &str {
        &self.node_name
    }

    #[getter]
    fn nodeid(&self) -> &str {
        &self.nodeid
    }

    #[getter]
    fn node_markers(&self, py: Python<'_>) -> Vec<Py<PyAny>> {
        self.node_markers
            .iter()
            .map(|marker| marker.clone_ref(py))
            .collect()
    }

    fn add_finalizer(&self, finalizer: Py<PyAny>) {
        self.finalizers.borrow_mut().push(finalizer);
    }
}

fn request_module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    py.import("karva._fixtures.request")
}
