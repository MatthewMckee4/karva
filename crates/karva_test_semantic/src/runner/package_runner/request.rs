//! Creates the read-only fixture context only for tests that need it.

use super::fixture::{FixtureInputs, FixtureRuntime};
use super::variant::VariantInput;
use crate::discovery::DiscoveredPackage;
use crate::extensions::fixtures::{
    FixtureDependency, FixtureIdentity, FixtureScope, NormalizedFixture,
};
use crate::extensions::tags::parametrize::FixtureParameter;
use camino::{Utf8Path, Utf8PathBuf};
use karva_collector::{OptionDefault, option_defaults};
use pyo3::prelude::*;
use pyo3::types::{PyAnyMethods, PyDict, PyModule};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};
use std::sync::Arc;

/// Shared metadata for one invocation, including all indirect parameter values.
pub(super) struct RequestContext {
    names: RefCell<Vec<String>>,
    pub(super) indirect: HashMap<String, FixtureParameter>,
    node_name: String,
    nodeid: String,
    node_markers: Vec<Py<PyAny>>,
    test_class: Option<Py<PyAny>>,
    class_node_name: Option<String>,
    class_nodeid: Option<String>,
    class_markers: Vec<Py<PyAny>>,
    module_nodeid: String,
    package_nodeid: String,
    module_markers: Vec<Py<PyAny>>,
    /// Finalizers registered through the function-level request object.
    pub(super) function_finalizers: FinalizerCallbacks,
    runtime: Weak<FixtureRuntime>,
    plan: Rc<crate::extensions::fixtures::FixturePlan>,
    module_owner: Option<Utf8PathBuf>,
    class_owner: Option<Utf8PathBuf>,
    test_instance: Option<Py<PyAny>>,
    direct: HashMap<String, Arc<Py<PyAny>>>,
}

/// Callbacks registered through the function-level `request` object.
pub(super) type FinalizerCallbacks = Rc<RefCell<Vec<Py<PyAny>>>>;

impl RequestContext {
    pub(super) fn new(
        py: Python<'_>,
        input: &VariantInput<'_>,
        cwd: &Utf8Path,
        runtime: &Rc<FixtureRuntime>,
        module_owner: Option<&Utf8Path>,
        class_owner: Option<&Utf8Path>,
        test_instance: Option<&Py<PyAny>>,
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
            test_class: input.test.class_object(py),
            class_node_name,
            class_nodeid,
            class_markers: input.test.class_markers(py),
            module_nodeid,
            package_nodeid,
            module_markers: input.test.module_markers(py),
            function_finalizers: Rc::new(RefCell::new(Vec::new())),
            runtime: Rc::downgrade(runtime),
            plan: Rc::clone(&input.fixtures.plan),
            module_owner: module_owner.map(Utf8PathBuf::from),
            class_owner: class_owner.map(Utf8PathBuf::from),
            test_instance: test_instance.map(|instance| instance.clone_ref(py)),
            direct: input.params.clone(),
        }))
    }

    fn getfixturevalue(
        self: &Rc<Self>,
        py: Python<'_>,
        name: &str,
        requester: Option<&str>,
        requester_scope: FixtureScope,
        guard: &RequestGuard,
    ) -> PyResult<Py<PyAny>> {
        if !guard.active.get() {
            return Err(pyo3::exceptions::PyRuntimeError::new_err(
                "fixture request is no longer active",
            ));
        }
        let id = self.plan.root_fixture(name).ok_or_else(|| {
            pyo3::exceptions::PyLookupError::new_err(format!("fixture '{name}' not found"))
        })?;
        let fixture = self.plan.fixture(id);
        let target_scope = self.fixture_scope(fixture);
        if !requester_scope.can_use(target_scope) {
            let requester = requester.unwrap_or("request");
            return Err(pyo3::exceptions::PyLookupError::new_err(format!(
                "ScopeMismatch: {}-scoped fixture '{requester}' cannot access {}-scoped fixture '{name}'",
                requester_scope.name(),
                target_scope.name(),
            )));
        }
        let runtime = self.runtime.upgrade().ok_or_else(|| {
            pyo3::exceptions::PyRuntimeError::new_err("fixture runtime is no longer active")
        })?;
        runtime
            .run_fixture(
                py,
                &self.plan,
                id,
                FixtureInputs {
                    module_owner: self.module_owner.as_deref(),
                    class_owner: self.class_owner.as_deref(),
                    request: Some(self),
                    direct: Some(&self.direct),
                    test_instance: self.test_instance.as_ref(),
                },
            )
            .map_err(|error| error.error.clone_ref(py))
    }

    pub(super) fn request(
        self: &Rc<Self>,
        py: Python<'_>,
        owner: Option<FixtureIdentity>,
        scope: FixtureScope,
        param: Option<&Py<PyAny>>,
        callbacks: Option<FinalizerCallbacks>,
    ) -> PyResult<(Py<PyAny>, Rc<RequestGuard>, FinalizerCallbacks)> {
        let guard = Rc::new(RequestGuard::default());
        let finalizers = callbacks.unwrap_or_else(|| Rc::new(RefCell::new(Vec::new())));
        let (node_name, nodeid, node_markers) = self.node_for_scope(py, scope);
        let state = Py::new(
            py,
            FixtureRequestState {
                context: Rc::clone(self),
                owner,
                scope,
                guard: Rc::downgrade(&guard),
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
        Ok((request.unbind(), guard, finalizers))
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

pub(super) struct RequestGuard {
    active: std::cell::Cell<bool>,
}

impl Default for RequestGuard {
    fn default() -> Self {
        Self {
            active: std::cell::Cell::new(true),
        }
    }
}

impl RequestGuard {
    pub(super) fn deactivate(&self) {
        self.active.set(false);
    }
}

/// Python backing state for a read-only fixture request.
#[pyclass(unsendable, module = "karva._karva", name = "_FixtureRequestState")]
pub struct FixtureRequestState {
    context: Rc<RequestContext>,
    owner: Option<FixtureIdentity>,
    scope: FixtureScope,
    guard: Weak<RequestGuard>,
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

    fn getfixturevalue(&self, py: Python<'_>, name: &str) -> PyResult<Py<PyAny>> {
        let guard = self.guard.upgrade().ok_or_else(|| {
            pyo3::exceptions::PyRuntimeError::new_err("fixture request is no longer active")
        })?;
        self.context.getfixturevalue(
            py,
            name,
            self.owner
                .as_ref()
                .map(|owner| owner.name().function_name()),
            self.scope,
            &guard,
        )
    }

    #[getter]
    fn cls(&self, py: Python<'_>) -> PyResult<Option<Py<PyAny>>> {
        if !matches!(self.scope, FixtureScope::Function | FixtureScope::Class) {
            return Err(pyo3::exceptions::PyAttributeError::new_err(format!(
                "cls not available in {}-scoped context",
                self.scope.name()
            )));
        }
        Ok(self
            .context
            .test_class
            .as_ref()
            .map(|class| class.clone_ref(py)))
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

/// Update the shared session config when scheduling crosses conftest scopes.
/// Avoid importing the request module in suites without option defaults.
pub(super) fn set_option_defaults(
    py: Python<'_>,
    packages: &[&DiscoveredPackage],
    had_defaults: bool,
) -> PyResult<bool> {
    let declarations = packages
        .iter()
        .filter_map(|package| package.configuration_module_impl())
        .flat_map(|module| &module.options);
    let defaults = option_defaults(declarations);
    if defaults.is_empty() && !had_defaults {
        return Ok(false);
    }
    let values = PyDict::new(py);
    for (name, value) in defaults {
        match value {
            OptionDefault::None => values.set_item(name, py.None()),
            OptionDefault::Bool(v) => values.set_item(name, v),
            OptionDefault::Int(v) => values.set_item(name, v),
            OptionDefault::Float(v) => values.set_item(name, v),
            OptionDefault::String(v) => values.set_item(name, v),
        }?;
    }
    request_module(py)?
        .getattr("_CONFIG")?
        .setattr("_defaults", &values)?;
    Ok(!values.is_empty())
}

fn request_module(py: Python<'_>) -> PyResult<Bound<'_, PyModule>> {
    py.import("karva._fixtures.request")
}
