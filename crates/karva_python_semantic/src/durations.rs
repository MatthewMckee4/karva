//! Test durations grouped by function.
//!
//! Large suites hold hundreds of thousands of parameter cases but few functions.
//! Grouping cases avoids allocating, hashing, and serializing one name for each.

use std::collections::HashMap;
use std::fmt;
use std::ops::AddAssign;
use std::time::Duration;

use serde::de::{Error as _, MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{ParameterCase, TestCacheKey};

/// Marks a serialized entry holding every indexed case of one function.
///
/// No cache key ends this way, because a case suffix always has an index.
const CASES_SUFFIX: &str = "[]";

/// Highest case index stored by position instead of in a map.
///
/// Positional storage takes 16 bytes for each index up to the highest one. This
/// caps a stray index from a damaged cache at 16 MiB. The largest function in the
/// README benchmark has 12,960 cases.
const MAX_POSITIONAL_CASE: usize = 1 << 20;

/// Wall-clock durations keyed by [`TestCacheKey`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TestDurations {
    functions: HashMap<String, FunctionDurations>,

    len: usize,
}

/// Durations recorded for one function and its cases.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FunctionDurations {
    /// Duration recorded without a case suffix.
    whole: Option<Duration>,

    /// Durations by static case index.
    cases: Vec<Option<Duration>>,

    /// Fixture-expanded cases, and indices above [`MAX_POSITIONAL_CASE`].
    other: HashMap<ParameterCase, Duration>,
}

impl FunctionDurations {
    /// Duration recorded for the function without a case suffix.
    pub fn whole(&self) -> Option<Duration> {
        self.whole
    }

    /// Duration recorded for one static case.
    pub fn case(&self, index: usize) -> Option<Duration> {
        self.get(Some(ParameterCase::Index(index)))
    }

    /// Total duration of every recorded result and how many there are.
    pub fn total(&self) -> (Duration, usize) {
        self.values()
            .fold((Duration::ZERO, 0), |(total, count), duration| {
                (total + duration, count + 1)
            })
    }

    fn values(&self) -> impl Iterator<Item = Duration> + '_ {
        self.whole
            .into_iter()
            .chain(self.cases.iter().flatten().copied())
            .chain(self.other.values().copied())
    }

    fn entries(&self) -> impl Iterator<Item = (Option<ParameterCase>, Duration)> + '_ {
        let cases = self
            .cases
            .iter()
            .enumerate()
            .filter_map(|(index, duration)| {
                Some((Some(ParameterCase::Index(index)), (*duration)?))
            });
        self.whole
            .map(|duration| (None, duration))
            .into_iter()
            .chain(cases)
            .chain(
                self.other
                    .iter()
                    .map(|(case, duration)| (Some(*case), *duration)),
            )
    }

    fn get(&self, case: Option<ParameterCase>) -> Option<Duration> {
        match case {
            None => self.whole,
            Some(ParameterCase::Index(index)) if index <= MAX_POSITIONAL_CASE => {
                self.cases.get(index).copied().flatten()
            }
            Some(case) => self.other.get(&case).copied(),
        }
    }

    /// Stores a duration and returns the one it replaced.
    fn set(&mut self, case: Option<ParameterCase>, duration: Duration) -> Option<Duration> {
        match case {
            None => self.whole.replace(duration),
            Some(ParameterCase::Index(index)) if index <= MAX_POSITIONAL_CASE => {
                if index >= self.cases.len() {
                    self.cases.resize(index + 1, None);
                }
                self.cases.get_mut(index)?.replace(duration)
            }
            Some(case) => self.other.insert(case, duration),
        }
    }
}

impl TestDurations {
    /// Number of recorded tests and cases.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether nothing is recorded.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Durations of one function, by its name without a case suffix.
    pub fn function(&self, name: &str) -> Option<&FunctionDurations> {
        self.functions.get(name)
    }

    /// Durations of every function, in no particular order.
    pub fn functions(&self) -> impl Iterator<Item = (&str, &FunctionDurations)> {
        self.functions
            .iter()
            .map(|(name, durations)| (name.as_str(), durations))
    }

    /// Duration recorded for exactly this key.
    pub fn get(&self, key: &TestCacheKey) -> Option<Duration> {
        let (function, case) = key.parts();
        self.functions.get(function)?.get(case)
    }

    /// Whether exactly this key is recorded.
    pub fn contains_key(&self, key: &TestCacheKey) -> bool {
        self.get(key).is_some()
    }

    /// Records a duration, replacing any earlier one.
    pub fn insert(&mut self, key: &TestCacheKey, duration: Duration) {
        let (function, case) = key.parts();
        self.set(function, case, duration);
    }

    /// Adds to the duration already recorded for this key.
    pub fn add(&mut self, key: &TestCacheKey, duration: Duration) {
        let (function, case) = key.parts();
        if let Some(durations) = self.functions.get_mut(function) {
            let mut total = durations.get(case).unwrap_or_default();
            total.add_assign(duration);
            if durations.set(case, total).is_none() {
                self.len += 1;
            }
        } else {
            self.set(function, case, duration);
        }
    }

    /// Takes over every nonzero duration in `newer`.
    ///
    /// Skipped tests take no time, which says nothing about how long they run.
    pub fn update(&mut self, newer: &Self) {
        for (function, durations) in &newer.functions {
            let mut entries = durations
                .entries()
                .filter(|(_, duration)| !duration.is_zero())
                .peekable();
            if entries.peek().is_none() {
                continue;
            }
            let recorded = self.functions.entry(function.clone()).or_default();
            for (case, duration) in entries {
                if recorded.set(case, duration).is_none() {
                    self.len += 1;
                }
            }
        }
    }

    /// Records every zero duration in `newer` that has no history yet.
    ///
    /// Without an entry, a test that is always skipped would look unmeasured and
    /// be planned as if it took as long as an average test. Call this only when
    /// a zero means the test skipped itself, not that a filter excluded it.
    pub fn record_skipped(&mut self, newer: &Self) {
        for (function, durations) in &newer.functions {
            for (case, duration) in durations.entries() {
                if duration.is_zero()
                    && self
                        .function(function)
                        .is_none_or(|recorded| recorded.get(case).is_none())
                {
                    self.set(function, case, Duration::ZERO);
                }
            }
        }
    }

    /// Every recorded key, built on demand.
    pub fn keys(&self) -> impl Iterator<Item = TestCacheKey> + '_ {
        self.functions.iter().flat_map(|(function, durations)| {
            durations.entries().map(move |(case, _)| {
                case.map_or_else(
                    || TestCacheKey::function_name(function),
                    |case| case.cache_key(function),
                )
            })
        })
    }

    fn set(&mut self, function: &str, case: Option<ParameterCase>, duration: Duration) {
        let previous = if let Some(durations) = self.functions.get_mut(function) {
            durations.set(case, duration)
        } else {
            self.functions
                .entry(function.to_owned())
                .or_default()
                .set(case, duration)
        };
        if previous.is_none() {
            self.len += 1;
        }
    }
}

impl FromIterator<(TestCacheKey, Duration)> for TestDurations {
    fn from_iter<T: IntoIterator<Item = (TestCacheKey, Duration)>>(entries: T) -> Self {
        let mut durations = Self::default();
        for (key, duration) in entries {
            durations.insert(&key, duration);
        }
        durations
    }
}

impl<const N: usize> From<[(TestCacheKey, Duration); N]> for TestDurations {
    fn from(entries: [(TestCacheKey, Duration); N]) -> Self {
        entries.into_iter().collect()
    }
}

/// Writes indexed cases as one array of nanoseconds, with `null` for cases that
/// have no duration, and everything else as one entry for each key.
impl Serialize for TestDurations {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut functions = self.functions.iter().collect::<Vec<_>>();
        functions.sort_unstable_by_key(|(name, _)| *name);

        let mut map = serializer.serialize_map(None)?;
        for (name, durations) in functions {
            if let Some(whole) = &durations.whole {
                map.serialize_entry(name, whole)?;
            }
            if !durations.cases.is_empty() {
                map.serialize_entry(&format!("{name}{CASES_SUFFIX}"), &Cases(&durations.cases))?;
            }
            for (case, duration) in &durations.other {
                map.serialize_entry(&case.cache_key(name), duration)?;
            }
        }
        map.end()
    }
}

struct Cases<'a>(&'a [Option<Duration>]);

impl Serialize for Cases<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.0.iter().map(|duration| {
            duration.map(|duration| u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX))
        }))
    }
}

/// Reads grouped cases and the older format with one entry for each case.
impl<'de> Deserialize<'de> for TestDurations {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct DurationsVisitor;

        impl<'de> Visitor<'de> for DurationsVisitor {
            type Value = TestDurations;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a map of test durations")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut durations = TestDurations::default();
                while let Some(key) = map.next_key::<String>()? {
                    let Some(function) = key.strip_suffix(CASES_SUFFIX) else {
                        let duration = map.next_value()?;
                        durations.insert(&TestCacheKey::function_name(&key), duration);
                        continue;
                    };
                    let cases = map.next_value::<Vec<Option<u64>>>()?;
                    if cases.len() > MAX_POSITIONAL_CASE + 1 {
                        return Err(A::Error::custom(format_args!(
                            "`{function}` lists {} case durations; the limit is {}",
                            cases.len(),
                            MAX_POSITIONAL_CASE + 1
                        )));
                    }
                    for (index, nanos) in cases.into_iter().enumerate() {
                        if let Some(nanos) = nanos {
                            durations.set(
                                function,
                                Some(ParameterCase::Index(index)),
                                Duration::from_nanos(nanos),
                            );
                        }
                    }
                }
                Ok(durations)
            }
        }

        deserializer.deserialize_map(DurationsVisitor)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use insta::assert_snapshot;
    use rstest::rstest;

    use super::{MAX_POSITIONAL_CASE, TestDurations};
    use crate::TestCacheKey;

    fn durations(entries: &[(&str, u64)]) -> TestDurations {
        entries
            .iter()
            .map(|(key, nanos)| {
                (
                    TestCacheKey::function_name(key),
                    Duration::from_nanos(*nanos),
                )
            })
            .collect()
    }

    #[test]
    fn groups_indexed_cases_and_keeps_other_keys_separate() {
        let recorded = durations(&[
            ("mod::test_b[2]", 30),
            ("mod::test_b[0]", 10),
            ("mod::test_b", 5),
            ("mod::test_a[1:0]", 7),
        ]);

        let json = serde_json::to_string(&recorded).expect("serialize durations");

        assert_snapshot!(json, @r#"{"mod::test_a[1:0]":{"secs":0,"nanos":7},"mod::test_b":{"secs":0,"nanos":5},"mod::test_b[]":[10,null,30]}"#);
        assert_eq!(recorded.len(), 4);
        assert_eq!(
            serde_json::from_str::<TestDurations>(&json).expect("read durations"),
            recorded
        );
    }

    #[test]
    fn reads_one_entry_for_each_case() {
        let json = r#"{"mod::test[1]":{"secs":1,"nanos":2},"mod::test_b":{"secs":0,"nanos":3}}"#;

        assert_eq!(
            serde_json::from_str::<TestDurations>(json).expect("read older format"),
            durations(&[("mod::test[1]", 1_000_000_002), ("mod::test_b", 3)])
        );
    }

    #[test]
    fn rejects_more_cases_than_positional_storage_holds() {
        let cases = vec!["null"; MAX_POSITIONAL_CASE + 2].join(",");

        let error =
            serde_json::from_str::<TestDurations>(&format!(r#"{{"mod::test[]":[{cases}]}}"#))
                .expect_err("too many cases");

        assert!(
            error
                .to_string()
                .starts_with("`mod::test` lists 1048578 case durations; the limit is 1048577"),
            "{error}"
        );
    }

    #[rstest]
    fn keeps_every_kind_of_key(
        #[values(
            "mod::test",
            "mod::test[0]",
            "mod::test[7]",
            "mod::test[3:2]",
            "mod::test[1048576]",
            "mod::test[1048577]",
            "mod::test[99999999999]",
            "mod::test[99999999999999999999999]"
        )]
        name: &str,
    ) {
        let key = TestCacheKey::function_name(name);
        let recorded = durations(&[(name, 9)]);

        assert_eq!(recorded.get(&key), Some(Duration::from_nanos(9)));
        assert_eq!(recorded.keys().collect::<Vec<_>>(), [key]);
        let json = serde_json::to_string(&recorded).expect("serialize durations");
        assert_eq!(
            serde_json::from_str::<TestDurations>(&json).expect("read durations"),
            recorded
        );
    }

    #[test]
    fn repeated_results_add_up() {
        let key = TestCacheKey::function_name("mod::test[0]");
        let mut recorded = TestDurations::default();

        recorded.add(&key, Duration::from_nanos(2));
        recorded.add(&key, Duration::from_nanos(3));

        assert_eq!(recorded.get(&key), Some(Duration::from_nanos(5)));
        assert_eq!(recorded.len(), 1);
    }

    #[test]
    fn update_keeps_history_of_skipped_and_unselected_tests() {
        let mut history = durations(&[("m::a[0]", 1), ("m::a[1]", 2), ("m::b", 3)]);

        history.update(&durations(&[
            ("m::a[0]", 10),
            ("m::a[1]", 0),
            ("m::c", 0),
            ("m::d", 4),
        ]));

        assert_eq!(
            history,
            durations(&[("m::a[0]", 10), ("m::a[1]", 2), ("m::b", 3), ("m::d", 4)])
        );
        assert_eq!(history.len(), 4);
    }

    #[test]
    fn recording_skipped_tests_keeps_measured_durations() {
        let mut history = durations(&[("m::a[0]", 1), ("m::b", 3)]);

        history.record_skipped(&durations(&[
            ("m::a[0]", 0),
            ("m::a[1]", 0),
            ("m::b", 0),
            ("m::c", 0),
            ("m::d", 4),
        ]));

        assert_eq!(
            history,
            durations(&[("m::a[0]", 1), ("m::a[1]", 0), ("m::b", 3), ("m::c", 0)])
        );
        assert_eq!(history.len(), 4);
    }

    #[test]
    fn totals_cover_every_result_of_a_function() {
        let recorded = durations(&[("m::a[0]", 1), ("m::a[5]", 2), ("m::a[1:1]", 4)]);

        let function = recorded.function("m::a").expect("recorded function");

        assert_eq!(function.total(), (Duration::from_nanos(7), 3));
        assert_eq!(function.whole(), None);
        assert_eq!(function.case(5), Some(Duration::from_nanos(2)));
    }
}
