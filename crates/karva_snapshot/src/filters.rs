use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use regex::{NoExpand, Regex};

/// Distinct patterns kept compiled per process; reaching the limit empties the cache.
///
/// Tests can build patterns from unique values such as temporary paths, so the
/// cache must not grow with the suite. Measured with regex 1.13.1 on arm64
/// macOS, 64 used patterns add about 2 MB for temporary paths, 13 MB for
/// timestamps, and 125 to 156 MB for Unicode-heavy ones such as `\w{8}-\w{4}`.
/// Suites with more patterns stay correct and only recompile more often.
const MAX_CACHED_PATTERNS: usize = 64;

/// Compiled patterns shared by every test in the process, including those on other threads.
static COMPILED_PATTERNS: LazyLock<Mutex<PatternCache>> = LazyLock::new(Mutex::default);

/// Bounded map from pattern text to its compiled regex.
#[derive(Default)]
struct PatternCache(HashMap<String, Arc<Regex>>);

impl PatternCache {
    /// Reuses or compiles a pattern. Invalid patterns are never stored.
    fn get_or_compile(&mut self, pattern: &str) -> Result<Arc<Regex>, regex::Error> {
        if let Some(regex) = self.0.get(pattern) {
            return Ok(Arc::clone(regex));
        }

        let regex = Arc::new(Regex::new(pattern)?);
        if self.0.len() >= MAX_CACHED_PATTERNS {
            self.0.clear();
        }
        self.0.insert(pattern.to_owned(), Arc::clone(&regex));

        Ok(regex)
    }
}

/// A compiled snapshot filter that replaces regex matches with a fixed string.
#[derive(Debug)]
pub struct SnapshotFilter {
    /// Shared rather than cloned, because cloning a [`Regex`] discards its search caches.
    regex: Arc<Regex>,

    replacement: String,
}

impl SnapshotFilter {
    /// Creates a filter, compiling the pattern unless this process recently used it.
    pub fn new(pattern: &str, replacement: String) -> Result<Self, regex::Error> {
        let regex = COMPILED_PATTERNS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_compile(pattern)?;

        Ok(Self { regex, replacement })
    }
}

/// Apply all filters sequentially, copying text only for replacements or the final result.
pub fn apply_filters<'a>(
    input: &str,
    filters: impl IntoIterator<Item = &'a SnapshotFilter>,
) -> String {
    let mut result = Cow::Borrowed(input);
    for filter in filters {
        if let Cow::Owned(filtered) = filter
            .regex
            .replace_all(&result, NoExpand(&filter.replacement))
        {
            result = Cow::Owned(filtered);
        }
    }
    result.into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn later_filters_match_previous_replacements_after_a_nonmatching_filter() {
        let filters = vec![
            SnapshotFilter::new("token", "cost=42".to_string()).expect("valid regex"),
            SnapshotFilter::new("missing", "unused".to_string()).expect("valid regex"),
            SnapshotFilter::new(r"cost=\d+", "cost=$1".to_string()).expect("valid regex"),
        ];

        assert_eq!(
            apply_filters("before token token after", &filters),
            "before cost=$1 cost=$1 after"
        );
    }

    #[test]
    fn no_match_leaves_input_unchanged() {
        let filters =
            vec![SnapshotFilter::new(r"ZZZZZ", "[never]".to_string()).expect("valid regex")];
        insta::assert_snapshot!(apply_filters("hello world", &filters), @"hello world");
    }

    #[test]
    fn empty_filters_returns_input() {
        insta::assert_snapshot!(apply_filters("hello world", &[]), @"hello world");
    }

    #[test]
    fn repeated_patterns_share_a_regex_but_keep_their_replacements() {
        let first = SnapshotFilter::new(r"shared=\d+", "[first]".to_string()).expect("valid regex");
        let second =
            SnapshotFilter::new(r"shared=\d+", "[second]".to_string()).expect("valid regex");

        assert_eq!(apply_filters("shared=1", [&first]), "[first]");
        assert_eq!(apply_filters("shared=1", [&second]), "[second]");
    }

    #[test]
    fn pattern_cache_reuses_regexes_and_stays_bounded() {
        let mut cache = PatternCache::default();
        let first = cache.get_or_compile("id=0").expect("valid regex");
        let reused = cache.get_or_compile("id=0").expect("valid regex");
        assert!(Arc::ptr_eq(&first, &reused));

        for id in 1..=MAX_CACHED_PATTERNS {
            cache
                .get_or_compile(&format!("id={id}"))
                .expect("valid regex");
            assert!(cache.0.len() <= MAX_CACHED_PATTERNS);
        }

        let recompiled = cache.get_or_compile("id=0").expect("valid regex");
        assert!(!Arc::ptr_eq(&first, &recompiled));
        assert!(first.is_match("id=0"));
    }

    #[test]
    fn pattern_cache_does_not_store_invalid_patterns() {
        let mut cache = PatternCache::default();

        cache
            .get_or_compile("(unclosed")
            .expect_err("invalid regex should fail");

        assert!(cache.0.is_empty());
    }
}
