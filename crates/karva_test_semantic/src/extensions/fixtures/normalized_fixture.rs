use std::cell::RefCell;
use std::rc::Rc;

use camino::{Utf8Path, Utf8PathBuf};
use karva_python_semantic::QualifiedFunctionName;
use pyo3::prelude::*;
use pyo3::types::PyDict;
use ruff_python_ast::StmtFunctionDef;

use crate::discovery::models::definition::FunctionDefinition;
use crate::extensions::fixtures::{FixtureIdentity, FixtureScope};
use crate::extensions::tags::parametrize::ParametrizationArgs;
use crate::utils::run_coroutine;

/// Stable index into one compiled [`FixturePlan`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct FixtureId(usize);

impl FixtureId {
    pub(crate) fn new(index: usize) -> Self {
        Self(index)
    }

    pub(crate) fn index(self) -> usize {
        self.0
    }
}

/// Source of a required keyword argument to a fixture.
#[derive(Debug)]
pub enum FixtureDependency {
    /// A fixture to initialize and cache at its declared scope.
    Fixture(FixtureId),

    /// A direct parameter supplied by the current case.
    Parameter(Box<str>),
}

impl FixtureDependency {
    pub(crate) fn fixture_id(&self) -> Option<FixtureId> {
        match self {
            Self::Fixture(id) => Some(*id),
            Self::Parameter(_) => None,
        }
    }

    pub(crate) fn scope(&self, plan: &FixturePlan) -> FixtureScope {
        match self {
            Self::Fixture(id) => plan.fixture(*id).scope(),
            Self::Parameter(_) => FixtureScope::Function,
        }
    }
}

/// Arena containing every fixture definition needed by one resolution context.
pub struct FixturePlan {
    fixtures: Vec<NormalizedFixture>,

    /// Root-provider resolution used by `request.getfixturevalue()`.
    root_fixture_ids: std::collections::HashMap<String, FixtureId>,

    /// Cached once per graph so parametrized variants do not rescan fixtures.
    uses_benchmark: bool,
}

impl FixturePlan {
    /// Whether the selected fixture graph contains the built-in benchmark.
    pub(crate) fn uses_benchmark(&self) -> bool {
        self.uses_benchmark
    }

    pub(crate) fn new(
        fixtures: Vec<NormalizedFixture>,
        selected_len: usize,
        root_fixture_ids: std::collections::HashMap<String, FixtureId>,
    ) -> Self {
        let uses_benchmark = fixtures[..selected_len].iter().any(|fixture| {
            fixture.function_name() == "benchmark"
                && fixture.name().module_path().module_name() == "karva._builtins"
        });
        Self {
            fixtures,
            root_fixture_ids,
            uses_benchmark,
        }
    }

    pub(crate) fn fixture(&self, id: FixtureId) -> &NormalizedFixture {
        &self.fixtures[id.0]
    }

    /// Finds the normalized fixture selected by a test's provider chain.
    pub(crate) fn root_fixture(&self, name: &str) -> Option<FixtureId> {
        self.root_fixture_ids.get(name).copied()
    }
}

/// Test context needed to initialize a fixture.
#[derive(Debug)]
pub enum FixtureContext {
    /// Setup can run before a test invocation is selected.
    Independent,
    /// Setup needs the invocation for a parameter or a dependency's request.
    Test,
    /// The fixture itself accepts a request object.
    Request,
}

/// How an async fixture receives the selected `AnyIO` backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendArgument {
    /// Pass the declared fixture argument to Python.
    Explicit,
    /// Resolve the backend for scheduling without passing it to Python.
    Implicit,
}

/// A normalized fixture represents a concrete instance of a fixture ready for execution.
///
/// All fixtures — both user-defined and framework-provided — share this single
/// representation. Framework fixtures (from `karva._builtins`) are discovered
/// and normalized the same way as user-defined ones.
#[derive(Debug)]
pub struct NormalizedFixture {
    /// Route setup and teardown through the selected `AnyIO` runner when present.
    pub(crate) anyio: Option<BackendArgument>,

    /// Qualified identity and immutable source definition.
    pub(crate) identity: FixtureIdentity,

    /// Resolved fixture dependencies this fixture requires.
    pub(crate) dependencies: Vec<FixtureDependency>,

    /// Whether any dependency in this graph reads a value from a test case.
    pub(crate) uses_parameters: bool,

    /// Invocation context needed for setup.
    pub(crate) context: FixtureContext,

    /// Cases supplied by the fixture decorator.
    pub(crate) parameters: Option<Rc<[ParametrizationArgs]>>,

    /// The scope at which this fixture's value is cached.
    pub(crate) scope: FixtureScope,

    /// Broadest lifetime reached by this fixture or any of its dependencies.
    pub(crate) broadest_scope: FixtureScope,

    /// Package whose lifetime owns package-scoped values and finalizers; empty for other scopes.
    pub(crate) package_owner: Utf8PathBuf,

    /// Whether this fixture uses yield for teardown logic.
    pub(crate) is_generator: bool,

    /// Whether this fixture is declared on a test class and needs the test instance.
    pub(crate) is_method: bool,

    /// Test class used to create the retained instance for non-function scopes.
    pub(crate) method_class: Option<Py<PyAny>>,

    /// Lazy instance shared by all fixtures on one concrete test class.
    pub(crate) method_instance: Option<Rc<RefCell<Option<Py<PyAny>>>>>,

    /// Reference to the Python callable that produces the fixture value.
    pub(crate) py_function: Py<PyAny>,
}

impl NormalizedFixture {
    pub(crate) fn takes_request(&self) -> bool {
        matches!(self.context, FixtureContext::Request)
    }

    pub(crate) fn needs_test_context(&self) -> bool {
        !matches!(self.context, FixtureContext::Independent)
    }

    /// Returns the fixture's unqualified function name.
    pub(crate) fn function_name(&self) -> &str {
        self.identity.name().function_name()
    }

    /// Returns the stable qualified fixture identity.
    pub(crate) fn name(&self) -> &QualifiedFunctionName {
        self.identity.name()
    }

    pub(crate) fn identity(&self) -> &FixtureIdentity {
        &self.identity
    }

    pub(crate) fn definition(&self) -> &Rc<FunctionDefinition> {
        self.identity.definition()
    }

    pub(crate) fn statement(&self) -> &StmtFunctionDef {
        self.identity.definition().statement()
    }

    /// Returns the fixture dependencies.
    pub(crate) fn dependencies(&self) -> &[FixtureDependency] {
        &self.dependencies
    }

    /// Returns the fixture scope.
    pub(crate) fn scope(&self) -> FixtureScope {
        self.scope
    }

    /// Returns the package that owns this fixture's package-scoped state.
    pub(crate) fn package_owner(&self) -> &Utf8Path {
        &self.package_owner
    }

    /// Call this fixture with the already-resolved arguments and return the result.
    pub(crate) fn call(
        &self,
        py: Python,
        fixture_arguments: &[(&str, Py<PyAny>)],
        instance: Option<&Py<PyAny>>,
    ) -> PyResult<Py<PyAny>> {
        let positional = instance.map(|instance| (instance.clone_ref(py),));
        if let Some(argument) = self.anyio {
            let kwargs = PyDict::new(py);
            for (name, value) in fixture_arguments {
                if argument == BackendArgument::Explicit || *name != "anyio_backend" {
                    kwargs.set_item(*name, value)?;
                }
            }
            let backend = fixture_arguments
                .iter()
                .find(|(name, _)| *name == "anyio_backend")
                .ok_or_else(|| {
                    pyo3::exceptions::PyRuntimeError::new_err("Missing anyio_backend")
                })?;
            return Ok(py
                .import("karva._anyio")?
                .getattr("run_fixture")?
                .call1((
                    &backend.1,
                    &self.py_function,
                    instance,
                    kwargs,
                    self.is_generator,
                ))?
                .unbind());
        }
        let result = if fixture_arguments.is_empty() {
            positional.map_or_else(
                || self.py_function.call0(py),
                |args| self.py_function.call(py, args, None),
            )
        } else {
            let kwargs_dict = PyDict::new(py);
            for (name, value) in fixture_arguments {
                kwargs_dict.set_item(*name, value)?;
            }
            positional.map_or_else(
                || self.py_function.call(py, (), Some(&kwargs_dict)),
                |args| self.py_function.call(py, args, Some(&kwargs_dict)),
            )
        };

        if self.statement().is_async && !self.is_generator {
            result.and_then(|coroutine| run_coroutine(py, coroutine))
        } else {
            result
        }
    }
}
