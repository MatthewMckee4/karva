//! Locates every module namespace that holds a `__warningregistry__`.
//!
//! A full scan visits all of `sys.modules`, which dominates suites that load
//! thousands of modules. Python 3.12 added dictionary watchers: callbacks that
//! report every write to a chosen dictionary, whether it came from Python code,
//! direct assignment, or the C warnings machinery. After enough scanning to pay
//! for the setup, [`RegistryLocator`] watches `sys.modules` and each module
//! namespace, then revisits only namespaces that gained a registry. It answers
//! exactly as a scan would, and keeps scanning where watchers are unavailable.

use std::collections::{HashMap, HashSet};
use std::ffi::c_int;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::{Mutex, PoisonError};

use pyo3::exceptions::{PyAttributeError, PyRuntimeError};
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyTuple};
use pyo3::{ffi, intern};

/// Module visits after which watching is cheaper than scanning again.
///
/// Measured on an M4 Pro: a visit costs 13-15 ns. Setup costs 1-5 ms, nearly
/// all of it importing `ctypes`, which equals 70,000-380,000 visits. Small
/// suites never reach this and pay nothing.
const SCANNED_BEFORE_WATCHING: usize = 250_000;

/// Survives capture windows, because watching pays off across attempts.
static LOCATOR: Mutex<RegistryLocator> = Mutex::new(RegistryLocator::Scanning { visited: 0 });

/// Changes reported by Python and not yet applied to the [`Watcher`].
static CHANGES: Mutex<Vec<Change>> = Mutex::new(Vec::new());

/// The watched `sys.modules`, compared by address only.
static MODULES: AtomicPtr<ffi::PyObject> = AtomicPtr::new(std::ptr::null_mut());

/// Returns the namespaces of all loaded modules that contain a registry.
///
/// A module reachable under several names can appear more than once.
pub(super) fn registry_namespaces(py: Python<'_>) -> PyResult<Vec<Bound<'_, PyDict>>> {
    // The lock is released while Python code can run. A reentrant or concurrent
    // caller finds `Busy` and scans instead.
    let mut locator = std::mem::replace(
        &mut *LOCATOR.lock().unwrap_or_else(PoisonError::into_inner),
        RegistryLocator::Busy,
    );
    let namespaces = locator.locate(py);
    if !matches!(locator, RegistryLocator::Busy) {
        *LOCATOR.lock().unwrap_or_else(PoisonError::into_inner) = locator;
    }
    namespaces
}

/// Strategy used to answer the next lookup.
enum RegistryLocator {
    /// Visits every module, counting visits until watching becomes worthwhile.
    Scanning { visited: usize },

    /// Follows changes instead of visiting modules.
    Watching(Watcher),

    /// Watching is unsupported here, so every lookup scans.
    Unsupported,

    /// Another lookup currently owns the real state.
    Busy,
}

impl RegistryLocator {
    fn locate<'py>(&mut self, py: Python<'py>) -> PyResult<Vec<Bound<'py, PyDict>>> {
        if matches!(self, Self::Scanning { visited } if *visited >= SCANNED_BEFORE_WATCHING) {
            *self = Watcher::install(py).map_or_else(
                |error| {
                    tracing::debug!("scanning modules for warning registries: {error}");
                    Self::Unsupported
                },
                Self::Watching,
            );
        }

        if let Self::Watching(watcher) = self {
            match watcher.locate(py) {
                Ok(namespaces) => return Ok(namespaces),
                Err(error) => {
                    tracing::debug!("stopped watching for warning registries: {error}");
                    *self = Self::Unsupported;
                }
            }
        }

        let (namespaces, modules) = scan(py)?;
        if let Self::Scanning { visited } = self {
            *visited += modules;
        }
        Ok(namespaces)
    }
}

/// Visits every loaded module, returning matches and the number visited.
fn scan(py: Python<'_>) -> PyResult<(Vec<Bound<'_, PyDict>>, usize)> {
    let key = intern!(py, "__warningregistry__");
    // Freezes iteration before namespace lookups can change `sys.modules`.
    let modules = py
        .get_type::<PyTuple>()
        .call1((loaded_modules(py)?.call_method0("values")?,))?
        .cast_into::<PyTuple>()?;
    let mut namespaces = Vec::new();
    for module in modules.iter_borrowed() {
        if let Some(namespace) = module_namespace(&module)?
            && namespace.contains(key)?
        {
            namespaces.push(namespace);
        }
    }
    Ok((namespaces, modules.len()))
}

fn loaded_modules(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    py.import("sys")?.getattr(intern!(py, "modules"))
}

/// Uses module dictionaries directly, preserving support for non-module entries
/// in `sys.modules` that expose a dictionary namespace.
fn module_namespace<'py>(module: &Bound<'py, PyAny>) -> PyResult<Option<Bound<'py, PyDict>>> {
    if let Ok(module) = module.cast::<PyModule>() {
        return Ok(Some(module.dict()));
    }
    if module.is_none() {
        return Ok(None);
    }
    match module.getattr(intern!(module.py(), "__dict__")) {
        Ok(namespace) => Ok(namespace.cast_into::<PyDict>().ok()),
        Err(error) if error.is_instance_of::<PyAttributeError>(module.py()) => Ok(None),
        Err(error) => Err(error),
    }
}

/// One notification that can affect which namespaces hold a registry.
enum Change {
    /// An entry in `sys.modules` was added or replaced under this name.
    Module(Py<PyAny>),

    /// `sys.modules` was replaced or filled in bulk, so every entry is new.
    Modules,

    /// A namespace may have gained a registry.
    Registry(usize),

    /// A namespace was freed, so its address can be reused.
    Freed(usize),
}

/// Mirrors which module namespaces can hold a registry.
///
/// Namespaces are identified by address and never dereferenced from it. Every
/// result is resolved again through `sys.modules`, so stale entries are harmless
/// and no module is kept alive.
struct Watcher {
    api: WatcherApi,

    /// Names under which each watched namespace has been loaded.
    names: HashMap<usize, Vec<Py<PyAny>>>,

    /// Namespaces that may hold a registry.
    candidates: HashSet<usize>,

    /// Names of non-module entries. Their `__dict__` can be computed, so they are
    /// visited on every lookup.
    others: Py<PyDict>,
}

impl Watcher {
    fn install(py: Python<'_>) -> PyResult<Self> {
        MODULES.store(std::ptr::null_mut(), Ordering::Relaxed);
        Ok(Self {
            api: WatcherApi::load(py)?,
            names: HashMap::new(),
            candidates: HashSet::new(),
            others: PyDict::new(py).unbind(),
        })
    }

    fn locate<'py>(&mut self, py: Python<'py>) -> PyResult<Vec<Bound<'py, PyDict>>> {
        let modules = loaded_modules(py)?.cast_into_exact::<PyDict>()?;
        if MODULES.load(Ordering::Relaxed) != modules.as_ptr() {
            self.api.watch(&modules)?;
            MODULES.store(modules.as_ptr(), Ordering::Relaxed);
            // Queued so that it follows older changes, whose addresses may have
            // been reused by the new modules.
            queue(Change::Modules);
        }
        self.apply_changes(&modules)?;

        let key = intern!(py, "__warningregistry__");
        let mut namespaces = Vec::new();
        let mut candidates = HashSet::with_capacity(self.candidates.len());
        for &address in &self.candidates {
            if let Some(namespace) = self.resolve(&modules, address)?
                && namespace.contains(key)?
            {
                namespaces.push(namespace);
                candidates.insert(address);
            }
        }
        self.candidates = candidates;

        let others = self.others.bind(py);
        for name in others.keys() {
            let Some(module) = modules.get_item(&name)? else {
                others.del_item(name)?;
                continue;
            };
            if let Some(namespace) = module_namespace(&module)?
                && namespace.contains(key)?
            {
                namespaces.push(namespace);
            }
        }
        Ok(namespaces)
    }

    /// Finds a namespace that is still loaded under one of its known names.
    fn resolve<'py>(
        &self,
        modules: &Bound<'py, PyDict>,
        address: usize,
    ) -> PyResult<Option<Bound<'py, PyDict>>> {
        for name in self.names.get(&address).into_iter().flatten() {
            if let Some(module) = modules.get_item(name)?
                && let Ok(module) = module.cast::<PyModule>()
                && module.dict().as_ptr().addr() == address
            {
                return Ok(Some(module.dict()));
            }
        }
        Ok(None)
    }

    /// Applies changes in order, including any caused by applying them.
    fn apply_changes(&mut self, modules: &Bound<'_, PyDict>) -> PyResult<()> {
        loop {
            let changes =
                std::mem::take(&mut *CHANGES.lock().unwrap_or_else(PoisonError::into_inner));
            if changes.is_empty() {
                return Ok(());
            }
            for change in changes {
                match change {
                    Change::Module(name) => {
                        let name = name.into_bound(modules.py());
                        if let Some(module) = modules.get_item(&name)? {
                            self.track(&name, &module)?;
                        }
                    }
                    Change::Modules => self.track_all(modules)?,
                    Change::Registry(address) => {
                        self.candidates.insert(address);
                    }
                    Change::Freed(address) => {
                        self.names.remove(&address);
                        self.candidates.remove(&address);
                    }
                }
            }
        }
    }

    fn track_all(&mut self, modules: &Bound<'_, PyDict>) -> PyResult<()> {
        for entry in modules.items() {
            let (name, module) = entry.extract::<(Bound<'_, PyAny>, Bound<'_, PyAny>)>()?;
            self.track(&name, &module)?;
        }
        Ok(())
    }

    /// Watches one loaded module and checks it once for an existing registry.
    fn track(&mut self, name: &Bound<'_, PyAny>, module: &Bound<'_, PyAny>) -> PyResult<()> {
        let py = module.py();
        let Ok(module) = module.cast::<PyModule>() else {
            if !module.is_none() {
                self.others.bind(py).set_item(name, py.None())?;
            }
            return Ok(());
        };

        let namespace = module.dict();
        let address = namespace.as_ptr().addr();
        let names = self.names.entry(address).or_default();
        if names.is_empty() {
            self.api.watch(&namespace)?;
        }
        let mut known = false;
        for existing in names.iter() {
            known = known || existing.is(name) || existing.bind(py).eq(name)?;
        }
        if !known {
            names.push(name.clone().unbind());
        }
        if namespace.contains(intern!(py, "__warningregistry__"))? {
            self.candidates.insert(address);
        }
        Ok(())
    }
}

type WatchCallback = unsafe extern "C" fn(
    c_int,
    *mut ffi::PyObject,
    *mut ffi::PyObject,
    *mut ffi::PyObject,
) -> c_int;

/// `PyDict_WatchEvent` values, identical in every Python that has watchers.
mod event {
    use std::ffi::c_int;

    pub(super) const ADDED: c_int = 0;
    pub(super) const MODIFIED: c_int = 1;
    pub(super) const CLONED: c_int = 3;
    pub(super) const DEALLOCATED: c_int = 5;
}

/// `PyDict_Watch` with a registered watcher.
///
/// Watchers are public C API but not in the stable ABI that Karva links against,
/// so they are looked up in the running interpreter. Python 3.11 lacks them.
struct WatcherApi {
    watch: unsafe extern "C" fn(c_int, *mut ffi::PyObject) -> c_int,

    id: c_int,
}

impl WatcherApi {
    #[expect(
        unsafe_code,
        reason = "dictionary watchers have no safe or stable-ABI binding"
    )]
    fn load(py: Python<'_>) -> PyResult<Self> {
        if !(py.version_info() >= (3, 12) && py.version_info() < (3, 16)) {
            return Err(PyRuntimeError::new_err("dictionary watchers unsupported"));
        }

        let ctypes = py.import("ctypes")?;
        let address = |name: &str| -> PyResult<*const ()> {
            let function = ctypes.getattr("pythonapi")?.getattr(name)?;
            let address = ctypes
                .call_method1("cast", (function, ctypes.getattr("c_void_p")?))?
                .getattr("value")?
                .extract::<Option<usize>>()?
                .ok_or_else(|| PyRuntimeError::new_err(format!("{name} has no address")))?;
            Ok(std::ptr::with_exposed_provenance(address))
        };
        let add_watcher = address("PyDict_AddWatcher")?;
        let watch = address("PyDict_Watch")?;

        // SAFETY: `ctypes` resolved both symbols in this interpreter, and their
        // signatures are the same in every version accepted above.
        let (add_watcher, watch) = unsafe {
            (
                std::mem::transmute::<*const (), unsafe extern "C" fn(WatchCallback) -> c_int>(
                    add_watcher,
                ),
                std::mem::transmute::<
                    *const (),
                    unsafe extern "C" fn(c_int, *mut ffi::PyObject) -> c_int,
                >(watch),
            )
        };
        // SAFETY: `py` proves the thread is attached, and the callback is a
        // function in this library, which is never unloaded.
        let id = unsafe { add_watcher(on_change) };
        if id < 0 {
            return Err(PyErr::fetch(py));
        }
        Ok(Self { watch, id })
    }

    /// Reports later writes to `dict`, and its deallocation. Repeating is harmless.
    #[expect(
        unsafe_code,
        reason = "dictionary watchers have no safe or stable-ABI binding"
    )]
    fn watch(&self, dict: &Bound<'_, PyDict>) -> PyResult<()> {
        // SAFETY: `dict` is a live dictionary and proves the thread is attached.
        if unsafe { (self.watch)(self.id, dict.as_ptr()) } < 0 {
            return Err(PyErr::fetch(dict.py()));
        }
        Ok(())
    }
}

/// Queues changes that matter, without touching the dictionary being written.
///
/// Python calls this just before the write, possibly with an exception set or in
/// the middle of deallocation, so it must not run Python code.
#[expect(
    unsafe_code,
    reason = "Python passes raw pointers to dictionary watchers"
)]
unsafe extern "C" fn on_change(
    event: c_int,
    dict: *mut ffi::PyObject,
    key: *mut ffi::PyObject,
    _new_value: *mut ffi::PyObject,
) -> c_int {
    let is_modules = dict == MODULES.load(Ordering::Relaxed);
    let change = match event {
        event::ADDED | event::MODIFIED if is_modules => {
            // SAFETY: Python holds the GIL and keeps `key` alive for this call.
            Change::Module(unsafe {
                Bound::from_borrowed_ptr(Python::assume_attached(), key).unbind()
            })
        }
        event::CLONED if is_modules => Change::Modules,
        event::DEALLOCATED if is_modules => {
            MODULES.store(std::ptr::null_mut(), Ordering::Relaxed);
            return 0;
        }
        // SAFETY: as above. The comparison requires a string, checked first, and
        // neither call can raise or run Python code.
        event::ADDED
            if unsafe {
                ffi::PyUnicode_CheckExact(key) == 0
                    || ffi::PyUnicode_CompareWithASCIIString(key, c"__warningregistry__".as_ptr())
                        == 0
            } =>
        {
            Change::Registry(dict.addr())
        }
        event::CLONED => Change::Registry(dict.addr()),
        event::DEALLOCATED => Change::Freed(dict.addr()),
        _ => return 0,
    };
    queue(change);
    0
}

fn queue(change: Change) {
    CHANGES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(change);
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    /// Applies one random change to modules, namespaces, or registries.
    const OPERATIONS: &std::ffi::CStr = c"
import gc, random, sys, types, warnings

original = sys.modules
rng = random.Random(0)
names = [f'fuzz{i}' for i in range(12)]
detached = []
KEY = '__warningregistry__'

class Computed:
    def __init__(self): self.space = {}
    __dict__ = property(lambda self: self.space)

class Lazy(types.ModuleType): pass

def any_module():
    return sys.modules.get(rng.choice(names))

def namespace():
    module = any_module()
    if module is None: return {}
    if isinstance(module, types.ModuleType): return types.ModuleType.__dict__['__dict__'].__get__(module)
    return getattr(module, '__dict__', {})

def op_new(): sys.modules[rng.choice(names)] = rng.choice([types.ModuleType, Lazy])('m')
def op_new_with_registry():
    module = types.ModuleType('m'); module.__warningregistry__ = {}; sys.modules[rng.choice(names)] = module
def op_other(): sys.modules[rng.choice(names)] = rng.choice([None, 3, object(), types.SimpleNamespace(), Computed()])
def op_alias():
    module = any_module(); sys.modules[rng.choice(names)] = module
def op_delete(): sys.modules.pop(rng.choice(names), None)
def op_detach():
    name = rng.choice(names); module = sys.modules.pop(name, None); detached.append(module)
def op_reattach():
    if detached: sys.modules[rng.choice(names)] = detached.pop(rng.randrange(len(detached)))
def op_forget(): detached.clear(); gc.collect()
def op_detached_registry():
    if detached and isinstance(detached[-1], types.ModuleType): detached[-1].__dict__[KEY] = {}
def op_assign(): namespace()[KEY] = rng.choice([{}, {'x': 1}, None])
def op_dynamic_key(): namespace()['__warning' + 'registry__'.lower()] = {}
def op_setattr():
    module = any_module()
    if isinstance(module, types.ModuleType): setattr(module, KEY, {})
def op_setdefault(): namespace().setdefault(KEY, {})
def op_update(): namespace().update({KEY: {}, 'a': 1})
def op_clear_and_clone():
    space = namespace(); space.clear(); space.update({KEY: {}, 'b': 2})
def op_exec(): exec('global __warningregistry__\\n__warningregistry__ = {}', namespace())
def op_remove(): namespace().pop(KEY, None)
def op_swap(): space = namespace(); space['pad'] = 1; space[KEY] = {}; del space['pad']
def op_popitem():
    space = namespace()
    if space: space.popitem()
def op_warn():
    with warnings.catch_warnings():
        warnings.simplefilter(rng.choice(['ignore', 'always', 'default']))
        exec('import warnings; warnings.warn(\"w\", stacklevel=1)', namespace())
def op_c_warn():
    with warnings.catch_warnings():
        warnings.simplefilter('ignore')
        exec('import ctypes; ctypes.pythonapi.PyErr_WarnEx(ctypes.py_object(UserWarning), b\"c\", ctypes.c_ssize_t(1))', namespace())
def op_replace_modules(): sys.modules = dict(sys.modules)
def op_restore_modules():
    saved = dict(sys.modules); sys.modules.clear(); sys.modules.update(saved)
def op_patch_dict():
    from unittest.mock import patch
    with patch.dict(sys.modules, {names[0]: types.ModuleType('p')}): namespace()[KEY] = {}

ops = [value for name, value in sorted(globals().items()) if name.startswith('op_')]

def step():
    chosen = [rng.choice(ops) for _ in range(rng.randrange(1, 5))]
    for op in chosen: op()
    return [op.__name__ for op in chosen]

def finish():
    sys.modules = original
    for name in names: original.pop(name, None)
";

    fn addresses(namespaces: &[Bound<'_, PyDict>]) -> BTreeSet<usize> {
        namespaces
            .iter()
            .map(|namespace| namespace.as_ptr().addr())
            .collect()
    }

    /// Random edits must never make watching disagree with a full scan.
    #[test]
    fn watching_matches_a_full_scan() -> PyResult<()> {
        Python::initialize();
        Python::attach(|py| {
            if py.version_info() < (3, 12) {
                return Ok(());
            }
            let operations = PyModule::from_code(py, OPERATIONS, c"operations.py", c"operations")?;
            let mut watcher = Watcher::install(py)?;
            let mut found = 0;
            for step in 0..STEPS {
                let applied = operations.getattr("step")?.call0()?;
                let watched = addresses(&watcher.locate(py)?);
                let scanned = addresses(&scan(py)?.0);
                assert_eq!(watched, scanned, "step {step} after {applied}");
                found += scanned.len();
            }
            assert!(found > STEPS, "registries were rarely present: {found}");
            operations.getattr("finish")?.call0()?;
            Ok(())
        })
    }

    /// Each way of breaking the watcher tried by hand failed within 400 steps.
    const STEPS: usize = 1_000;
}
