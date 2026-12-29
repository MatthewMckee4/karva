//! Registration, inheritance, and execution hooks for Karva test tags.

use std::{
    collections::{BTreeMap, HashSet},
    ffi::CString,
    ops::Deref,
    sync::Arc,
};

use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList, PyTuple};
use ruff_python_ast::StmtFunctionDef;

use crate::extensions::tags::python::{PyTag, PyTags, PyTestFunction};

pub mod custom;
pub mod expect_fail;
pub mod fail_slow;
pub mod parametrize;
pub mod python;
pub mod skip;
pub mod timeout;
mod use_fixtures;
pub mod validation;

use custom::CustomTag;
use expect_fail::ExpectFailTag;
use fail_slow::FailSlowTag;
use parametrize::{InvalidParametrizeError, ParameterPlan, ParametrizeTag};
use skip::SkipTag;
use timeout::TimeoutTag;
use use_fixtures::UseFixturesTag;

/// Parsed conditions and reason extracted from a pytest mark's args and kwargs.
///
/// Used by both `SkipTag` and `ExpectFailTag` which share identical parsing logic.
pub struct ParsedMarkArgs {
    /// Evaluated conditions; empty means an unconditional mark.
    pub conditions: Vec<bool>,

    /// Explicit reason or generated description of a true string condition.
    pub reason: Option<String>,

    /// Whether pytest compatibility requires an explicit reason.
    pub requires_reason: bool,
}

/// Extract conditions and reason from a pytest mark object.
///
/// A `condition` keyword overrides positional conditions, matching pytest.
/// String conditions are evaluated with the owning function's globals when
/// available; other conditions use Python truthiness.
pub fn parse_pytest_mark_args(
    py_mark: &Bound<'_, PyAny>,
    globals: Option<&Bound<'_, PyDict>>,
) -> PyResult<ParsedMarkArgs> {
    let kwargs = py_mark.getattr("kwargs")?;
    let args = if let Ok(condition) = kwargs.get_item("condition") {
        PyTuple::new(py_mark.py(), [condition])?.into_any()
    } else {
        py_mark.getattr("args")?
    };

    let mut conditions = Vec::new();
    let mut condition_reason = None;
    let mut requires_reason = false;
    if let Ok(args_tuple) = args.extract::<Bound<'_, pyo3::types::PyTuple>>() {
        for i in 0..args_tuple.len() {
            let item = args_tuple.get_item(i)?;
            if let Ok(expression) = item.extract::<String>() {
                let Some(globals) = globals else {
                    break;
                };
                let condition = evaluate_pytest_condition(&expression, globals)?;
                if condition && condition_reason.is_none() {
                    condition_reason = Some(format!("condition: {expression}"));
                }
                conditions.push(condition);
                continue;
            }
            requires_reason = true;
            conditions.push(item.is_truthy()?);
        }
    }

    let reason = if let Ok(reason_item) = kwargs.get_item("reason") {
        reason_item.extract::<String>().ok()
    } else if conditions.is_empty() {
        // Fall back to first positional arg as reason when no globals were
        // available for evaluating legacy pytest string conditions.
        args.extract::<Bound<'_, pyo3::types::PyTuple>>()
            .ok()
            .and_then(|t| t.get_item(0).ok())
            .and_then(|a| a.extract::<String>().ok())
    } else {
        condition_reason
    };

    Ok(ParsedMarkArgs {
        conditions,
        reason,
        requires_reason,
    })
}

fn evaluate_pytest_condition(expression: &str, globals: &Bound<'_, PyDict>) -> PyResult<bool> {
    let expression = CString::new(expression).map_err(|_| {
        PyValueError::new_err("pytest mark string condition cannot contain a null byte")
    })?;
    // Evaluate in a fresh namespace so module bindings win without leaking defaults.
    let py = globals.py();
    let namespace = globals.copy()?;
    for name in ["os", "sys", "platform"] {
        if !namespace.contains(name)? {
            namespace.set_item(name, py.import(name)?)?;
        }
    }
    py.eval(expression.as_c_str(), Some(&namespace), None)?
        .is_truthy()
}

/// Represents a decorator/marker that modifies test behavior.
///
/// Tags are extracted from Python decorators like `@pytest.mark.parametrize`,
/// `@pytest.mark.skip`, etc., and control how tests are executed.
#[derive(Debug, Clone)]
pub enum Tag {
    Parametrize(ParametrizeTag),
    UseFixtures(UseFixturesTag),
    Skip(SkipTag),
    ExpectFail(ExpectFailTag),
    Timeout(TimeoutTag),
    FailSlow(FailSlowTag),

    /// Ordered Python warning filters validated during collection.
    FilterWarnings(Vec<String>),

    Custom(CustomTag),
}

impl Tag {
    const PARAMETRIZE_NAME: &'static str = "parametrize";
    const USE_FIXTURES_NAME: &'static str = "use_fixtures";
    const SKIP_NAME: &'static str = "skip";
    const EXPECT_FAIL_NAME: &'static str = "expect_fail";
    const TIMEOUT_NAME: &'static str = "timeout";
    const FILTER_WARNINGS_NAME: &'static str = "filter_warnings";
    const FAIL_SLOW_NAME: &'static str = "fail_slow";

    const PYTEST_PARAMETRIZE_NAME: &'static str = "parametrize";
    const PYTEST_SKIP_NAME: &'static str = "skip";
    const PYTEST_SKIP_IF_NAME: &'static str = "skipif";
    const PYTEST_TIMEOUT_NAME: &'static str = "timeout";
    const PYTEST_USE_FIXTURES_NAME: &'static str = "usefixtures";
    const PYTEST_EXPECT_FAIL_NAME: &'static str = "xfail";

    const BUILTIN_NAMES: &'static [&'static str] = &[
        Self::PARAMETRIZE_NAME,
        Self::USE_FIXTURES_NAME,
        Self::SKIP_NAME,
        Self::EXPECT_FAIL_NAME,
        Self::TIMEOUT_NAME,
        Self::FAIL_SLOW_NAME,
        Self::FILTER_WARNINGS_NAME,
        "benchmark",
    ];

    const PYTEST_BUILTIN_NAMES: &'static [&'static str] = &[
        Self::PYTEST_PARAMETRIZE_NAME,
        Self::PYTEST_SKIP_NAME,
        Self::PYTEST_SKIP_IF_NAME,
        Self::PYTEST_TIMEOUT_NAME,
        Self::PYTEST_USE_FIXTURES_NAME,
        Self::PYTEST_EXPECT_FAIL_NAME,
        "filterwarnings",
        "benchmark",
    ];

    fn name(&self) -> &str {
        match self {
            Self::Parametrize(_) => Self::PARAMETRIZE_NAME,
            Self::UseFixtures(_) => Self::USE_FIXTURES_NAME,
            Self::Skip(_) => Self::SKIP_NAME,
            Self::ExpectFail(_) => Self::EXPECT_FAIL_NAME,
            Self::Timeout(_) => Self::TIMEOUT_NAME,
            Self::FailSlow(_) => Self::FAIL_SLOW_NAME,
            Self::FilterWarnings(_) => Self::FILTER_WARNINGS_NAME,
            Self::Custom(custom) => custom.name(),
        }
    }

    fn is_builtin_name(name: &str) -> bool {
        Self::BUILTIN_NAMES.contains(&name)
    }

    fn is_pytest_builtin_name(name: &str) -> bool {
        Self::PYTEST_BUILTIN_NAMES.contains(&name)
    }

    /// Converts a Pytest mark into an Karva Tag.
    ///
    /// This is used to allow Pytest marks to be used as Karva tags.
    fn try_from_pytest_mark(
        py_mark: &Bound<'_, PyAny>,
        globals: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<Option<Self>> {
        let Some(name) = py_mark
            .getattr("name")
            .ok()
            .and_then(|name| name.extract::<String>().ok())
        else {
            return Ok(None);
        };

        match name.as_str() {
            Self::PYTEST_PARAMETRIZE_NAME => ParametrizeTag::try_from_pytest_mark(py_mark, globals)
                .map(|tag| tag.map(Self::Parametrize)),
            Self::PYTEST_USE_FIXTURES_NAME => {
                UseFixturesTag::try_from_pytest_mark(py_mark).map(|tag| tag.map(Self::UseFixtures))
            }
            Self::PYTEST_SKIP_NAME | Self::PYTEST_SKIP_IF_NAME => {
                SkipTag::try_from_pytest_mark(py_mark, globals).map(|tag| tag.map(Self::Skip))
            }
            Self::PYTEST_EXPECT_FAIL_NAME => ExpectFailTag::try_from_pytest_mark(py_mark, globals)
                .map(|tag| tag.map(Self::ExpectFail)),
            Self::PYTEST_TIMEOUT_NAME => {
                TimeoutTag::try_from_pytest_mark(py_mark).map(|tag| tag.map(Self::Timeout))
            }
            "filterwarnings" => {
                let filters = py_mark.getattr("args")?.extract::<Vec<String>>()?;
                py_mark
                    .py()
                    .import("karva._warnings")?
                    .getattr("validate_filters")?
                    .call1((filters.clone(),))?;
                Ok(Some(Self::FilterWarnings(filters)))
            }
            // Any other marker is treated as a custom marker
            _ => Ok(CustomTag::try_from_pytest_mark(py_mark).map(Self::Custom)),
        }
    }

    /// Try to create a tag object from a Python object.
    ///
    /// We first check if the object is a `PyTag` or `PyTags`.
    /// If not, we try to call it to see if it returns a `PyTag` or `PyTags`.
    pub(super) fn try_from_py_any(py: Python, py_any: &Py<PyAny>) -> Option<Self> {
        if let Ok(tag) = py_any.cast_bound::<PyTag>(py) {
            return Some(Self::from_karva_tag(py, tag.borrow()));
        } else if let Ok(tag) = py_any.cast_bound::<PyTags>(py)
            && let Some(tag) = tag.borrow().inner.first()
        {
            return Some(Self::from_karva_tag(py, tag));
        } else if let Ok(tag) = py_any.call0(py) {
            if let Ok(tag) = tag.cast_bound::<PyTag>(py) {
                return Some(Self::from_karva_tag(py, tag.borrow()));
            }
            if let Ok(tag) = tag.cast_bound::<PyTags>(py)
                && let Some(tag) = tag.borrow().inner.first()
            {
                return Some(Self::from_karva_tag(py, tag));
            }
        }

        None
    }

    fn from_karva_module_value(py: Python<'_>, value: &Bound<'_, PyAny>) -> PyResult<Vec<Self>> {
        let values = if let Ok(list) = value.cast::<PyList>() {
            list.iter().collect()
        } else if let Ok(tuple) = value.cast::<PyTuple>() {
            tuple.iter().collect()
        } else {
            vec![value.clone()]
        };

        values
            .into_iter()
            .map(|value| Self::from_karva_module_item(py, &value))
            .try_fold(Vec::new(), |mut tags, result| {
                tags.extend(result?);
                Ok(tags)
            })
    }

    fn from_karva_module_item(py: Python<'_>, value: &Bound<'_, PyAny>) -> PyResult<Vec<Self>> {
        if let Ok(tag) = value.cast::<PyTag>() {
            return Ok(vec![Self::from_karva_tag(py, tag.borrow())]);
        }
        if let Ok(tags) = value.cast::<PyTags>() {
            return Ok(tags
                .borrow()
                .inner
                .iter()
                .map(|tag| Self::from_karva_tag(py, tag))
                .collect());
        }
        if value.is_callable() {
            let result = value.call0().map_err(|error| {
                PyErr::new::<PyTypeError, _>(format!(
                    "karva_tag callable could not produce a Karva tag: {error}"
                ))
            })?;
            if let Ok(tag) = result.cast::<PyTag>() {
                return Ok(vec![Self::from_karva_tag(py, tag.borrow())]);
            }
            if let Ok(tags) = result.cast::<PyTags>() {
                return Ok(tags
                    .borrow()
                    .inner
                    .iter()
                    .map(|tag| Self::from_karva_tag(py, tag))
                    .collect());
            }
            return Err(PyErr::new::<PyTypeError, _>(
                "karva_tag callable must return a Karva tag",
            ));
        }

        Err(PyErr::new::<PyTypeError, _>(
            "karva_tag must be a Karva tag or a flat list/tuple of Karva tags",
        ))
    }

    /// Converts a Karva Python tag into our internal representation.
    fn from_karva_tag<T>(py: Python, py_tag: T) -> Self
    where
        T: Deref<Target = PyTag>,
    {
        match &*py_tag {
            PyTag::Parametrize {
                arg_names,
                arg_values,
                indirect,
                scope,
            } => Self::Parametrize(ParametrizeTag::from_karva(
                arg_names.clone(),
                arg_values.clone(),
                indirect.clone(),
                scope
                    .as_ref()
                    .and_then(|scope| scope.clone().try_into().ok()),
            )),
            PyTag::UseFixtures { fixture_names } => {
                Self::UseFixtures(UseFixturesTag::new(fixture_names.clone()))
            }
            PyTag::Skip { conditions, reason } => {
                Self::Skip(SkipTag::new(conditions.clone(), reason.clone()))
            }
            PyTag::ExpectFail {
                conditions,
                reason,
                raises,
            } => Self::ExpectFail(ExpectFailTag::new(
                conditions.clone(),
                reason.clone(),
                raises.as_ref().map(|raises| Arc::new(raises.clone_ref(py))),
            )),
            PyTag::Timeout { seconds } => Self::Timeout(TimeoutTag::new(*seconds)),
            PyTag::FailSlow { seconds } => Self::FailSlow(FailSlowTag::new(*seconds)),
            PyTag::FilterWarnings { filters } => Self::FilterWarnings(filters.clone()),
            PyTag::Custom {
                tag_name,
                tag_args,
                tag_kwargs,
            } => Self::Custom(CustomTag::new(
                tag_name.clone(),
                tag_args.iter().map(|a| Arc::new(a.clone_ref(py))).collect(),
                tag_kwargs
                    .iter()
                    .map(|(k, v)| (k.clone(), Arc::new(v.clone_ref(py))))
                    .collect(),
            )),
        }
    }
}

/// A collection of tags associated with a test function.
///
/// Holds all decorator tags applied to a test, allowing multiple
/// markers (parametrize, skip, xfail, etc.) to be combined.
#[derive(Debug, Clone, Default)]
pub struct Tags {
    /// The list of tags applied to a test function.
    inner: Vec<Tag>,
}

/// Runtime tag policy compiled from decorators and parameter-specific marks.
#[derive(Clone, Debug, Default)]
pub struct RuntimeTags {
    /// Benchmark controls in tag priority order, including inherited metadata.
    benchmarks: Vec<CustomTag>,
    skip: SkipPolicy,
    expect_fail: Option<ExpectFailTag>,
    timeout: Option<TimeoutTag>,
    fail_slow: Option<FailSlowTag>,
    /// Local filters in application order; later rules have higher precedence.
    warning_filters: Vec<String>,
    names: Vec<String>,
    /// Custom marker payloads, including marks attached to a parameter case.
    markers: Vec<CustomTag>,
}

#[derive(Clone, Debug, Default)]
enum SkipPolicy {
    #[default]
    Run,
    Skip(Option<String>),
}

impl RuntimeTags {
    /// Merges inherited controls with higher-priority local values winning.
    pub(crate) fn benchmark_options<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        let options = PyDict::new(py);
        for tag in self.benchmarks.iter().rev() {
            options.update(tag.benchmark_options(py)?.as_mapping())?;
        }
        Ok(options)
    }

    fn from_tags(tags: &Tags) -> Self {
        let mut runtime = Self::default();
        runtime.extend(tags, false);
        runtime
    }

    fn extend(&mut self, tags: &Tags, is_case: bool) {
        for tag in &tags.inner {
            self.names.push(tag.name().to_string());
            match tag {
                Tag::Skip(skip) if matches!(self.skip, SkipPolicy::Run) && skip.should_skip() => {
                    self.skip = SkipPolicy::Skip(skip.reason());
                }
                Tag::ExpectFail(expect_fail) if self.expect_fail.is_none() => {
                    self.expect_fail = Some(expect_fail.clone());
                }
                Tag::FilterWarnings(filters) => {
                    self.warning_filters.extend(filters.iter().cloned());
                }
                Tag::Custom(custom) if custom.name() == "benchmark" => {
                    self.benchmarks.push(custom.clone());
                }
                // Request nodes also read pytestmark from each owner. Only case
                // marks and native tags need a synthesized marker.
                Tag::Custom(custom) if is_case || !custom.from_pytest => {
                    self.markers.push(custom.clone());
                }
                Tag::Timeout(timeout) if self.timeout.is_none() => self.timeout = Some(*timeout),
                Tag::FailSlow(fail_slow) if self.fail_slow.is_none() => {
                    self.fail_slow = Some(*fail_slow);
                }
                _ => {}
            }
        }
    }

    pub(crate) fn should_skip(&self) -> (bool, Option<String>) {
        match &self.skip {
            SkipPolicy::Run => (false, None),
            SkipPolicy::Skip(reason) => (true, reason.clone()),
        }
    }

    pub(crate) fn tag_names(&self) -> Vec<&str> {
        self.names.iter().map(String::as_str).collect()
    }

    /// Converts custom markers to read-only values in closest-marker order.
    pub(crate) fn marker_objects(&self, py: Python<'_>) -> PyResult<Vec<Py<PyAny>>> {
        self.markers
            .iter()
            .map(|marker| marker.marker_object(py))
            .collect()
    }

    /// Extends execution policy with markers attached to one parameter case.
    /// Case markers are closer to the test node than function and module marks.
    pub(crate) fn extend_case(&mut self, tags: &Tags) {
        let marker_count = self.markers.len();
        self.extend(tags, true);
        let mut case_markers = self.markers.split_off(marker_count);
        case_markers.extend(std::mem::take(&mut self.markers));
        self.markers = case_markers;
    }

    pub(crate) fn expect_fail_tag(&self) -> Option<ExpectFailTag> {
        self.expect_fail.clone()
    }

    pub(crate) fn timeout_tag(&self) -> Option<TimeoutTag> {
        self.timeout
    }

    pub(crate) fn warning_filters(&self) -> &[String] {
        &self.warning_filters
    }

    pub(crate) fn fail_slow_tag(&self) -> Option<FailSlowTag> {
        self.fail_slow
    }
}

/// Static tag metadata and lazy parameter matrix compiled for one test.
pub struct CompiledTags {
    parameter_names: HashSet<String>,
    indirect_names: HashSet<String>,
    required_fixtures: Vec<String>,
    parameters: ParameterPlan,
    runtime: RuntimeTags,
}

impl CompiledTags {
    pub(crate) fn new(tags: &Tags) -> Self {
        let mut parameter_names = HashSet::new();
        let mut indirect_names = HashSet::new();
        let mut required_fixtures = Vec::new();
        let mut dimensions = Vec::new();

        for tag in &tags.inner {
            match tag {
                Tag::Parametrize(parametrize) => {
                    parameter_names.extend(
                        parametrize
                            .names()
                            .iter()
                            .filter(|name| !parametrize.indirect().contains(*name))
                            .cloned(),
                    );
                    indirect_names.extend(parametrize.indirect().iter().cloned());
                    dimensions.push(parametrize.each_arg_value());
                }
                Tag::UseFixtures(use_fixtures) => {
                    required_fixtures.extend(use_fixtures.fixture_names().iter().cloned());
                }
                _ => {}
            }
        }

        Self {
            parameter_names,
            indirect_names,
            required_fixtures,
            parameters: ParameterPlan::new(dimensions),
            runtime: RuntimeTags::from_tags(tags),
        }
    }

    pub(crate) fn take_parameter_names(&mut self) -> HashSet<String> {
        std::mem::take(&mut self.parameter_names)
    }

    pub(crate) fn indirect_names(&self) -> &HashSet<String> {
        &self.indirect_names
    }

    pub(crate) fn required_fixtures(&self) -> &[String] {
        &self.required_fixtures
    }

    pub(crate) fn into_runtime(self) -> (ParameterPlan, RuntimeTags) {
        (self.parameters, self.runtime)
    }
}

impl Tags {
    pub(super) fn new(tags: Vec<Tag>) -> Self {
        Self { inner: tags }
    }

    /// Retains pytest policies on the original callable beneath Karva decorators.
    fn from_py_test_function(py: Python<'_>, test_function: &PyTestFunction) -> PyResult<Self> {
        let mut tags = Self::from_py_any(py, &test_function.function, None)?;
        tags.inner.extend(
            test_function
                .tags
                .inner
                .iter()
                .map(|tag| Tag::from_karva_tag(py, tag)),
        );
        Ok(tags)
    }

    pub(crate) fn enable_anyio(&mut self, py: Python<'_>, requested: bool) {
        if requested || self.inner.iter().any(|tag| tag.name() == "anyio") {
            for tag in &mut self.inner {
                if let Tag::Parametrize(parameters) = tag {
                    parameters.use_pytest_ids(py);
                }
            }
            self.inner.insert(
                0,
                Tag::UseFixtures(UseFixturesTag::new(vec!["anyio_backend".into()])),
            );
        }
    }

    pub(crate) fn extend(&mut self, other: &Self) {
        self.inner.extend(other.inner.iter().cloned());
    }

    /// Inherits module policy without overriding function-local warning filters.
    /// Other tags retain their existing first-match priority.
    pub(crate) fn inherit(&mut self, other: &Self) {
        self.inner.splice(
            0..0,
            other
                .inner
                .iter()
                .filter(|tag| matches!(tag, Tag::FilterWarnings(_)))
                .cloned(),
        );
        self.inner.extend(
            other
                .inner
                .iter()
                .filter(|tag| !matches!(tag, Tag::FilterWarnings(_)))
                .cloned(),
        );
    }

    /// Removes parametrization from test kinds that pytest does not parametrize.
    pub(crate) fn remove_parametrize(&mut self) {
        self.inner.retain(|tag| !matches!(tag, Tag::Parametrize(_)));
    }

    /// Adds an unconditional skip determined during semantic discovery.
    pub(crate) fn add_skip(&mut self, reason: String) {
        self.inner
            .push(Tag::Skip(SkipTag::new(Vec::new(), Some(reason))));
    }

    /// Returns unregistered custom names, including parameter-specific tags.
    fn unknown_custom_names<'a>(&'a self, registered: &BTreeMap<String, String>) -> Vec<&'a str> {
        let mut unknown = Vec::new();
        for tag in &self.inner {
            match tag {
                Tag::Custom(custom)
                    if !matches!(custom.name(), "benchmark" | "anyio")
                        && !registered.contains_key(custom.name()) =>
                {
                    unknown.push(custom.name());
                }
                Tag::Parametrize(parametrize) => {
                    for tags in parametrize.parameter_tags() {
                        unknown.extend(tags.unknown_custom_names(registered));
                    }
                }
                _ => {}
            }
        }
        unknown
    }

    pub(crate) fn from_py_any(
        py: Python<'_>,
        py_function: &Py<PyAny>,
        function_definition: Option<&StmtFunctionDef>,
    ) -> PyResult<Self> {
        if function_definition.is_some_and(|def| def.decorator_list.is_empty()) {
            return Ok(Self::default());
        }

        if let Ok(py_test_function) = py_function.extract::<Py<PyTestFunction>>(py) {
            return Self::from_py_test_function(py, &py_test_function.borrow(py));
        } else if let Ok(wrapped) = py_function.getattr(py, "__wrapped__")
            && let Ok(py_wrapped_function) = wrapped.extract::<Py<PyTestFunction>>(py)
        {
            return Self::from_py_test_function(py, &py_wrapped_function.borrow(py));
        }

        let bound_function = py_function.bind(py);
        let globals = bound_function
            .getattr("__globals__")
            .ok()
            .and_then(|globals| globals.cast_into::<PyDict>().ok());
        if let Ok(marks) = py_function.getattr(py, "pytestmark")
            && let Some(tags) = Self::from_pytest_marks(py, &marks, globals.as_ref())?
        {
            return Ok(tags);
        }

        Ok(Self::default())
    }

    pub(crate) fn from_pytest_marks(
        py: Python<'_>,
        marks: &Py<PyAny>,
        globals: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<Option<Self>> {
        let marks = marks
            .extract::<Vec<Bound<'_, PyAny>>>(py)
            .unwrap_or_else(|_| vec![marks.bind(py).clone()]);
        let mut tags = Self::default();
        for mark in marks {
            if let Some(tag) = Tag::try_from_pytest_mark(&mark, globals)? {
                tags.inner.push(tag);
            }
        }
        Ok(Some(tags))
    }

    pub(crate) fn indirect_fixture_names(&self) -> impl Iterator<Item = &str> {
        self.inner
            .iter()
            .filter_map(|tag| match tag {
                Tag::Parametrize(tag) => Some(tag.indirect()),
                _ => None,
            })
            .flatten()
            .map(String::as_str)
    }

    pub(crate) fn from_karva_module_value(
        py: Python<'_>,
        value: &Bound<'_, PyAny>,
    ) -> PyResult<Self> {
        Ok(Self::new(Tag::from_karva_module_value(py, value)?))
    }

    /// Returns whether the test has at least one parametrize tag.
    pub(crate) fn has_parametrize(&self) -> bool {
        self.inner
            .iter()
            .any(|tag| matches!(tag, Tag::Parametrize(_)))
    }

    /// Names supplied by the test's direct parametrization.
    pub(crate) fn parametrize_names(&self) -> impl Iterator<Item = &str> {
        self.inner
            .iter()
            .filter_map(|tag| match tag {
                Tag::Parametrize(parametrize) => Some(
                    parametrize
                        .names()
                        .iter()
                        .filter(|name| !parametrize.indirect().contains(*name)),
                ),
                _ => None,
            })
            .flatten()
            .map(String::as_str)
    }

    /// Fixture roots requested by usefixtures marks and tags.
    pub(crate) fn use_fixture_names(&self) -> impl Iterator<Item = &str> {
        self.inner
            .iter()
            .filter_map(|tag| match tag {
                Tag::UseFixtures(use_fixtures) => Some(use_fixtures.fixture_names()),
                _ => None,
            })
            .flatten()
            .map(String::as_str)
    }

    /// Checks parametrize names, values, and the case count used by the controller.
    pub(crate) fn validate_parametrize(
        &self,
        counted_cases: Option<usize>,
        mut accepts_name: impl FnMut(&str) -> bool,
    ) -> Result<(), InvalidParametrizeError> {
        let mut seen_names = HashSet::new();

        for tag in &self.inner {
            if let Tag::Parametrize(parametrize) = tag {
                parametrize.validate(&mut accepts_name, &mut seen_names)?;
            }
        }

        for tag in &self.inner {
            if let Tag::Parametrize(parametrize) = tag {
                for params in parametrize.each_arg_value() {
                    if params.id().is_some_and(str::is_empty) {
                        return Err(InvalidParametrizeError::EmptyId);
                    }
                }
            }
        }

        if let Some(counted) = counted_cases {
            let actual = self
                .inner
                .iter()
                .filter_map(|tag| match tag {
                    Tag::Parametrize(parametrize) => Some(parametrize.case_count()),
                    _ => None,
                })
                .fold(1, usize::saturating_mul);
            if actual != counted {
                return Err(InvalidParametrizeError::CountChanged { counted, actual });
            }
        }

        Ok(())
    }
}
