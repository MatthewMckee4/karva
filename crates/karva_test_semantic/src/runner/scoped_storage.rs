//! Shared storage primitive for state isolated by fixture lifetime.

use std::collections::HashMap;

use camino::{Utf8Path, Utf8PathBuf};

/// Exact runtime lifetime owning a fixture value or finalizer.
#[derive(Clone, Copy, Debug)]
pub(super) enum ScopeKey<'a> {
    Session,
    Package(&'a Utf8Path),
    Module(&'a Utf8Path),
    Class(&'a Utf8Path),
    Function,
}

/// Storage for session, package, module, class, and function fixture state.
///
/// Package state is keyed by defining package. Nested package cleanup therefore
/// cannot clear values owned by an ancestor package.
#[derive(Debug, Default)]
pub(super) struct ScopedStorage<T: Default> {
    session: T,
    packages: HashMap<Utf8PathBuf, T>,
    modules: HashMap<Utf8PathBuf, T>,
    classes: HashMap<Utf8PathBuf, T>,
    function: T,
}

impl<T: Default> ScopedStorage<T> {
    /// Reads state when it exists. Package keys are absent until first use.
    pub(super) fn with<R>(&self, key: ScopeKey<'_>, read: impl FnOnce(&T) -> R) -> Option<R> {
        match key {
            ScopeKey::Session => Some(read(&self.session)),
            ScopeKey::Package(path) => self.packages.get(path).map(read),
            ScopeKey::Module(path) => self.modules.get(path).map(read),
            ScopeKey::Class(path) => self.classes.get(path).map(read),
            ScopeKey::Function => Some(read(&self.function)),
        }
    }

    /// Mutates state, creating package-owned state on first use.
    pub(super) fn with_mut<R>(&mut self, key: ScopeKey<'_>, update: impl FnOnce(&mut T) -> R) -> R {
        match key {
            ScopeKey::Session => update(&mut self.session),
            ScopeKey::Package(path) => update(self.packages.entry(path.to_path_buf()).or_default()),
            ScopeKey::Module(path) => update(self.modules.entry(path.to_path_buf()).or_default()),
            ScopeKey::Class(path) => update(self.classes.entry(path.to_path_buf()).or_default()),
            ScopeKey::Function => update(&mut self.function),
        }
    }

    /// Takes all state owned by a completed lifetime.
    pub(super) fn take(&mut self, key: ScopeKey<'_>) -> T {
        match key {
            ScopeKey::Session => std::mem::take(&mut self.session),
            ScopeKey::Package(path) => self.packages.remove(path).unwrap_or_default(),
            ScopeKey::Module(path) => self.modules.remove(path).unwrap_or_default(),
            ScopeKey::Class(path) => self.classes.remove(path).unwrap_or_default(),
            ScopeKey::Function => std::mem::take(&mut self.function),
        }
    }
}
