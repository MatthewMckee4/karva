use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use pyo3::IntoPyObjectExt;
use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyFloat, PyInt, PyString};
use ruff_python_ast::{Expr, StmtFunctionDef};
use ruff_python_stdlib::identifiers::is_identifier;
use ruff_text_size::{Ranged, TextRange};
use thiserror::Error;

use super::expect_fail::ExpectFailTag;
use super::{Tag, Tags};
use crate::extensions::fixtures::FixtureScope;
use crate::extensions::functions::Param;
use crate::utils::display_value;

/// Source annotation attached to an invalid `parametrize` diagnostic.
#[derive(Debug)]
pub struct ParametrizeAnnotation {
    /// Exact source range to underline.
    pub(crate) range: TextRange,

    /// Label rendered beside the underline.
    pub(crate) message: String,
}

impl ParametrizeAnnotation {
    fn new(range: TextRange, message: impl Into<String>) -> Self {
        Self {
            range,
            message: message.into(),
        }
    }
}

/// Primary and supporting source locations for a parametrization error.
#[derive(Debug)]
pub struct ParametrizeDiagnosticLocation {
    /// Location that receives the main diagnostic label.
    pub(crate) primary: ParametrizeAnnotation,

    /// Related locations explaining conflicts or expected structure.
    pub(crate) secondary: Vec<ParametrizeAnnotation>,
}

const fn value_noun(count: usize) -> &'static str {
    if count == 1 { "value" } else { "values" }
}

/// Validation failures shared by native and pytest-compatible parametrization.
#[derive(Debug, Error)]
pub enum InvalidParametrizeError {
    #[error("Parameter name cannot be empty")]
    EmptyName,
    #[error("`request` is reserved for the built-in fixture request")]
    ReservedRequest,
    #[error("`{name}` is not a valid Python identifier")]
    InvalidName { name: String },
    #[error("Parameter `{name}` is parametrized more than once")]
    DuplicateName { name: String },
    #[error("Parametrization has no cases")]
    EmptyCases { names: String },
    #[error(
        "Expected {expected} {} for `{names}`, but case {case} contains {actual} {}",
        value_noun(*expected),
        value_noun(*actual)
    )]
    WrongArity {
        names: String,
        case: usize,
        expected: usize,
        actual: usize,
    },
    #[error("Parameter `{name}` does not exist in the test function signature")]
    UnknownName { name: String },
    #[error("Parameter ID cannot be empty")]
    EmptyId,
    #[error(
        "Expected {counted} parameter {} from the source, but the module defined {actual}",
        case_noun(*counted)
    )]
    CountChanged { counted: usize, actual: usize },
}

fn case_noun(count: usize) -> &'static str {
    if count == 1 { "case" } else { "cases" }
}

struct ParametrizeSyntax<'a> {
    names: &'a Expr,
    values: &'a Expr,
    has_known_callee: bool,
}

impl InvalidParametrizeError {
    /// Maps semantic failure data back onto decorator expressions when unambiguous.
    pub fn diagnostic_location(
        &self,
        function: &StmtFunctionDef,
    ) -> Option<ParametrizeDiagnosticLocation> {
        let syntaxes = parametrize_syntaxes(function);

        match self {
            Self::EmptyName => {
                name_diagnostic_location(&syntaxes, "", "empty parameter name", function)
            }
            Self::ReservedRequest => {
                name_diagnostic_location(&syntaxes, "request", "reserved parameter name", function)
            }
            Self::InvalidName { name } => {
                name_diagnostic_location(&syntaxes, name, "invalid parameter name", function)
            }
            Self::DuplicateName { name } => {
                let matching = syntaxes
                    .iter()
                    .map(|syntax| (syntax, name_ranges(syntax.names, name)))
                    .filter(|(_, ranges)| !ranges.is_empty())
                    .collect::<Vec<_>>();
                let known_range_count = matching
                    .iter()
                    .filter(|(syntax, _)| syntax.has_known_callee)
                    .map(|(_, ranges)| ranges.len())
                    .sum::<usize>();

                let mut ranges: Vec<TextRange> = Vec::new();
                for (_, syntax_ranges) in matching
                    .iter()
                    .filter(|(syntax, _)| known_range_count < 2 || syntax.has_known_callee)
                {
                    for range in syntax_ranges {
                        if !ranges.contains(range) {
                            ranges.push(*range);
                        }
                    }
                }

                let primary = ranges.pop()?;
                Some(ParametrizeDiagnosticLocation {
                    primary: ParametrizeAnnotation::new(primary, "duplicate parameter"),
                    secondary: ranges
                        .into_iter()
                        .map(|range| ParametrizeAnnotation::new(range, "first parametrized here"))
                        .collect(),
                })
            }
            Self::EmptyCases { names } => {
                let syntax = select_matching_syntax(&syntaxes, names, |syntax| {
                    sequence_elements(syntax.values).is_some_and(<[Expr]>::is_empty)
                })?;
                Some(ParametrizeDiagnosticLocation {
                    primary: ParametrizeAnnotation::new(syntax.values.range(), "no cases provided"),
                    secondary: vec![ParametrizeAnnotation::new(
                        syntax.names.range(),
                        "parameters declared here",
                    )],
                })
            }
            Self::WrongArity {
                names,
                case,
                expected,
                actual,
            } => {
                let syntax = select_matching_syntax(&syntaxes, names, |syntax| {
                    case_expression(syntax, *case)
                        .and_then(expression_arity)
                        .is_some_and(|arity| arity == *actual)
                })?;
                let (primary, primary_message) =
                    if let Some(expression) = case_expression(syntax, *case) {
                        (
                            expression.range(),
                            format!("contains {actual} {}", value_noun(*actual)),
                        )
                    } else {
                        (
                            syntax.values.range(),
                            format!("case {case} contains {actual} {}", value_noun(*actual)),
                        )
                    };
                Some(ParametrizeDiagnosticLocation {
                    primary: ParametrizeAnnotation::new(primary, primary_message),
                    secondary: vec![ParametrizeAnnotation::new(
                        syntax.names.range(),
                        format!("expects {expected} {}", value_noun(*expected)),
                    )],
                })
            }
            Self::UnknownName { name } => {
                name_diagnostic_location(&syntaxes, name, "not accepted by test", function)
            }
            Self::EmptyId | Self::CountChanged { .. } => None,
        }
    }
}

fn name_diagnostic_location(
    syntaxes: &[ParametrizeSyntax<'_>],
    name: &str,
    primary_message: &str,
    function: &StmtFunctionDef,
) -> Option<ParametrizeDiagnosticLocation> {
    let matching = syntaxes
        .iter()
        .filter(|syntax| !name_ranges(syntax.names, name).is_empty())
        .collect::<Vec<_>>();
    let syntax = select_unambiguous_syntax(matching)?;
    let primary = name_ranges(syntax.names, name).into_iter().next()?;
    let parameter_count = function.parameters.iter_non_variadic_params().count();
    let parameters_message = match parameter_count {
        0 => "test accepts no parameters",
        1 => "available parameter",
        _ => "available parameters",
    };
    Some(ParametrizeDiagnosticLocation {
        primary: ParametrizeAnnotation::new(primary, primary_message),
        secondary: vec![ParametrizeAnnotation::new(
            function.parameters.range,
            parameters_message,
        )],
    })
}

fn parametrize_syntaxes(function: &StmtFunctionDef) -> Vec<ParametrizeSyntax<'_>> {
    function
        .decorator_list
        .iter()
        .filter_map(|decorator| {
            let Expr::Call(call) = &decorator.expression else {
                return None;
            };
            let names = call
                .arguments
                .find_argument_value("argnames", 0)
                .or_else(|| call.arguments.find_argument_value("arg_names", 0))?;
            let values = call
                .arguments
                .find_argument_value("argvalues", 1)
                .or_else(|| call.arguments.find_argument_value("arg_values", 1))?;
            Some(ParametrizeSyntax {
                names,
                values,
                has_known_callee: is_parametrize_function(&call.func),
            })
        })
        .collect()
}

fn is_parametrize_function(expression: &Expr) -> bool {
    match expression {
        Expr::Name(name) => name.id == "parametrize",
        Expr::Attribute(attribute) => attribute.attr.id == "parametrize",
        _ => false,
    }
}

/// Selects the decorator whose literal names and error-specific shape match.
///
/// Dynamic syntax cannot always be resolved from the AST. In that case, a
/// location is returned only when the decorator call is otherwise unambiguous.
fn select_matching_syntax<'a, 'ast>(
    syntaxes: &'a [ParametrizeSyntax<'ast>],
    names: &str,
    predicate: impl Fn(&ParametrizeSyntax<'_>) -> bool,
) -> Option<&'a ParametrizeSyntax<'ast>> {
    let matching_names = syntaxes
        .iter()
        .filter(|syntax| {
            normalized_names(syntax.names)
                .is_some_and(|syntax_names| syntax_names.join(",") == names)
        })
        .collect::<Vec<_>>();

    let matching_error = matching_names
        .iter()
        .copied()
        .filter(|syntax| predicate(syntax))
        .collect::<Vec<_>>();
    select_unambiguous_syntax(matching_error)
        .or_else(|| select_unambiguous_syntax(matching_names))
        .or_else(|| {
            select_unambiguous_syntax(syntaxes.iter().filter(|syntax| predicate(syntax)).collect())
        })
        .or_else(|| select_unambiguous_syntax(syntaxes.iter().collect()))
}

fn select_unambiguous_syntax<'a, 'ast>(
    syntaxes: Vec<&'a ParametrizeSyntax<'ast>>,
) -> Option<&'a ParametrizeSyntax<'ast>> {
    if syntaxes.len() == 1 {
        return syntaxes.first().copied();
    }

    let mut recognized = syntaxes
        .into_iter()
        .filter(|syntax| syntax.has_known_callee);
    let syntax = recognized.next()?;
    recognized.next().is_none().then_some(syntax)
}

fn normalized_names(expression: &Expr) -> Option<Vec<&str>> {
    match expression {
        Expr::StringLiteral(string) => {
            Some(string.value.to_str().split(',').map(str::trim).collect())
        }
        Expr::List(list) => list.elts.iter().map(string_value).collect(),
        Expr::Tuple(tuple) => tuple.elts.iter().map(string_value).collect(),
        _ => None,
    }
}

fn string_value(expression: &Expr) -> Option<&str> {
    let Expr::StringLiteral(string) = expression else {
        return None;
    };
    Some(string.value.to_str())
}

fn name_ranges(expression: &Expr, target: &str) -> Vec<TextRange> {
    match expression {
        Expr::StringLiteral(string) => string
            .value
            .to_str()
            .split(',')
            .map(str::trim)
            .filter(|name| *name == target)
            .map(|_| expression.range())
            .collect(),
        Expr::List(list) => list
            .elts
            .iter()
            .filter(|element| string_value(element) == Some(target))
            .map(Ranged::range)
            .collect(),
        Expr::Tuple(tuple) => tuple
            .elts
            .iter()
            .filter(|element| string_value(element) == Some(target))
            .map(Ranged::range)
            .collect(),
        _ => Vec::new(),
    }
}

fn sequence_elements(expression: &Expr) -> Option<&[Expr]> {
    match expression {
        Expr::List(list) => Some(&list.elts),
        Expr::Tuple(tuple) => Some(&tuple.elts),
        _ => None,
    }
}

fn case_expression<'a>(syntax: &'a ParametrizeSyntax<'_>, case: usize) -> Option<&'a Expr> {
    sequence_elements(syntax.values)?.get(case - 1)
}

fn expression_arity(expression: &Expr) -> Option<usize> {
    match expression {
        Expr::List(list) => Some(list.elts.len()),
        Expr::Tuple(tuple) => Some(tuple.elts.len()),
        Expr::Call(call) if is_param_function(&call.func) => Some(call.arguments.args.len()),
        Expr::Name(_) | Expr::Attribute(_) | Expr::Subscript(_) | Expr::Call(_) => None,
        _ => Some(1),
    }
}

fn is_param_function(expression: &Expr) -> bool {
    match expression {
        Expr::Name(name) => name.id == "param",
        Expr::Attribute(attribute) => attribute.attr.id == "param",
        _ => false,
    }
}

/// A single set of parameter values for a parametrized test.
///
/// Represents one "row" of test data that will be used to run the test
/// function once, along with any tags specific to this parameter set.
#[derive(Debug, Clone)]
pub struct Parametrization {
    /// The argument values for this test variant.
    pub(crate) values: Vec<Arc<Py<PyAny>>>,

    /// Tags specific to this parameter set (e.g., marks on pytest.param).
    pub(crate) tags: Tags,

    /// Explicit display ID.
    pub(crate) id: Option<String>,

    /// Value-derived display ID for partially explicit stacked parametrization.
    pub(crate) default_id: String,
}

impl Parametrization {
    fn tags(&self) -> &Tags {
        &self.tags
    }
}

impl From<PyRef<'_, Param>> for Parametrization {
    fn from(param: PyRef<'_, Param>) -> Self {
        Self {
            values: param.values.clone(),
            tags: param.tags.clone(),
            id: param.id.clone(),
            default_id: param.default_id.clone(),
        }
    }
}

/// A value delivered to the fixture and the lifetime selected by the case.
#[derive(Debug, Clone)]
pub struct FixtureParameter {
    pub(crate) value: Arc<Py<PyAny>>,
    pub(crate) scope: Option<FixtureScope>,

    /// Only this parameter's own mark may cover its fixture's setup exception.
    pub(crate) setup_xfail: Option<Arc<ExpectFailTag>>,
}

/// Named parameter values for a single test invocation.
///
/// Maps parameter names to their values, combining multiple
/// `@parametrize` decorators into a single set of arguments.
#[derive(Debug, Clone, Default)]
pub struct ParametrizationArgs {
    /// Mapping of parameter name to its value.
    pub(crate) values: HashMap<String, Arc<Py<PyAny>>>,

    /// Values passed to fixtures through request.param.
    pub(crate) indirect: HashMap<String, FixtureParameter>,

    /// Combined tags from all parameter sets.
    pub(crate) tags: Tags,

    /// Zero-based declaration index of each parametrized argument, independent of execution order.
    pub(crate) parameter_indices: BTreeMap<String, usize>,

    id: String,
    has_explicit_id: bool,
}

impl ParametrizationArgs {
    fn extend(&mut self, other: Self) {
        self.values.extend(other.values);
        self.parameter_indices.extend(other.parameter_indices);
        // Keep the worker's mixed-radix indices intact while displaying the
        // backend first, as pytest does for its module-scoped fixture.
        let backend = other.indirect.contains_key("anyio_backend");
        self.indirect.extend(other.indirect);
        self.tags.extend(&other.tags);
        if backend && !self.id.is_empty() {
            self.id = format!("{}-{}", other.id, self.id);
            self.has_explicit_id = true;
            return;
        }
        if !self.id.is_empty() && !other.id.is_empty() {
            self.id.push('-');
        }
        self.id.push_str(&other.id);
        self.has_explicit_id |= other.has_explicit_id;
    }

    pub(crate) fn id(&self) -> Option<&str> {
        self.has_explicit_id.then_some(self.id.as_str())
    }

    /// Returns the display ID pytest uses for a concrete node, including
    /// IDs derived from parameter values when no explicit ID was supplied.
    pub(crate) fn display_id(&self) -> Option<&str> {
        (!self.id.is_empty()).then_some(self.id.as_str())
    }
}

/// Lazily expanded Cartesian product of stacked parametrization decorators.
#[derive(Debug)]
pub struct ParameterPlan {
    dimensions: Vec<Vec<ParametrizationArgs>>,
}

impl ParameterPlan {
    pub(super) fn new(dimensions: Vec<Vec<ParametrizationArgs>>) -> Self {
        Self { dimensions }
    }

    /// Uses function scope for mixed cases and the narrowest fixture scope for indirect-only cases.
    pub(crate) fn set_indirect_scopes(
        &mut self,
        mut fixture_scope: impl FnMut(&str) -> Option<FixtureScope>,
    ) {
        for dimension in &mut self.dimensions {
            let Some(first) = dimension.first() else {
                continue;
            };
            let inferred = if first.values.is_empty() {
                first
                    .indirect
                    .keys()
                    .filter_map(|name| fixture_scope(name))
                    .min()
                    .unwrap_or_default()
            } else {
                FixtureScope::Function
            };
            for case in dimension {
                for param in case.indirect.values_mut() {
                    param.scope.get_or_insert(inferred);
                }
            }
        }
    }

    /// Adds a worker-resolved fixture dimension with its declared lifetime.
    pub(crate) fn push_fixture(
        &mut self,
        dimension: &[ParametrizationArgs],
        scope: FixtureScope,
    ) -> usize {
        let mut cases = dimension.to_vec();
        for case in &mut cases {
            for parameter in case.indirect.values_mut() {
                parameter.scope = Some(scope);
            }
        }
        self.dimensions.push(cases);
        dimension.len()
    }

    /// Schedule only tests that have a shared parameter. Ordinary tests retain
    /// the original cursor without allocating any scheduling metadata.
    pub(crate) fn shared_schedule(&self) -> Option<Box<SharedSchedule>> {
        if !self
            .dimensions
            .iter()
            .any(|axis| shared_parameter(axis).is_some())
        {
            return None;
        }
        let mut axes = Vec::new();
        let mut dimensions = Vec::new();
        let mut batch = 1usize;
        let mut total = 1usize;
        for axis in self.dimensions.iter().rev() {
            let radix = axis.len();
            let shared = shared_parameter(axis);
            if let Some((name, scope)) = shared {
                axes.push((name.to_owned(), scope, radix));
            } else {
                batch = batch.checked_mul(radix)?;
            }
            dimensions.push((total, radix, shared.is_some()));
            total = total.checked_mul(radix)?;
        }
        if total == 0 {
            return None;
        }
        Some(Box::new(SharedSchedule {
            axes,
            dimensions,
            batch,
            total,
        }))
    }
}

/// A multi-argument indirect mark varies several fixtures together. Leave it
/// in the local batch until its joint lifetime can be represented.
fn shared_parameter(axis: &[ParametrizationArgs]) -> Option<(&str, FixtureScope)> {
    let first = axis.first()?;
    if first.indirect.len() != 1 {
        return None;
    }
    let (name, parameter) = first.indirect.iter().next()?;
    let scope = parameter.scope?;
    (scope != FixtureScope::Function).then_some((name.as_str(), scope))
}

/// Shared parameters form outer rounds. Each consumer runs its local cases
/// inside a round, retaining the original case indices for filtering and retries.
pub struct SharedSchedule {
    /// Module-local grouping key in least-significant dimension order.
    pub(crate) axes: Vec<(String, FixtureScope, usize)>,

    /// Original stride, radix and whether this dimension advances per round.
    dimensions: Vec<(usize, usize, bool)>,

    /// Number of local cases for this consumer per shared combination.
    pub(crate) batch: usize,

    /// Full product including local parameters and runtime fixture dimensions.
    pub(crate) total: usize,
}

impl SharedSchedule {
    pub(crate) fn rounds(&self) -> usize {
        self.total / self.batch
    }

    /// Alternate direction across shared dimensions to keep the last active
    /// fixture when an outer value changes. Local cases retain declaration order.
    pub(crate) fn case_index(&self, position: usize) -> Option<usize> {
        if position >= self.total {
            return None;
        }
        let mut round = position / self.batch;
        let mut local = position % self.batch;
        let mut index = 0;
        for &(stride, radix, shared) in &self.dimensions {
            let cursor = if shared { &mut round } else { &mut local };
            let digit = *cursor % radix;
            *cursor /= radix;
            let digit = if shared && !cursor.is_multiple_of(2) {
                radix - 1 - digit
            } else {
                digit
            };
            index += digit * stride;
        }
        Some(index)
    }
}

impl IntoIterator for ParameterPlan {
    type Item = ParametrizationArgs;
    type IntoIter = ParameterPlanIterator;

    fn into_iter(self) -> Self::IntoIter {
        let complete = self.dimensions.iter().any(Vec::is_empty);
        let indices = vec![0; self.dimensions.len()];
        ParameterPlanIterator {
            dimensions: self.dimensions,
            indices,
            complete,
        }
    }
}

/// Mixed-radix iterator that materializes only the next parameter combination.
pub struct ParameterPlanIterator {
    dimensions: Vec<Vec<ParametrizationArgs>>,
    indices: Vec<usize>,
    complete: bool,
}

impl Iterator for ParameterPlanIterator {
    type Item = ParametrizationArgs;

    fn next(&mut self) -> Option<Self::Item> {
        if self.complete {
            return None;
        }

        if self.dimensions.is_empty() {
            self.complete = true;
            return Some(ParametrizationArgs::default());
        }

        let mut combination = ParametrizationArgs::default();
        for (dimension, index) in self.dimensions.iter().zip(&self.indices) {
            combination.extend(dimension[*index].clone());
        }

        self.advance();
        Some(combination)
    }

    fn nth(&mut self, n: usize) -> Option<Self::Item> {
        if !self.skip(n) {
            return None;
        }
        self.next()
    }
}

impl ParameterPlanIterator {
    /// Rewinds the mixed-radix cursor and returns one case by its stable index.
    ///
    /// Scheduling can request sparse cases in a different order than their
    /// natural expansion. Reusing this cursor keeps that operation bounded by
    /// the number of dimensions instead of materializing the Cartesian product.
    pub(crate) fn seek(&mut self, index: usize) -> Option<ParametrizationArgs> {
        self.indices.fill(0);
        self.complete = self.dimensions.iter().any(Vec::is_empty);
        self.nth(index)
    }

    /// Advances mixed-radix indices without materializing skipped combinations.
    fn skip(&mut self, mut count: usize) -> bool {
        if self.complete {
            return false;
        }
        if self.dimensions.is_empty() {
            if count == 0 {
                return true;
            }
            self.complete = true;
            return false;
        }

        for dimension_index in (0..self.indices.len()).rev() {
            let radix = self.dimensions[dimension_index].len();
            let quotient = count / radix;
            let remainder = count % radix;
            let (sum, overflow) = self.indices[dimension_index].overflowing_add(remainder);
            if overflow || sum >= radix {
                self.indices[dimension_index] = sum.wrapping_sub(radix);
                count = quotient + 1;
            } else {
                self.indices[dimension_index] = sum;
                count = quotient;
            }
        }

        if count == 0 {
            true
        } else {
            self.complete = true;
            false
        }
    }

    fn advance(&mut self) {
        for dimension_index in (0..self.indices.len()).rev() {
            self.indices[dimension_index] += 1;
            if self.indices[dimension_index] < self.dimensions[dimension_index].len() {
                return;
            }
            self.indices[dimension_index] = 0;
        }
        self.complete = true;
    }
}

fn make_unique_parametrize_ids(parametrizations: &mut [ParametrizationArgs]) {
    let mut id_counts = HashMap::new();
    for parametrization in &*parametrizations {
        if !parametrization.id.is_empty() {
            *id_counts.entry(parametrization.id.clone()).or_insert(0) += 1;
        }
    }

    let mut used_ids = parametrizations
        .iter()
        .map(|parametrization| parametrization.id.clone())
        .collect::<HashSet<_>>();
    let mut id_suffixes = HashMap::new();
    for parametrization in parametrizations {
        if id_counts.get(&parametrization.id).copied().unwrap_or(0) < 2 {
            continue;
        }

        let id = &parametrization.id;
        let separator = if id.ends_with(|character: char| character.is_ascii_digit()) {
            "_"
        } else {
            ""
        };
        let counter = id_suffixes.entry(id.clone()).or_insert(0);
        loop {
            let candidate = format!("{id}{separator}{counter}");
            *counter += 1;
            if used_ids.insert(candidate.clone()) {
                parametrization.id = candidate;
                break;
            }
        }
    }
}

/// Builds pytest-compatible display identity from Python values.
pub fn default_param_id(py: Python<'_>, values: &[Arc<Py<PyAny>>]) -> String {
    values
        .iter()
        .filter_map(|value| value.cast_bound::<PyAny>(py).ok())
        .map(display_value)
        .collect::<Vec<_>>()
        .join("-")
}

/// Normalize argument names from Python into a `Vec<String>`.
///
/// Handles both input formats for parameter names:
/// - A list of strings: `["arg1", "arg2"]`
/// - A single comma-separated string: `"arg1, arg2"` or just `"arg1"`
fn normalize_arg_names(arg_names: &Bound<'_, PyAny>) -> PyResult<Vec<String>> {
    if let Ok(names) = arg_names.extract::<Vec<String>>() {
        return Ok(names);
    }
    if let Ok(name) = arg_names.extract::<String>() {
        return Ok(name.split(',').map(|s| s.trim().to_string()).collect());
    }
    Err(PyValueError::new_err(
        "pytest parametrize mark argnames must be a string or list of strings",
    ))
}

/// Parse parametrize arguments from Python objects.
///
/// This helper function handles multiple input formats:
/// - `("arg1, arg2", [(1, 2), (3, 4)])` - comma-separated arg names with tuple values
/// - `("arg1", [3, 4])` - single arg name with scalar values
/// - `(["arg1", "arg2"], [(1, 2), (3, 4)])` - list of arg names with tuple values
/// - `(["arg1", "arg2"], [pytest.param(1, 2), ...])` - list of arg names with param values
/// - `(["arg1"], [pytest.param(1), ...])` - single-element list with param values
pub(super) fn parse_parametrize_args(
    arg_names: &Bound<'_, PyAny>,
    arg_values: &Bound<'_, PyAny>,
    globals: Option<&Bound<'_, PyDict>>,
) -> PyResult<(Vec<String>, Vec<Parametrization>)> {
    let py = arg_values.py();
    let names = normalize_arg_names(arg_names)?;
    let values = arg_values
        .try_iter()
        .map_err(|_| {
            PyValueError::new_err("pytest parametrize mark argvalues must be an iterable")
        })?
        .map(|value| value.map(Bound::unbind))
        .collect::<PyResult<Vec<_>>>()?;
    let expect_multiple = names.len() > 1;
    let parametrizations = values
        .into_iter()
        .map(|param| handle_custom_parametrize_param(py, param, expect_multiple, globals))
        .collect::<PyResult<Vec<_>>>()?;
    Ok((names, parametrizations))
}

/// Applies an ID iterable or callable without replacing IDs embedded in `param(...)` values.
pub(super) fn apply_parametrize_ids(
    ids: Option<&Bound<'_, PyAny>>,
    parametrizations: &mut [Parametrization],
) -> PyResult<()> {
    let Some(ids) = ids else {
        return Ok(());
    };
    if ids.is_none() {
        return Ok(());
    }
    if ids.is_callable() {
        let py = ids.py();
        for parametrization in parametrizations {
            if parametrization.id.is_some() {
                continue;
            }
            let mut parts = Vec::with_capacity(parametrization.values.len());
            for value in &parametrization.values {
                let generated = ids.call1((value.bind(py),))?;
                if generated.is_none() {
                    parts.push(display_value(value.bind(py)));
                } else {
                    parts.push(generated.to_string());
                }
            }
            parametrization.id = Some(parts.join("-"));
        }
        return Ok(());
    }
    // pytest checks sized inputs up front, but consumes at most one ID per
    // case from unsized iterators (which may be infinite).
    match ids.len() {
        Ok(0) => return Ok(()),
        Ok(count) if count != parametrizations.len() => {
            return Err(PyValueError::new_err(format!(
                "{} parameter sets specified, with different number of ids: {count}",
                parametrizations.len(),
            )));
        }
        Err(error) if !error.is_instance_of::<PyTypeError>(ids.py()) => return Err(error),
        _ => {}
    }
    let invalid_ids = || {
        PyValueError::new_err("parametrize ids must be an iterable of strings, integers, or None")
    };
    let ids = ids.try_iter().map_err(|_| invalid_ids())?;
    for (parametrization, id) in parametrizations.iter_mut().zip(ids) {
        let id = id?;
        let id = if id.is_instance_of::<PyInt>() {
            Some(id.str()?.to_string())
        } else {
            id.extract::<Option<String>>().map_err(|_| invalid_ids())?
        };
        if parametrization.id.is_none() {
            parametrization.id = id;
        }
    }
    Ok(())
}

/// Loads fixture parameter values as one dimension, preserving IDs and case markers.
pub fn fixture_parameters(
    name: &str,
    values: Option<&Bound<'_, PyAny>>,
    ids: Option<&Bound<'_, PyAny>>,
    globals: Option<&Bound<'_, PyDict>>,
) -> PyResult<Option<Vec<ParametrizationArgs>>> {
    let Some(values) = values.filter(|values| !values.is_none()) else {
        return Ok(None);
    };
    let names = pyo3::types::PyString::new(values.py(), name);
    let (names, mut cases) = parse_parametrize_args(names.as_any(), values, globals)?;
    if cases.iter().any(|case| case.values.len() != 1) {
        return Err(PyValueError::new_err(format!(
            "fixture '{name}' requires one value per parameter case"
        )));
    }
    apply_parametrize_ids(ids, &mut cases)?;
    if cases.is_empty() {
        return Ok(Some(vec![ParametrizationArgs {
            id: "empty".to_string(),
            has_explicit_id: true,
            tags: Tags::new(vec![super::Tag::Skip(super::SkipTag::new(
                Vec::new(),
                Some(format!("fixture '{name}' has no parameters")),
            ))]),
            ..ParametrizationArgs::default()
        }]));
    }
    let mut tag = ParametrizeTag::new(names.clone(), cases);
    if name == "anyio_backend" {
        tag.use_pytest_ids(values.py());
    }
    tag.indirect = names.into_iter().collect();
    Ok(Some(tag.each_arg_value()))
}

/// Validates the boolean or explicit set of fixture names in a parametrization.
pub(super) fn indirect_names(
    indirect: Option<&Bound<'_, PyAny>>,
    names: &[String],
) -> PyResult<HashSet<String>> {
    let Some(indirect) = indirect else {
        return Ok(HashSet::new());
    };
    if indirect.is_instance_of::<pyo3::types::PyBool>() {
        return if indirect.is_truthy()? {
            Ok(names.iter().cloned().collect())
        } else {
            Ok(HashSet::new())
        };
    }
    let selected = indirect.extract::<Vec<String>>().map_err(|_| {
        PyValueError::new_err("indirect must be a boolean or a sequence of parameter names")
    })?;
    if let Some(name) = selected.iter().find(|name| !names.contains(name)) {
        return Err(PyValueError::new_err(format!(
            "indirect fixture '{name}' is not a parametrized argument"
        )));
    }
    Ok(selected.into_iter().collect())
}

/// Represents different argument names and values that can be given to a test.
///
/// This is most useful to repeat a test multiple times with different arguments instead of duplicating the test.
#[derive(Debug, Clone)]
pub struct ParametrizeTag {
    /// The names and values of the arguments
    ///
    /// These are used as keyword argument names for the test function.
    names: Vec<String>,
    indirect: HashSet<String>,
    scope: Option<FixtureScope>,
    parametrizations: Vec<Parametrization>,
}

/// Extract argnames and argvalues from a pytest parametrize mark.
///
/// Handles both positional args and keyword arguments in any combination:
/// - `@pytest.mark.parametrize("x", [1, 2])` - both positional
/// - `@pytest.mark.parametrize(argnames="x", argvalues=[1, 2])` - both kwargs
/// - `@pytest.mark.parametrize("x", argvalues=[1, 2])` - mixed
/// - `@pytest.mark.parametrize(argnames="x", [1, 2])` - mixed
struct ExtractedParametrizeArgs<'py> {
    names: Bound<'py, PyAny>,
    values: Bound<'py, PyAny>,
    ids: Option<Bound<'py, PyAny>>,
    indirect: Option<Bound<'py, PyAny>>,
    scope: Option<FixtureScope>,
}

fn extract_parametrize_args<'py>(
    py_mark: &Bound<'py, PyAny>,
) -> PyResult<ExtractedParametrizeArgs<'py>> {
    let args = py_mark.getattr("args")?;
    let kwargs = py_mark.getattr("kwargs")?;
    let positional = args.len()?;
    let argument = |index: usize, name: &str| {
        if index < positional {
            args.get_item(index).map(Some)
        } else if kwargs.contains(name)? {
            kwargs.get_item(name).map(Some)
        } else {
            Ok(None)
        }
    };
    let arg_names = argument(0, "argnames")?
        .ok_or_else(|| PyValueError::new_err("pytest parametrize mark requires argnames"))?;
    let arg_values = argument(1, "argvalues")?
        .ok_or_else(|| PyValueError::new_err("pytest parametrize mark requires argvalues"))?;
    let ids = argument(3, "ids")?;

    let indirect = argument(2, "indirect")?;
    let scope = argument(4, "scope")?
        .filter(|scope| !scope.is_none())
        .map(|scope| {
            FixtureScope::try_from(scope.extract::<String>()?).map_err(PyValueError::new_err)
        })
        .transpose()?;

    Ok(ExtractedParametrizeArgs {
        names: arg_names,
        values: arg_values,
        ids,
        indirect,
        scope,
    })
}

impl ParametrizeTag {
    /// Combined backend IDs use bare scalar values and positional fallbacks
    /// for opaque values. An explicit pytest ID always takes precedence.
    pub(super) fn use_pytest_ids(&mut self, py: Python<'_>) {
        for (index, case) in self.parametrizations.iter_mut().enumerate() {
            case.id.get_or_insert_with(|| {
                self.names
                    .iter()
                    .zip(&case.values)
                    .map(|(name, value)| {
                        let value = value.bind(py);
                        if value.is_none()
                            || value.is_instance_of::<PyString>()
                            || value.is_instance_of::<PyInt>()
                            || value.is_instance_of::<PyFloat>()
                        {
                            value.to_string()
                        } else {
                            format!("{name}{index}")
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("-")
            });
        }
    }

    pub(super) fn names(&self) -> &[String] {
        &self.names
    }

    pub(super) fn indirect(&self) -> &HashSet<String> {
        &self.indirect
    }

    /// Returns tag sets attached to individual parameter cases.
    pub(super) fn parameter_tags(&self) -> impl Iterator<Item = &Tags> {
        self.parametrizations.iter().map(Parametrization::tags)
    }

    fn new(names: Vec<String>, parametrizations: Vec<Parametrization>) -> Self {
        Self {
            names,
            indirect: HashSet::new(),
            scope: None,
            parametrizations,
        }
    }

    pub(super) fn from_karva(
        arg_names: Vec<String>,
        arg_values: Vec<Param>,
        indirect: HashSet<String>,
        scope: Option<FixtureScope>,
    ) -> Self {
        let mut tag = Self::new(
            arg_names,
            arg_values
                .into_iter()
                .map(
                    |Param {
                         values: param_values,
                         tags,
                         id,
                         default_id,
                     }| Parametrization {
                        values: param_values,
                        tags,
                        id,
                        default_id,
                    },
                )
                .collect(),
        );
        tag.indirect = indirect;
        tag.scope = scope;
        tag
    }

    pub(super) fn try_from_pytest_mark(
        py_mark: &Bound<'_, PyAny>,
        globals: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<Option<Self>> {
        let ExtractedParametrizeArgs {
            names,
            values,
            ids,
            indirect,
            scope,
        } = extract_parametrize_args(py_mark)?;

        let (arg_names, mut parametrizations) = parse_parametrize_args(&names, &values, globals)?;
        apply_parametrize_ids(ids.as_ref(), &mut parametrizations)?;

        // Pytest keeps one skipped row so stacked parameters still expand.
        // The placeholders preserve arity and never reach fixtures or the test.
        if parametrizations.is_empty() {
            let mut tags = Tags::default();
            tags.add_skip(format!(
                "got empty parameter set for ({})",
                arg_names.join(", ")
            ));
            let placeholder = Arc::new(py_mark.py().None());
            parametrizations.push(Parametrization {
                values: vec![placeholder; arg_names.len()],
                tags,
                id: Some("NOTSET".to_owned()),
                default_id: String::new(),
            });
        }

        let mut tag = Self::new(arg_names, parametrizations);
        tag.indirect = indirect_names(indirect.as_ref(), &tag.names)?;
        tag.scope = scope;
        Ok(Some(tag))
    }

    pub(super) fn validate<'a>(
        &'a self,
        mut accepts_name: impl FnMut(&str) -> bool,
        seen_names: &mut HashSet<&'a str>,
    ) -> Result<(), InvalidParametrizeError> {
        for name in &self.names {
            if name == "request" {
                return Err(InvalidParametrizeError::ReservedRequest);
            }
            if name.is_empty() {
                return Err(InvalidParametrizeError::EmptyName);
            }
            if !is_identifier(name) {
                return Err(InvalidParametrizeError::InvalidName { name: name.clone() });
            }
            if !seen_names.insert(name) {
                return Err(InvalidParametrizeError::DuplicateName { name: name.clone() });
            }
        }

        if self.parametrizations.is_empty() {
            return Err(InvalidParametrizeError::EmptyCases {
                names: self.names.join(","),
            });
        }

        let expected = self.names.len();
        let names = self.names.join(",");
        for (index, parametrization) in self.parametrizations.iter().enumerate() {
            let actual = parametrization.values.len();
            if actual != expected {
                return Err(InvalidParametrizeError::WrongArity {
                    names,
                    case: index + 1,
                    expected,
                    actual,
                });
            }
        }

        for name in &self.names {
            if !self.indirect.contains(name) && !accepts_name(name) {
                return Err(InvalidParametrizeError::UnknownName { name: name.clone() });
            }
        }

        Ok(())
    }

    /// Number of cases this tag produces by itself.
    pub(super) fn case_count(&self) -> usize {
        self.parametrizations.len()
    }

    /// Returns each parameterize case.
    ///
    /// Each [`HashMap`] is used as keyword arguments for the test function.
    pub(super) fn each_arg_value(&self) -> Vec<ParametrizationArgs> {
        let total_combinations = self.parametrizations.len();
        let mut param_args = Vec::with_capacity(total_combinations);

        for (index, parametrization) in self.parametrizations.iter().enumerate() {
            let mut current_parameratisation = HashMap::with_capacity(self.names.len());
            let mut indirect = HashMap::new();
            for (arg_name, arg_value) in self.names.iter().zip(parametrization.values.iter()) {
                if self.indirect.contains(arg_name) {
                    indirect.insert(
                        arg_name.clone(),
                        FixtureParameter {
                            value: Arc::clone(arg_value),
                            scope: self.scope,
                            setup_xfail: parametrization.tags().inner.iter().find_map(|tag| {
                                match tag {
                                    Tag::ExpectFail(policy) => Some(Arc::new(policy.clone())),
                                    _ => None,
                                }
                            }),
                        },
                    );
                } else {
                    current_parameratisation.insert(arg_name.clone(), Arc::clone(arg_value));
                }
            }
            let current_param_args = ParametrizationArgs {
                values: current_parameratisation,
                parameter_indices: self
                    .names
                    .iter()
                    .map(|name| (name.clone(), index))
                    .collect(),
                indirect,
                tags: parametrization.tags().clone(),
                id: parametrization
                    .id
                    .clone()
                    .unwrap_or_else(|| parametrization.default_id.clone()),
                has_explicit_id: parametrization.id.is_some() || !self.indirect.is_empty(),
            };
            param_args.push(current_param_args);
        }
        make_unique_parametrize_ids(&mut param_args);
        param_args
    }
}

/// Check for instances of `pytest.ParameterSet` and extract the parameters
/// from it. Also handles regular tuples by extracting their values.
fn handle_custom_parametrize_param(
    py: Python,
    param: Py<PyAny>,
    expect_multiple: bool,
    globals: Option<&Bound<'_, PyDict>>,
) -> PyResult<Parametrization> {
    let param_arc = Arc::new(param);
    let default_parametrization = || Parametrization {
        values: vec![Arc::clone(&param_arc)],
        tags: Tags::default(),
        id: None,
        default_id: default_param_id(py, &[Arc::clone(&param_arc)]),
    };

    if let Ok(param_bound) = param_arc.cast_bound::<Param>(py) {
        let param_ref = param_bound.borrow();
        return Ok(Parametrization::from(param_ref));
    }

    let Ok(bound_param) = param_arc.clone_ref(py).into_bound_py_any(py) else {
        return Ok(default_parametrization());
    };

    let is_parameter_set = match bound_param.get_type().name() {
        Ok(type_name) => match type_name.to_str() {
            Ok(type_name) => type_name.contains("ParameterSet"),
            Err(err) => {
                tracing::warn!("Failed to inspect parametrized value type name: {err}");
                false
            }
        },
        Err(err) => {
            tracing::warn!("Failed to inspect parametrized value type: {err}");
            false
        }
    };

    if is_parameter_set {
        let values: Vec<Arc<Py<PyAny>>> = bound_param
            .getattr("values")
            .and_then(|v| v.extract::<Vec<Py<PyAny>>>())
            .map(|v| v.into_iter().map(Arc::new).collect())
            .unwrap_or_else(|_| vec![Arc::clone(&param_arc)]);

        let tags = match bound_param.getattr("marks") {
            Ok(m) => {
                let marks = m.into_py_any(py)?;
                Tags::from_pytest_marks(py, &marks, globals)?.unwrap_or_default()
            }
            Err(err) => {
                tracing::warn!("Failed to inspect pytest.param marks: {err}");
                Tags::default()
            }
        };

        let parameter_id = bound_param.getattr("id")?;
        let id = if parameter_id.is_none() {
            None
        } else {
            Some(parameter_id.extract::<String>()?)
        };
        let default_id = default_param_id(py, &values);

        Ok(Parametrization {
            values,
            tags,
            id,
            default_id,
        })
    } else if expect_multiple && let Ok(params) = bound_param.extract::<Vec<Py<PyAny>>>() {
        let values = params.into_iter().map(Arc::new).collect::<Vec<_>>();
        Ok(Parametrization {
            default_id: default_param_id(py, &values),
            values,
            tags: Tags::default(),
            id: None,
        })
    } else {
        Ok(default_parametrization())
    }
}

#[cfg(test)]
mod tests {
    use super::{ParameterPlan, ParametrizationArgs};

    fn args(id: &str) -> ParametrizationArgs {
        ParametrizationArgs {
            id: id.to_string(),
            has_explicit_id: true,
            ..ParametrizationArgs::default()
        }
    }

    #[test]
    fn parameter_plan_preserves_stacked_decorator_order() {
        let combinations = ParameterPlan::new(vec![
            vec![args("a0"), args("a1")],
            vec![args("b0"), args("b1"), args("b2")],
        ])
        .into_iter()
        .filter_map(|arguments| arguments.id().map(str::to_string))
        .collect::<Vec<_>>();

        assert_eq!(
            combinations,
            ["a0-b0", "a0-b1", "a0-b2", "a1-b0", "a1-b1", "a1-b2"]
        );
    }

    #[test]
    fn reflected_order_preserves_indices_across_odd_and_even_dimensions() {
        let schedule = super::SharedSchedule {
            axes: Vec::new(),
            dimensions: vec![(1, 2, true), (2, 3, true), (6, 2, true)],
            batch: 1,
            total: 12,
        };
        let order = (0..12)
            .filter_map(|index| schedule.case_index(index))
            .collect::<Vec<_>>();
        assert_eq!(order, [0, 1, 3, 2, 4, 5, 11, 10, 8, 9, 7, 6]);
    }

    #[test]
    fn parameter_plan_emits_one_case_without_parametrization() {
        let combinations = ParameterPlan::new(Vec::new())
            .into_iter()
            .collect::<Vec<_>>();

        assert_eq!(combinations.len(), 1);
        assert_eq!(combinations[0].id(), None);
    }

    #[test]
    fn parameter_plan_jumps_to_requested_combination() {
        let mut combinations = ParameterPlan::new(vec![
            vec![args("a0"), args("a1")],
            vec![args("b0"), args("b1"), args("b2")],
        ])
        .into_iter();

        assert_eq!(
            combinations.nth(4).map(|args| args.id),
            Some("a1-b1".to_string())
        );
        assert_eq!(
            combinations.next().map(|args| args.id),
            Some("a1-b2".to_string())
        );
        assert!(combinations.nth(usize::MAX).is_none());
    }

    #[test]
    fn parameter_plan_seeks_sparse_combinations_without_expanding_them() {
        let mut combinations = ParameterPlan::new(vec![
            vec![args("a0"), args("a1")],
            vec![args("b0"), args("b1"), args("b2")],
        ])
        .into_iter();

        assert_eq!(
            combinations
                .seek(5)
                .and_then(|args| args.id().map(str::to_string)),
            Some("a1-b2".to_string())
        );
        assert_eq!(
            combinations
                .seek(0)
                .and_then(|args| args.id().map(str::to_string)),
            Some("a0-b0".to_string())
        );
    }
}
