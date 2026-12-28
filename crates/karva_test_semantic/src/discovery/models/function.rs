use std::rc::Rc;

use karva_python_semantic::QualifiedFunctionName;
use pyo3::prelude::*;
use pyo3::types::PyModule;
use ruff_python_ast::{Parameters, StmtFunctionDef};
use ruff_source_file::SourceFile;
use ruff_text_size::TextRange;

use crate::discovery::DiscoveredModule;
use crate::discovery::models::definition::TestDefinition;
use crate::extensions::tags::Tags;

/// Describes how to bind a method again for each test attempt.
#[derive(Debug)]
pub(in crate::discovery) struct Method {
    pub(in crate::discovery) class: Py<PyAny>,
    pub(in crate::discovery) name: String,
    pub(in crate::discovery) has_receiver: bool,
}

/// A source selector and its runtime binding, resolved together at import.
pub(in crate::discovery) struct Binding {
    pub(in crate::discovery) selector: String,
    pub(in crate::discovery) function: Py<PyAny>,
    pub(in crate::discovery) method: Option<Method>,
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

    /// Decorator tags like parametrize, skip, xfail, etc.
    pub(crate) tags: Tags,

    /// Restrict execution to these parametrize case indices when `Some`,
    /// or run every case when `None`. Derived from test selectors when the user
    /// (or partitioner) requested a subset like `file::test[3]`.
    pub(crate) case_filter: Option<Vec<usize>>,
}

impl DiscoveredTestFunction {
    pub(in crate::discovery) fn new_function(
        py: Python<'_>,
        module: &DiscoveredModule,
        py_module: &Bound<'_, PyModule>,
        module_tags: &Tags,
        stmt_function_def: Rc<StmtFunctionDef>,
        binding: Binding,
        case_filter: Option<Vec<usize>>,
    ) -> PyResult<Self> {
        let Binding {
            selector,
            function: py_function,
            method,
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

        Ok(Self {
            definition: Rc::new(TestDefinition::function(
                name,
                stmt_function_def,
                module.source_file(),
            )),
            py_function,
            method,
            tags,
            case_filter,
        })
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
            tags,
            case_filter: None,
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

    pub(crate) fn is_async(&self) -> bool {
        self.definition.is_async()
    }

    pub(crate) fn required_fixtures(&self) -> Vec<&str> {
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

    pub(crate) fn callable_for_attempt(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        let Some(method) = &self.method else {
            return Ok(self.py_function.clone_ref(py));
        };
        let instance = method.class.call0(py)?;
        let callable = instance.getattr(py, method.name.as_str())?;
        // Native Karva decorators can wrap a method in a non-descriptor callable.
        if method.has_receiver && callable.getattr(py, "__self__").is_err() {
            let functools = py.import("functools")?;
            return Ok(functools
                .getattr("partial")?
                .call1((callable, instance))?
                .unbind());
        }
        Ok(callable)
    }

    pub(crate) fn source_file(&self) -> &SourceFile {
        self.definition.source_file()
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
