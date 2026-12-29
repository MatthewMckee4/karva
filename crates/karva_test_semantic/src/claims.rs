//! Ownership of assigned tests while other workers may still take some over.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use camino::{Utf8Path, Utf8PathBuf};
use karva_project::path::TestPath;

use crate::SelectedFunction;

/// Decides which worker runs each test when the controller asks one to hand tests over.
///
/// The runner claims a test before any of its setup, and only unclaimed tests can
/// be released. Every test is therefore run by exactly one worker.
pub struct TestClaims {
    /// Positions in the assignment by file and function, ordered by case.
    functions: HashMap<Utf8PathBuf, HashMap<String, Vec<AssignedCase>>>,

    state: Mutex<ClaimState>,
}

/// One entry of the worker's assignment.
struct AssignedCase {
    /// Case to run, or `None` for the whole function.
    case: Option<usize>,

    /// Index in the assignment, which the controller uses to name the test.
    position: usize,
}

struct ClaimState {
    /// Owner of each test, by position in the assignment.
    owners: Vec<Owner>,

    /// Whether the run has finished, so nothing can be released.
    closed: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Owner {
    /// Not started, so it can still be claimed or released.
    Open,

    /// This worker runs it.
    Claimed,

    /// Another worker runs it.
    Released,
}

impl TestClaims {
    /// Leaves every test open. `tests` holds positions in `functions` with their cases.
    pub fn new(functions: &[SelectedFunction], tests: &[(usize, Option<usize>)]) -> Self {
        let mut owners = vec![Owner::Claimed; tests.len()];
        let mut by_file: HashMap<Utf8PathBuf, HashMap<String, Vec<AssignedCase>>> = HashMap::new();
        for (position, (function, case)) in tests.iter().enumerate() {
            // A selector that cannot be resolved is reported by this worker.
            let Some(Ok(TestPath::Function(path))) =
                functions.get(*function).map(|function| &function.path)
            else {
                continue;
            };
            owners[position] = Owner::Open;
            by_file
                .entry(path.path.clone())
                .or_default()
                .entry(path.function_name.clone())
                .or_default()
                .push(AssignedCase {
                    case: *case,
                    position,
                });
        }
        for cases in by_file.values_mut().flat_map(HashMap::values_mut) {
            cases.sort_unstable_by_key(|assigned| assigned.case);
        }
        Self {
            functions: by_file,
            state: Mutex::new(ClaimState {
                owners,
                closed: false,
            }),
        }
    }

    /// Releases those `requested` positions that are still open and passes them to `deliver`.
    ///
    /// Returns `None` without calling `deliver` once the run has finished. `deliver`
    /// runs before any other test is claimed and before [`Self::close`] returns.
    pub fn release<R>(
        &self,
        requested: &[usize],
        deliver: impl FnOnce(Vec<usize>) -> R,
    ) -> Option<R> {
        let mut state = self.state();
        if state.closed {
            return None;
        }
        let released = requested
            .iter()
            .copied()
            .filter(|&position| {
                let Some(owner @ Owner::Open) = state.owners.get_mut(position) else {
                    return false;
                };
                *owner = Owner::Released;
                true
            })
            .collect();
        Some(deliver(released))
    }

    /// Keeps every remaining test, after which nothing can be released.
    pub fn close(&self) {
        self.state().closed = true;
    }

    /// Claims every open test of a file.
    pub(crate) fn claim_file(&self, path: &Utf8Path) {
        if let Some(functions) = self.functions.get(path) {
            self.claim(functions.values().flatten());
        }
    }

    /// Claims every open case of a function, returning whether this worker runs any.
    pub(crate) fn claim_function(&self, path: &Utf8Path, name: &str) -> bool {
        self.cases(path, name)
            .is_none_or(|cases| self.claim(cases.iter()))
    }

    /// Claims the first open case of a function, returning whether this worker runs any.
    pub(crate) fn claim_first_case(&self, path: &Utf8Path, name: &str) -> bool {
        let Some(cases) = self.cases(path, name) else {
            return true;
        };
        let mut state = self.state();
        for assigned in cases {
            let owner = &mut state.owners[assigned.position];
            if *owner != Owner::Released {
                *owner = Owner::Claimed;
                return true;
            }
        }
        false
    }

    /// Claims one case of a function, returning whether this worker runs it.
    pub(crate) fn claim_case(&self, path: &Utf8Path, name: &str, case: usize) -> bool {
        self.cases(path, name).is_none_or(|cases| {
            let start = cases.partition_point(|assigned| assigned.case < Some(case));
            self.claim(
                cases[start..]
                    .iter()
                    .take_while(|assigned| assigned.case == Some(case)),
            )
        })
    }

    fn claim<'a>(&self, assigned: impl Iterator<Item = &'a AssignedCase>) -> bool {
        let mut state = self.state();
        let mut owned = false;
        for assigned in assigned {
            let owner = &mut state.owners[assigned.position];
            if *owner != Owner::Released {
                *owner = Owner::Claimed;
                owned = true;
            }
        }
        owned
    }

    fn cases(&self, path: &Utf8Path, name: &str) -> Option<&[AssignedCase]> {
        Some(self.functions.get(path)?.get(name)?.as_slice())
    }

    /// Ownership changes are single assignments, so a poisoned lock is still consistent.
    fn state(&self) -> MutexGuard<'_, ClaimState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use camino::{Utf8Path, Utf8PathBuf};
    use karva_project::path::{TestPath, TestPathFunction};

    use super::TestClaims;
    use crate::SelectedFunction;

    /// Assigns `test_plain`, then cases 0 to 2 of `test_cases`, all in `test.py`.
    fn claims() -> TestClaims {
        let function = |name: &str, counted_cases| SelectedFunction {
            path: Ok(TestPath::Function(TestPathFunction {
                path: Utf8PathBuf::from("test.py"),
                function_name: name.to_owned(),
                parametrize_index: None,
            })),
            counted_cases,
        };
        TestClaims::new(
            &[
                function("test_plain", None),
                function("test_cases", Some(3)),
            ],
            &[(0, None), (1, Some(2)), (1, Some(0)), (1, Some(1))],
        )
    }

    fn file() -> &'static Utf8Path {
        Utf8Path::new("test.py")
    }

    #[test]
    fn claimed_tests_are_not_released() {
        let claims = claims();

        assert!(claims.claim_first_case(file(), "test_cases"));

        assert_eq!(
            claims.release(&[0, 1, 2, 3], |released| released),
            Some(vec![0, 1, 3])
        );
        assert!(!claims.claim_function(file(), "test_plain"));
        assert!(claims.claim_case(file(), "test_cases", 0));
        assert!(!claims.claim_case(file(), "test_cases", 1));
        assert!(!claims.claim_case(file(), "test_cases", 2));
    }

    #[test]
    fn only_requested_tests_are_released_and_only_once() {
        let claims = claims();

        assert_eq!(claims.release(&[1], |released| released), Some(vec![1]));
        assert_eq!(claims.release(&[1, 9], |released| released), Some(vec![]));
        assert!(claims.claim_function(file(), "test_plain"));
        assert!(claims.claim_case(file(), "test_cases", 0));
    }

    #[test]
    fn claiming_a_file_keeps_all_of_its_tests() {
        let claims = claims();

        claims.claim_file(file());

        assert_eq!(
            claims.release(&[0, 1, 2, 3], |released| released),
            Some(vec![])
        );
    }

    #[test]
    fn nothing_is_released_after_the_run() {
        let claims = claims();

        claims.close();

        assert_eq!(claims.release(&[0], |released| released), None);
    }
}
