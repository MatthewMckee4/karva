use std::rc::Rc;

use karva_python_semantic::QualifiedFunctionName;
use pyo3::prelude::*;
use pyo3::types::{PyList, PyModule};
use ruff_python_ast::{Parameters, StmtFunctionDef};
use ruff_source_file::SourceFile;
use ruff_text_size::TextRange;

use crate::discovery::DiscoveredModule;
use crate::discovery::models::definition::TestDefinition;
use crate::extensions::fixtures::DiscoveredFixture;
use crate::extensions::tags::Tags;

/// Describes how to bind a method again for each test attempt.
#[derive(Debug)]
pub(in crate::discovery) struct Method {
    pub(in crate::discovery) class: Py<PyAny>,
    pub(in crate::discovery) name: String,
    pub(in crate::discovery) has_receiver: bool,
    pub(in crate::discovery) unittest: bool,
}

/// Runtime objects used for one class test invocation and its xUnit hooks.
pub struct MethodAttempt {
    pub(crate) callable: Py<PyAny>,
    pub(crate) setup: Option<Py<PyAny>>,
    pub(crate) teardown: Option<Py<PyAny>>,
    /// Shared by method hooks, function-scoped fixtures and the test body.
    pub(crate) instance: Option<Py<PyAny>>,
}

/// A source selector and its runtime binding, resolved together at import.
pub(in crate::discovery) struct Binding {
    pub(in crate::discovery) selector: String,
    pub(in crate::discovery) function: Py<PyAny>,
    pub(in crate::discovery) method: Option<Method>,
    pub(in crate::discovery) source_file: Option<SourceFile>,
}

/// Parametrize cases one worker runs.
#[derive(Clone, Debug, Default)]
pub struct SelectedCases {
    /// Case indices to run, or `None` for every case.
    pub(crate) indices: Option<Vec<usize>>,

    /// Number of cases the controller divided among workers, if it did.
    ///
    /// The controller counts cases without running the module. If the module
    /// produces another number, some cases would run nowhere.
    pub(crate) counted: Option<usize>,
}

/// Represents a single executable test discovered from Python source code.
///
/// Contains all the information needed to execute a test, including the
/// test's qualified name, source definition, Python callable, and tags.
#[derive(Debug)]
pub struct DiscoveredTestFunction {
    /// Immutable source identity and test-kind-specific syntax.
    definition: Rc<TestDefinition>,

    /// Reference to the actual Python callable object.
    pub(crate) py_function: Py<PyAny>,

    method: Option<Method>,

    /// Fixtures declared on this test's class, resolved before module fixtures.
    pub(crate) class_fixtures: Rc<[DiscoveredFixture]>,

    /// Decorator tags like parametrize, skip, xfail, etc.
    pub(crate) tags: Tags,

    /// Parametrize cases requested by the user or assigned by the controller.
    pub(crate) cases: SelectedCases,

    /// Effective callable parameter names for doctests and decorated functions
    /// with a replacement signature. `None` keeps the source signature as the authority.
    runtime_parameters: Option<Vec<String>>,
}

impl DiscoveredTestFunction {
    #[expect(clippy::too_many_arguments)]
    pub(in crate::discovery) fn new_function(
        py: Python<'_>,
        module: &DiscoveredModule,
        py_module: &Bound<'_, PyModule>,
        module_tags: &Tags,
        stmt_function_def: Rc<StmtFunctionDef>,
        binding: Binding,
        cases: SelectedCases,
        class_fixtures: Rc<[DiscoveredFixture]>,
    ) -> PyResult<Self> {
        let Binding {
            selector,
            function: py_function,
            method,
            source_file,
        } = binding;
        let name = QualifiedFunctionName::new(selector, module.module_path().clone());

        let mut tags = Tags::from_py_any(py, &py_function, Some(&stmt_function_def))?;
        tags.inherit(module_tags);
        if let Ok(marks) = py_module.getattr("pytestmark") {
            tags.inherit(
                &Tags::from_pytest_marks(py, &marks.unbind(), Some(&py_module.dict()))?
                    .unwrap_or_default(),
            );
        }
        if let Some(owner) = &method
            && let Ok(marks) = owner.class.bind(py).getattr("pytestmark")
        {
            tags.inherit(
                &Tags::from_pytest_marks(py, &marks.unbind(), Some(&py_module.dict()))?
                    .unwrap_or_default(),
            );
        }
        if stmt_function_def.is_async && !method.as_ref().is_some_and(|method| method.unittest) {
            tags.enable_anyio(
                py,
                stmt_function_def
                    .parameters
                    .iter_non_variadic_params()
                    .any(|param| {
                        matches!(
                            param.name().as_str(),
                            "anyio_backend" | "anyio_backend_name" | "anyio_backend_options"
                        )
                    }),
            );
        }
        let source_file = source_file.unwrap_or_else(|| module.source_file());
        let runtime_parameters =
            if tags.has_parametrize() && !stmt_function_def.decorator_list.is_empty() {
                wrapper_parameters(
                    py_function.bind(py),
                    &stmt_function_def,
                    &source_file,
                    method.as_ref().is_some_and(|owner| owner.has_receiver),
                )
            } else {
                None
            };

        Ok(Self {
            definition: Rc::new(TestDefinition::function(
                name,
                stmt_function_def,
                source_file,
            )),
            py_function,
            method,
            class_fixtures,
            tags,
            cases,
            runtime_parameters,
        })
    }

    /// Generated dimensions precede decorator dimensions. Keep the original
    /// Python callable untouched so repeated discovery cannot accumulate marks.
    pub(in crate::discovery) fn generate_cases(
        &mut self,
        module: &Bound<'_, PyModule>,
        inherited: &[Py<PyAny>],
    ) -> PyResult<()> {
        let local = module.dict().get_item("pytest_generate_tests")?;
        if local.is_none() && inherited.is_empty() {
            return Ok(());
        }
        let py = module.py();
        let hooks = PyList::empty(py);
        if let Some(hook) = local {
            hooks.append(hook)?;
        }
        for hook in inherited.iter().rev() {
            hooks.append(hook)?;
        }
        let mut names = self.required_fixtures();
        names.extend(self.tags.use_fixture_names());
        let class = self.method.as_ref().map(|method| method.class.bind(py));
        let marks = py.import("karva._generate")?.call_method1(
            "generate",
            (self.py_function.bind(py), module, class, names, hooks),
        )?;
        if let Some(mut generated) =
            Tags::from_pytest_marks(py, &marks.unbind(), Some(&module.dict()))?
        {
            generated.extend(&self.tags);
            self.tags = generated;
        }
        Ok(())
    }

    pub(crate) fn new_doctest(
        py: Python<'_>,
        module: &DiscoveredModule,
        py_module: &Bound<'_, PyModule>,
        module_tags: &Tags,
        name: String,
        range: TextRange,
        py_function: Py<PyAny>,
    ) -> PyResult<Self> {
        let name = QualifiedFunctionName::new(name, module.module_path().clone());
        let mut tags = module_tags.clone();
        if let Ok(marks) = py_module.getattr("pytestmark") {
            tags.extend(
                &Tags::from_pytest_marks(py, &marks.unbind(), Some(&py_module.dict()))?
                    .unwrap_or_default(),
            );
        }

        Ok(Self {
            definition: Rc::new(TestDefinition::doctest(name, range, module.source_file())),
            py_function,
            method: None,
            class_fixtures: Rc::from([]),
            tags,
            cases: SelectedCases::default(),
            runtime_parameters: Some(vec!["doctest_namespace".to_owned()]),
        })
    }

    pub(crate) fn definition(&self) -> &Rc<TestDefinition> {
        &self.definition
    }

    pub(crate) fn name(&self) -> &QualifiedFunctionName {
        self.definition.name()
    }

    pub(super) fn source_range(&self) -> TextRange {
        self.definition.source_range()
    }

    pub(crate) fn diagnostic_range(&self) -> TextRange {
        self.definition.diagnostic_range()
    }

    pub(crate) fn function_statement(&self) -> Option<&StmtFunctionDef> {
        self.definition.function_statement()
    }

    pub(crate) fn parameters(&self) -> Option<&Parameters> {
        self.definition.parameters()
    }

    /// Validation and fixture injection must use the same callable signature.
    pub(crate) fn accepts_parameter(&self, name: &str) -> bool {
        self.runtime_parameters.as_ref().map_or_else(
            || {
                self.parameters()
                    .is_none_or(|params| params.index(name).is_some())
            },
            |names| names.iter().any(|param| param == name),
        )
    }

    pub(crate) fn is_async(&self) -> bool {
        // IsolatedAsyncioTestCase.run owns the event loop behind a synchronous adapter.
        !self.is_unittest() && self.definition.is_async()
    }

    pub(crate) fn is_unittest(&self) -> bool {
        self.method.as_ref().is_some_and(|method| method.unittest)
    }

    pub(crate) fn required_fixtures(&self) -> Vec<&str> {
        if self.is_unittest() {
            return Vec::new();
        }
        if let Some(names) = &self.runtime_parameters {
            return names.iter().map(String::as_str).collect();
        }
        let mut fixtures = self.definition.required_fixtures();
        if self
            .method
            .as_ref()
            .is_some_and(|method| method.has_receiver)
            && let Some(params) = self.parameters()
            && params.posonlyargs.is_empty()
            && let Some(first) = params.args.first()
        {
            fixtures.retain(|name| *name != first.name().as_str());
        }
        fixtures
    }

    pub(crate) fn prepare_method_attempt(&self, py: Python<'_>) -> PyResult<MethodAttempt> {
        let Some(method) = &self.method else {
            return Ok(MethodAttempt {
                callable: self.py_function.clone_ref(py),
                setup: None,
                teardown: None,
                instance: None,
            });
        };
        if method.unittest {
            let instance = method.class.call1(py, (&method.name,))?;
            let callable = py
                .import("karva._unittest")?
                .call_method1("prepare", (&instance,))?;
            return Ok(MethodAttempt {
                callable: callable.unbind(),
                setup: None,
                teardown: None,
                instance: Some(instance),
            });
        }
        let instance = method.class.call0(py)?;
        let callable = instance.getattr(py, method.name.as_str())?;
        // Native Karva decorators can wrap a method in a non-descriptor callable.
        let callable = if method.has_receiver && callable.getattr(py, "__self__").is_err() {
            let functools = py.import("functools")?;
            functools
                .getattr("partial")?
                .call1((callable, &instance))?
                .unbind()
        } else {
            callable
        };
        let setup = optional_method_attribute(py, &instance, "setup_method")?;
        let teardown = optional_method_attribute(py, &instance, "teardown_method")?;
        Ok(MethodAttempt {
            callable,
            setup,
            teardown,
            instance: Some(instance),
        })
    }

    pub(crate) fn source_file(&self) -> &SourceFile {
        self.definition.source_file()
    }

    /// Returns markers attached to this test, nearest node first.
    pub(crate) fn markers(&self, py: Python<'_>) -> Vec<Py<PyAny>> {
        let mut markers = Vec::new();
        collect_pytest_marks(self.py_function.bind(py), &mut markers);
        if let Some(owner) = &self.method {
            collect_pytest_marks(owner.class.bind(py).as_any(), &mut markers);
        }
        if let Ok(globals) = self.py_function.bind(py).getattr("__globals__") {
            collect_pytest_marks(&globals, &mut markers);
        }
        markers
    }

    /// Returns only marks attached to the containing module.
    pub(crate) fn module_markers(&self, py: Python<'_>) -> Vec<Py<PyAny>> {
        let mut markers = Vec::new();
        if let Ok(globals) = self.py_function.bind(py).getattr("__globals__") {
            collect_pytest_marks(&globals, &mut markers);
        }
        markers
    }

    /// Returns marks attached to the containing class and module, nearest node first.
    pub(crate) fn class_markers(&self, py: Python<'_>) -> Vec<Py<PyAny>> {
        let mut markers = Vec::new();
        if let Some(owner) = &self.method {
            collect_pytest_marks(owner.class.bind(py).as_any(), &mut markers);
        }
        if let Ok(globals) = self.py_function.bind(py).getattr("__globals__") {
            collect_pytest_marks(&globals, &mut markers);
        }
        markers
    }

    /// Returns the discovered class object for pytest-style class lifecycle hooks.
    pub(crate) fn class_object(&self, py: Python<'_>) -> Option<Py<PyAny>> {
        self.method
            .as_ref()
            .map(|method| method.class.clone_ref(py).into_any())
    }

    /// Invokes one class-level xUnit lifecycle hook when it exists.
    pub(crate) fn run_class_hook(
        py: Python<'_>,
        class: &Bound<'_, PyAny>,
        name: &str,
    ) -> PyResult<bool> {
        let Ok(hook) = class.getattr(name) else {
            return Ok(false);
        };
        let takes_class = py
            .import("inspect")?
            .getattr("signature")?
            .call1((&hook,))
            .and_then(|signature| signature.getattr("parameters"))?
            .len()?
            > 0;
        if takes_class {
            hook.call1((class,))?;
        } else {
            hook.call0()?;
        }
        Ok(true)
    }
}

/// Only inspect replacements. Ordinary pytest marks leave the original code in place.
/// If Python cannot describe the callable, retain the source-based behavior.
fn wrapper_parameters(
    callable: &Bound<'_, PyAny>,
    statement: &StmtFunctionDef,
    source: &SourceFile,
    has_receiver: bool,
) -> Option<Vec<String>> {
    let code = callable.getattr("__code__").ok()?;
    let first_line = code
        .getattr("co_firstlineno")
        .ok()?
        .extract::<usize>()
        .ok()?;
    if first_line
        == source
            .to_source_code()
            .line_index(statement.range.start())
            .get()
        && code.getattr("co_name").ok()?.extract::<String>().ok()? == statement.name.as_str()
    {
        return None;
    }
    let inspect = callable.py().import("inspect").ok()?;
    let signature = inspect.call_method1("signature", (callable,)).ok()?;
    let empty = inspect.getattr("Parameter").ok()?.getattr("empty").ok()?;
    let parameters = signature
        .getattr("parameters")
        .ok()?
        .call_method0("values")
        .ok()?;
    let mut names = Vec::new();
    let mut forwards_keywords = false;
    for parameter in parameters.try_iter().ok()?.skip(usize::from(has_receiver)) {
        let parameter = parameter.ok()?;
        let kind = parameter
            .getattr("kind")
            .ok()?
            .getattr("name")
            .ok()?
            .extract::<String>()
            .ok()?;
        forwards_keywords |= kind == "VAR_KEYWORD";
        if matches!(kind.as_str(), "POSITIONAL_OR_KEYWORD" | "KEYWORD_ONLY")
            && parameter.getattr("default").ok()?.is(&empty)
        {
            names.push(parameter.getattr("name").ok()?.extract().ok()?);
        }
    }
    // A forwarding wrapper such as functools.wraps around a native Karva tag
    // can expose only (*args, **kwargs). It gives us no replacement names.
    if forwards_keywords && names.is_empty() {
        return None;
    }
    Some(names)
}

fn collect_pytest_marks(value: &Bound<'_, PyAny>, markers: &mut Vec<Py<PyAny>>) {
    let Ok(marks) = value
        .getattr("pytestmark")
        .or_else(|_| value.get_item("pytestmark"))
    else {
        return;
    };
    if let Ok(list) = marks.cast::<PyList>() {
        markers.extend(list.iter().map(Bound::unbind));
    } else {
        markers.push(marks.unbind());
    }
}

fn optional_method_attribute(
    py: Python<'_>,
    instance: &Py<PyAny>,
    name: &str,
) -> PyResult<Option<Py<PyAny>>> {
    match instance.getattr(py, name) {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.is_instance_of::<pyo3::exceptions::PyAttributeError>(py) => Ok(None),
        Err(error) => Err(error),
    }
}
