//! Compact test selection sent to one worker.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

/// Test functions with the cases to run, in execution order.
///
/// A worker can receive tens of thousands of cases of a few functions, so each
/// function is sent once and its cases refer to it by position.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestSelectors {
    /// Functions in the order they were added.
    functions: Vec<FunctionSelector>,

    /// Position in `functions`, and the case to run or `None` for every case.
    tests: Vec<(usize, Option<usize>)>,
}

/// One selected function.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FunctionSelector {
    /// Worker selector without a parameter-case suffix.
    pub selector: Arc<str>,

    /// Number of cases the controller divided among workers, if it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub counted_cases: Option<usize>,
}

impl TestSelectors {
    /// Functions that [`Self::tests`] refers to by position.
    pub fn functions(&self) -> &[FunctionSelector] {
        &self.functions
    }

    /// Function positions and case indices in execution order.
    pub fn tests(&self) -> &[(usize, Option<usize>)] {
        &self.tests
    }

    /// Adds a function and returns its position for [`Self::push`].
    pub fn add_function(&mut self, function: FunctionSelector) -> usize {
        self.functions.push(function);
        self.functions.len() - 1
    }

    /// Selects one case, or every case, of an added function.
    pub fn push(&mut self, function: usize, case: Option<usize>) {
        self.tests.push((function, case));
    }
}
