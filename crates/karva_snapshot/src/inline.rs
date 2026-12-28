use std::hash::Hasher;
use std::io;
use std::sync::{Mutex, PoisonError};

use camino::{Utf8Path, Utf8PathBuf};
use fs_err as fs;
use serde::{Deserialize, Serialize};
use siphasher::sip::SipHasher13;

/// Location of an inline snapshot string literal in source code.
struct InlineLocation {
    /// Byte offset of string literal start (including quotes).
    start: usize,

    /// Byte offset of string literal end (including quotes).
    end: usize,

    /// Byte offset of the parenthesis closing the assertion call.
    call_end: usize,

    /// Column indentation of the `assert_snapshot` call.
    indent: usize,
}

/// Replacement of one inline snapshot literal, tied to the source it was located in.
///
/// Byte offsets stay meaningful only while the file matches `source_fingerprint`,
/// so updates located by separate processes can be applied in one pass without
/// any of them shifting another.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct InlineUpdate {
    /// Absolute path of the Python file containing the assertion.
    pub source_path: Utf8PathBuf,

    /// Identity of the exact source text the offsets refer to.
    source_fingerprint: u64,

    /// One-based line of the assertion, for diagnostics.
    pub line: u32,

    /// Byte offset of the current literal, including its quotes.
    start: usize,

    /// Byte offset just past the current literal.
    end: usize,

    /// Python literal replacing the current one.
    literal: String,
}

impl InlineUpdate {
    /// Locates the literal to replace without changing the file.
    ///
    /// `function_name` is the function containing the call, when it has a name.
    pub fn locate(
        source_path: Utf8PathBuf,
        line: u32,
        new_value: &str,
        function_name: Option<&str>,
    ) -> io::Result<Self> {
        /// Most recently updated source. Updates arrive file by file, so one entry
        /// spares rescanning the whole file for each of its snapshots.
        static LAST_SOURCE: Mutex<Option<(IndexedSource, u64)>> = Mutex::new(None);

        let text = fs::read_to_string(&source_path)?;
        let mut last_source = LAST_SOURCE.lock().unwrap_or_else(PoisonError::into_inner);
        let (source, source_fingerprint) = match last_source.take() {
            Some(cached) if cached.0.text == text => last_source.insert(cached),
            _ => {
                let fingerprint = source_fingerprint(&text);
                last_source.insert((IndexedSource::new(text), fingerprint))
            }
        };
        let location = source.locate(source_path.as_str(), line, function_name)?;
        Ok(Self {
            source_fingerprint: *source_fingerprint,
            line,
            start: location.start,
            end: location.end,
            literal: generate_inline_literal(new_value, location.indent),
            source_path,
        })
    }

    /// Whether this update was located in exactly `source`.
    pub fn matches_source(&self, source: &str) -> bool {
        self.source_fingerprint == source_fingerprint(source)
    }

    /// Position identifying the updated call site within its source.
    pub fn position(&self) -> usize {
        self.start
    }

    /// Whether both updates write the same literal.
    pub fn same_value(&self, other: &Self) -> bool {
        self.literal == other.literal
    }
}

/// Detects changed source text; independent of the process computing it.
fn source_fingerprint(source: &str) -> u64 {
    let mut hasher = SipHasher13::new();
    hasher.write(source.as_bytes());
    hasher.finish()
}

/// Applies updates that all match `source`, ordered by distinct [`InlineUpdate::position`].
pub fn apply_inline_updates<'a>(
    source: &str,
    updates: impl IntoIterator<Item = &'a InlineUpdate>,
) -> String {
    splice(
        source,
        updates
            .into_iter()
            .map(|update| (update.start, update.end, update.literal.as_str())),
    )
}

/// Replaces disjoint byte ranges, given in ascending order.
fn splice(
    source: &str,
    edits: impl IntoIterator<Item = (usize, usize, impl AsRef<str>)>,
) -> String {
    let mut result = String::with_capacity(source.len());
    let mut copied = 0;
    for (start, end, literal) in edits {
        result.push_str(&source[copied..start]);
        result.push_str(literal.as_ref());
        copied = end;
    }
    result.push_str(&source[copied..]);
    result
}

/// Strip common leading whitespace from all non-empty lines and trim trailing whitespace.
///
/// Python evaluates triple-quoted strings with all indentation intact,
/// so we dedent before comparing.
pub fn dedent(raw: &str) -> String {
    let lines: Vec<&str> = raw.lines().collect();

    // Find minimum indentation of non-empty lines
    let min_indent = lines
        .iter()
        .filter(|line| !line.trim().is_empty())
        .map(|line| line.chars().take_while(|char| char.is_whitespace()).count())
        .min()
        .unwrap_or(0);

    let dedented: Vec<&str> = lines
        .iter()
        .map(|line| {
            line.char_indices()
                .nth(min_indent)
                .map_or("", |(offset, _)| &line[offset..])
        })
        .collect();

    // Find the range excluding leading/trailing empty lines
    let first_non_empty = dedented
        .iter()
        .position(|l| !l.trim().is_empty())
        .unwrap_or(0);
    let last_non_empty = dedented
        .iter()
        .rposition(|l| !l.trim().is_empty())
        .map_or(0, |i| i + 1);

    if first_non_empty >= last_non_empty {
        return String::new();
    }

    dedented[first_non_empty..last_non_empty].join("\n")
}

/// Generate a valid Python string literal for the given value.
///
/// - Single-line, no problematic chars: `"value"`
/// - Multi-line: `"""\\\n{indented lines}\n{indent}"""`
fn generate_inline_literal(value: &str, indent: usize) -> String {
    let content_indent = " ".repeat(indent + 4);

    if !value.contains('\n') {
        let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
        return format!("\"{escaped}\"");
    }

    let mut result = String::from("\"\"\"\\");
    result.push('\n');

    for line in value.lines() {
        if !line.is_empty() {
            let escaped = line.replace('\\', "\\\\").replace("\"\"\"", "\\\"\\\"\\\"");
            result.push_str(&content_indent);
            result.push_str(&escaped);
        }
        result.push('\n');
    }

    result.push_str(&content_indent);
    result.push_str("\"\"\"");

    result
}

/// Source text with the positions needed to look up any number of snapshot calls.
///
/// Finding a call requires scanning from the start of the file, because whether
/// a position is inside a string depends on everything before it. Scanning once
/// keeps updating every snapshot in a file from being quadratic.
struct IndexedSource {
    text: String,

    /// Byte offset at which each line starts.
    line_starts: Vec<usize>,

    /// Byte offset and matched pattern of each snapshot call, in source order.
    calls: Vec<(usize, &'static str)>,
}

impl IndexedSource {
    fn new(text: String) -> Self {
        let line_starts = text
            .split_inclusive('\n')
            .scan(0, |next, line| {
                let start = *next;
                *next += line.len();
                Some(start)
            })
            .collect();
        Self {
            line_starts,
            calls: find_snapshot_calls(&text),
            text,
        }
    }

    fn first_call_from(&self, offset: usize) -> Option<(usize, &'static str)> {
        let index = self.calls.partition_point(|(start, _)| *start < offset);
        self.calls.get(index).copied()
    }

    fn locate(
        &self,
        source_path: &str,
        line_number: u32,
        function_name: Option<&str>,
    ) -> io::Result<InlineLocation> {
        find_inline_argument(self, line_number, function_name).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("Could not find inline= argument at {source_path}:{line_number}"),
            )
        })
    }
}

/// Find the `inline=` argument string literal within the `assert_snapshot()` call
/// on or near the given line.
///
/// Searches for `assert_snapshot(` from the given line, then tracks parenthesis
/// depth to find the call boundaries, and only looks for `inline=` within those
/// bounds. This prevents matching `inline=` in unrelated calls further in the file.
///
/// When `function_name` is provided, verifies that the found call is inside the
/// correct function. This handles stale line numbers from multiline inline accepts
/// that shift subsequent code — without this check, the search could find and
/// corrupt an intervening function's `inline=` argument.
fn find_inline_argument(
    indexed: &IndexedSource,
    line_number: u32,
    function_name: Option<&str>,
) -> Option<InlineLocation> {
    let source = indexed.text.as_str();
    let start_line_idx = (line_number as usize).checked_sub(1)?;

    let mut search_offset = indexed
        .line_starts
        .get(start_line_idx)
        .copied()
        .unwrap_or(source.len());
    loop {
        let (abs_call_start, call_pattern) = indexed.first_call_from(search_offset)?;
        let abs_open_paren = abs_call_start + call_pattern.len() - 1;

        // Derive indent from the actual line containing the call, not the
        // (possibly stale) line_number parameter. After a prior multiline
        // expansion shifts lines, line_number may point into a triple-quoted
        // string body and yield wrong indentation.
        let call_line_start = source[..abs_call_start]
            .rfind('\n')
            .map_or(0, |pos| pos + 1);
        let call_line_end = source[abs_call_start..]
            .find('\n')
            .map_or(source.len(), |p| abs_call_start + p);
        let call_line_content = &source[call_line_start..call_line_end];
        let indent = call_line_content.len() - call_line_content.trim_start().len();

        // Track paren depth to find the matching close paren
        let call_end = find_matching_close_paren(source, abs_open_paren)?;

        // If a function name was provided, verify this call is in the correct function.
        // Skip calls in wrong functions to avoid corrupting intervening inlines.
        if let Some(expected_fn) = function_name
            && let Some(actual_fn) = containing_function_name(source, abs_call_start)
            && actual_fn != expected_fn
        {
            search_offset = call_end + 1;
            if search_offset >= source.len() {
                return None;
            }
            continue;
        }

        // Search for `inline=` only within the call bounds, skipping string literals
        let abs_inline_pos = find_keyword_in_call(source, abs_open_paren, call_end, "inline=")?;

        let after_eq = abs_inline_pos + "inline=".len();
        if after_eq >= source.len() {
            return None;
        }

        let (literal_start, literal_end) = parse_string_literal(source, after_eq)?;

        return Some(InlineLocation {
            start: literal_start,
            end: literal_end,
            call_end,
            indent,
        });
    }
}

/// Find the name of the nearest enclosing function definition before the given byte position.
///
/// Skips inner `def` statements (e.g. nested class methods like `__repr__`)
/// that are at the same or deeper indentation than the call site.
fn containing_function_name(source: &str, byte_pos: usize) -> Option<&str> {
    let before = &source[..byte_pos];

    let call_line_start = before.rfind('\n').map_or(0, |pos| pos + 1);
    let call_indent = source[call_line_start..]
        .bytes()
        .take_while(|&b| b == b' ' || b == b'\t')
        .count();

    for line in before.lines().rev() {
        let line_indent = line.len() - line.trim_start().len();
        if line_indent >= call_indent {
            continue;
        }
        let trimmed = line.trim_start();
        if let Some(after_def) = trimmed
            .strip_prefix("def ")
            .or_else(|| trimmed.strip_prefix("async def "))
        {
            return after_def.split('(').next();
        }
    }
    None
}

/// Snapshot assertion calls; [`find_snapshot_calls`] relies on the leading `a`.
const SNAPSHOT_CALL_PATTERNS: &[&str] = &[
    "assert_snapshot(",
    "assert_json_snapshot(",
    "assert_cmd_snapshot(",
];

/// Find every snapshot assertion call outside strings and comments, in source order.
///
/// Returns `(position, pattern)` pairs, stopping at an unterminated string.
fn find_snapshot_calls(source: &str) -> Vec<(usize, &'static str)> {
    let bytes = source.as_bytes();
    let mut calls = Vec::new();
    let mut i = 0;

    while i < source.len() {
        match bytes[i] {
            b'"' | b'\'' => {
                let Some(end) = skip_string_literal(source, i, bytes[i]) else {
                    break;
                };
                i = end;
                continue;
            }
            b'#' => {
                while i < source.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            b'a' => {
                let preceded_by_identifier =
                    i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
                if !preceded_by_identifier
                    && let Some(pattern) = SNAPSHOT_CALL_PATTERNS
                        .iter()
                        .find(|pattern| bytes[i..].starts_with(pattern.as_bytes()))
                {
                    calls.push((i, *pattern));
                }
            }
            _ => {}
        }
        i += 1;
    }

    calls
}

/// Skip past a string literal starting at position `i` (which must point at a quote character).
///
/// Handles both triple-quoted (`"""` / `'''`) and single-quoted (`"` / `'`) strings.
/// Returns the byte position immediately after the closing quote(s), or `None` if
/// the string is unterminated.
fn skip_string_literal(source: &str, i: usize, quote_char: u8) -> Option<usize> {
    let bytes = source.as_bytes();
    if i + 2 < source.len() && bytes[i + 1] == quote_char && bytes[i + 2] == quote_char {
        let triple = if quote_char == b'"' { "\"\"\"" } else { "'''" };
        find_triple_quote_end(source, i + 3, triple).map(|end| end + 3)
    } else {
        find_single_quote_end(source, i + 1, quote_char as char).map(|end| end + 1)
    }
}

/// Find the matching close parenthesis for an open paren at `open_pos`.
///
/// Tracks nesting depth and skips over string literals and comments
/// to avoid matching parens inside them.
fn find_matching_close_paren(source: &str, open_pos: usize) -> Option<usize> {
    let bytes = source.as_bytes();
    let mut depth = 0;
    let mut i = open_pos;

    while i < source.len() {
        match bytes[i] {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            b'"' | b'\'' => {
                i = skip_string_literal(source, i, bytes[i])?;
                continue;
            }
            b'#' => {
                while i < source.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }

    None
}

/// Search for a keyword within a call expression, skipping string literals and comments.
fn find_keyword_in_call(source: &str, start: usize, end: usize, keyword: &str) -> Option<usize> {
    let bytes = source.as_bytes();
    let mut i = start;

    while i < end {
        match bytes[i] {
            b'"' | b'\'' => {
                i = skip_string_literal(source, i, bytes[i])?;
            }
            b'#' => {
                while i < end && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            _ => {
                if bytes[i..].starts_with(keyword.as_bytes()) {
                    return Some(i);
                }
                i += 1;
            }
        }
    }

    None
}

/// Parse a Python string literal at the given byte offset.
/// Returns (start, end) byte offsets including quotes.
fn parse_string_literal(source: &str, offset: usize) -> Option<(usize, usize)> {
    let rest = &source[offset..];
    let rest = rest.trim_start();
    let trimmed_offset = offset + (source[offset..].len() - rest.len());

    if rest.starts_with("\"\"\"") {
        let content_start = trimmed_offset + 3;
        let end = find_triple_quote_end(source, content_start, "\"\"\"")?;
        Some((trimmed_offset, end + 3))
    } else if rest.starts_with("'''") {
        let content_start = trimmed_offset + 3;
        let end = find_triple_quote_end(source, content_start, "'''")?;
        Some((trimmed_offset, end + 3))
    } else if rest.starts_with('"') {
        let content_start = trimmed_offset + 1;
        let end = find_single_quote_end(source, content_start, '"')?;
        Some((trimmed_offset, end + 1))
    } else if rest.starts_with('\'') {
        let content_start = trimmed_offset + 1;
        let end = find_single_quote_end(source, content_start, '\'')?;
        Some((trimmed_offset, end + 1))
    } else {
        None
    }
}

/// Find the end of a triple-quoted string (position of the closing triple-quote).
fn find_triple_quote_end(source: &str, start: usize, quote: &str) -> Option<usize> {
    let mut i = start;
    let bytes = source.as_bytes();

    while i < source.len() {
        if bytes[i] == b'\\' {
            i += 2; // skip escaped character
            continue;
        }
        if bytes[i..].starts_with(quote.as_bytes()) {
            return Some(i);
        }
        i += 1;
    }

    None
}

/// Find the end of a single-quoted string (position of the closing quote).
fn find_single_quote_end(source: &str, start: usize, quote: char) -> Option<usize> {
    let mut i = start;
    let bytes = source.as_bytes();

    while i < source.len() {
        if bytes[i] == b'\\' {
            i += 2; // skip escaped character
            continue;
        }
        if bytes[i] == quote as u8 {
            return Some(i);
        }
        i += 1;
    }

    None
}

/// A new value for the assertion at `line` in some source file.
pub(super) struct InlineValue<'a> {
    /// One-based line recorded when the snapshot was produced.
    pub line: u32,

    pub content: &'a str,

    /// Function containing the assertion. Finds the correct call even if `line`
    /// is stale from a previous multiline inline accept.
    pub function_name: Option<&'a str>,
}

/// Applies values one after another, each looked up in the result of the previous ones.
///
/// Values are applied in the given order, so pass them in descending line order
/// to keep earlier replacements from shifting later ones. Nothing is written.
pub(super) fn apply_inline_values<'a>(
    source: String,
    source_path: &str,
    values: impl IntoIterator<Item = InlineValue<'a>>,
) -> io::Result<String> {
    let mut source = IndexedSource::new(source);
    // Located in `source` but not yet applied, in descending order.
    let mut edits: Vec<(InlineLocation, &str)> = Vec::new();
    let mut previous_target = None;

    for value in values {
        let target = (value.line, value.function_name);
        let repeats_previous = previous_target.replace(target) == Some(target);

        // Parametrized cases share one call, whose last value wins. A string right
        // after the literal could join with an empty value, so look that up again.
        if repeats_previous
            && let Some((location, content)) = edits.last_mut()
            && !source.text[location.end..].starts_with(['"', '\''])
        {
            *content = value.content;
            continue;
        }

        let locate =
            |source: &IndexedSource| source.locate(source_path, value.line, value.function_name);

        // Locating a call reads nothing past its end, so unapplied edits beyond
        // that point cannot change the outcome. Otherwise, apply them first.
        let location = match (edits.last(), locate(&source)) {
            (None, location) => location?,
            (Some((next, _)), Ok(location)) if location.call_end < next.start => location,
            _ => {
                source = IndexedSource::new(apply_descending(&source.text, &edits));
                edits.clear();
                locate(&source)?
            }
        };
        edits.push((location, value.content));
    }

    Ok(apply_descending(&source.text, &edits))
}

fn apply_descending(source: &str, edits: &[(InlineLocation, &str)]) -> String {
    splice(
        source,
        edits.iter().rev().map(|(location, content)| {
            let literal = generate_inline_literal(content, location.indent);
            (location.start, location.end, literal)
        }),
    )
}

/// Read a file, replace the inline value at one call, and write the file.
pub(super) fn rewrite_inline_snapshot(source_path: &str, value: InlineValue<'_>) -> io::Result<()> {
    let source = fs::read_to_string(source_path)?;
    let new_source = apply_inline_values(source, source_path, [value])?;

    crate::storage::write_file_atomically(Utf8Path::new(source_path), new_source.as_bytes())
}

#[cfg(test)]
mod tests {
    use indoc::indoc;

    use super::*;

    fn locate(
        source: &str,
        line_number: u32,
        function_name: Option<&str>,
    ) -> Option<InlineLocation> {
        find_inline_argument(
            &IndexedSource::new(source.to_string()),
            line_number,
            function_name,
        )
    }

    #[test]
    fn dedent_single_line() {
        insta::assert_snapshot!(dedent("hello"), @"hello");
    }

    #[test]
    fn dedent_multi_line() {
        insta::assert_snapshot!(dedent("    line 1\n    line 2\n"), @r"
        line 1
        line 2
        ");
    }

    #[test]
    fn dedent_mixed_indent() {
        insta::assert_snapshot!(dedent("    line 1\n        line 2\n    line 3\n"), @r"
        line 1
            line 2
        line 3
        ");
    }

    #[test]
    fn dedent_empty() {
        insta::assert_snapshot!(dedent(""), @"");
    }

    #[test]
    fn dedent_only_whitespace() {
        insta::assert_snapshot!(dedent("   \n   \n"), @"");
    }

    #[test]
    fn dedent_with_empty_lines() {
        insta::assert_snapshot!(dedent("    line 1\n\n    line 2\n"), @r"
        line 1

        line 2
        ");
    }

    #[test]
    fn generate_literal_single_line() {
        insta::assert_snapshot!(generate_inline_literal("hello", 4), @r#""hello""#);
    }

    #[test]
    fn generate_literal_with_quotes() {
        insta::assert_snapshot!(generate_inline_literal("say \"hi\"", 4), @r#""say \"hi\"""#);
    }

    #[test]
    fn generate_literal_with_backslash() {
        insta::assert_snapshot!(generate_inline_literal("path\\to\\file", 4), @r#""path\\to\\file""#);
    }

    #[test]
    fn generate_literal_multi_line() {
        insta::assert_snapshot!(generate_inline_literal(indoc! {r"
            line 1
            line 2
        "}, 4), @r#"
        """\
                line 1
                line 2
                """
        "#);
    }

    #[test]
    fn generate_literal_multi_line_no_trailing_newline() {
        insta::assert_snapshot!(generate_inline_literal(indoc! {r"
            line 1
            line 2"}, 4), @r#"
        """\
                line 1
                line 2
                """
        "#);
    }

    #[test]
    fn find_inline_simple() {
        let source = "    karva.assert_snapshot('hello', inline=\"\")\n";
        let loc = locate(source, 1, None).expect("should find");
        insta::assert_snapshot!(&source[loc.start..loc.end], @r#""""#);
        assert_eq!(loc.indent, 4);
    }

    #[test]
    fn find_inline_with_content() {
        let source = "    karva.assert_snapshot('hello', inline=\"hello world\")\n";
        let loc = locate(source, 1, None).expect("should find");
        insta::assert_snapshot!(&source[loc.start..loc.end], @r#""hello world""#);
    }

    #[test]
    fn find_inline_triple_quoted() {
        let source = "    karva.assert_snapshot('hello', inline=\"\"\"hello world\"\"\")\n";
        let loc = locate(source, 1, None).expect("should find");
        insta::assert_snapshot!(&source[loc.start..loc.end], @r#""""hello world""""#);
    }

    #[test]
    fn find_inline_single_quoted() {
        let source = "    karva.assert_snapshot('hello', inline='')\n";
        let loc = locate(source, 1, None).expect("should find");
        insta::assert_snapshot!(&source[loc.start..loc.end], @"''");
    }

    #[test]
    fn find_inline_multiline_call() {
        let source = "    karva.assert_snapshot(\n        'hello',\n        inline=\"\"\n    )\n";
        let loc = locate(source, 1, None).expect("should find");
        insta::assert_snapshot!(&source[loc.start..loc.end], @r#""""#);
        assert_eq!(loc.indent, 4);
    }

    #[test]
    fn find_inline_not_found() {
        let source = "    karva.assert_snapshot('hello')\n";
        assert!(locate(source, 1, None).is_none());
    }

    #[test]
    fn find_inline_line_2() {
        let source = indoc! {r#"
            import karva
                karva.assert_snapshot('hello', inline="")
        "#};
        let loc = locate(source, 2, None).expect("should find");
        insta::assert_snapshot!(&source[loc.start..loc.end], @r#""""#);
    }

    #[test]
    fn find_inline_does_not_match_later_call() {
        let source = "\
    karva.assert_snapshot('hello')
    karva.assert_snapshot('world', inline=\"\")
";
        assert!(locate(source, 1, None).is_none());
        let loc = locate(source, 2, None).expect("should find on line 2");
        insta::assert_snapshot!(&source[loc.start..loc.end], @r#""""#);
    }

    #[test]
    fn find_inline_json_snapshot() {
        let source = "    karva.assert_json_snapshot({'a': 1}, inline=\"\")\n";
        let loc = locate(source, 1, None).expect("should find");
        insta::assert_snapshot!(&source[loc.start..loc.end], @r#""""#);
    }

    #[test]
    fn find_inline_skips_string_containing_inline() {
        let source = "    karva.assert_snapshot('inline=bad', inline=\"good\")\n";
        let loc = locate(source, 1, None).expect("should find");
        insta::assert_snapshot!(&source[loc.start..loc.end], @r#""good""#);
    }

    #[test]
    fn find_inline_skips_comments_and_strings_before_call() {
        let source = indoc! {r#"
            # karva.assert_snapshot('comment', inline="wrong")
            text = 'karva.assert_snapshot("string", inline="wrong")'
            karva.assert_snapshot('real', inline="right")
        "#};
        let loc = locate(source, 1, None).expect("should find");
        insta::assert_snapshot!(&source[loc.start..loc.end], @r#""right""#);
    }

    #[test]
    fn find_inline_ignores_snapshot_name_suffixes() {
        let source = indoc! {r#"
            myassert_snapshot('fake', inline="wrong")
            karva.assert_snapshot('real', inline="right")
        "#};
        let loc = locate(source, 1, None).expect("should find");
        assert_eq!(&source[loc.start..loc.end], "\"right\"");
    }

    #[test]
    fn find_inline_handles_crlf_source() {
        let source = "\r\n\r\ndef test_snapshot():\r\n    # 界\r\n    karva.assert_snapshot('real', inline=\"right\")\r\n";
        let loc = locate(source, 5, Some("test_snapshot")).expect("should find");
        assert_eq!(&source[loc.start..loc.end], "\"right\"");
    }

    #[test]
    fn dedent_handles_unicode_indentation() {
        assert_eq!(dedent(" one\n\u{3000}two"), "one\ntwo");
    }

    #[test]
    fn splice_replaces_each_range() {
        insta::assert_snapshot!(
            splice("hello world", [(0, 0, "> "), (0, 5, "bye"), (6, 11, "rust")]),
            @"> bye rust"
        );
    }

    /// Batching must be unobservable, including where one replacement affects the next.
    #[rstest::rstest]
    fn batched_values_match_applying_each_alone(#[values("\n", "\r\n")] newline: &str) {
        let source = indoc! {r#"
            # assert_snapshot("comment", inline="")
            def test_a():
                assert_snapshot(f"{'é'}(", inline="")
                assert_snapshot("1", inline=""); assert_snapshot("2", inline="b")

            class TestB:
                async def test_b(self, x):
                    assert_json_snapshot(
                        # inline="no"
                        {"inline=": x},
                        inline='''
                        日本語 assert_snapshot("no", inline="")
                        ''',
                    )

            def test_c():
                assert_snapshot("joined", inline="a""b")

            def test_d():
                assert_snapshot(outer(assert_snapshot("in", inline="i")), inline="o")
                assert_snapshot("outer", inline="o", other=(
                    assert_snapshot("inner", inline="a""b")))
        "#}
        .replace('\n', newline);
        let lines = u32::try_from(source.lines().count()).expect("few lines");
        let contents = ["", "x", "\"quoted\\", "one\n\n  \"\"\"ü\"\"\"\n"];
        let functions = [None, Some("test_a"), Some("test_b"), Some("test_c")];

        // Every pair and triple of targets covers repeats, stale lines and wrong order.
        let mut targets = Vec::new();
        for line in 1..=lines + 1 {
            for function_name in functions {
                targets.push((line, function_name));
            }
        }
        let value = |index: usize, content: usize| {
            let (line, function_name) = targets[index % targets.len()];
            InlineValue {
                line,
                content: contents[content % contents.len()],
                function_name,
            }
        };

        let mut accepted = 0;
        for first in 0..targets.len() {
            for second in 0..targets.len() {
                let values = || {
                    [
                        value(first, first + second),
                        value(second, first),
                        value(first * 7 + second * 3, second),
                    ]
                };
                let batched = apply_inline_values(source.clone(), "test.py", values());
                let one_by_one = values()
                    .into_iter()
                    .try_fold(source.clone(), |source, value| {
                        apply_inline_values(source, "test.py", [value])
                    });

                accepted += usize::from(batched.is_ok());
                assert_eq!(
                    batched.map_err(|error| error.to_string()),
                    one_by_one.map_err(|error| error.to_string())
                );
            }
        }
        assert!(
            accepted > 1000,
            "only {accepted} combinations were accepted"
        );
    }

    #[test]
    fn find_inline_skips_wrong_function() {
        let source = indoc! {r#"
            def test_wrong():
                karva.assert_snapshot('wrong', inline="wrong_value")

            def test_right():
                karva.assert_snapshot('right', inline="")
        "#};
        let loc = locate(source, 1, Some("test_right")).expect("should find test_right");
        insta::assert_snapshot!(&source[loc.start..loc.end], @r#""""#);
    }

    #[test]
    fn find_inline_no_function_name_returns_first() {
        let source = indoc! {r#"
            def test_wrong():
                karva.assert_snapshot('wrong', inline="wrong_value")

            def test_right():
                karva.assert_snapshot('right', inline="")
        "#};
        let loc = locate(source, 1, None).expect("should find first");
        insta::assert_snapshot!(&source[loc.start..loc.end], @r#""wrong_value""#);
    }

    #[test]
    fn containing_function_name_simple() {
        let source = indoc! {r#"
            def test_hello():
                karva.assert_snapshot('hello', inline="")"#};
        let name = containing_function_name(source, source.len());
        insta::assert_snapshot!(name.unwrap(), @"test_hello");
    }

    #[test]
    fn containing_function_name_async() {
        let source = indoc! {r#"
            async def test_hello():
                karva.assert_snapshot('hello', inline="")"#};
        let name = containing_function_name(source, source.len());
        insta::assert_snapshot!(name.unwrap(), @"test_hello");
    }

    #[test]
    fn containing_function_name_skips_inner_def() {
        let source = indoc! {r#"
            def test_outer():
                class Custom:
                    def __repr__(self) -> str:
                        return "CustomRepr"

                karva.assert_snapshot(Custom(), inline="")"#};
        let call_pos = source.find("karva.assert_snapshot").expect("call found");
        let name = containing_function_name(source, call_pos);
        insta::assert_snapshot!(name.unwrap(), @"test_outer");
    }

    #[test]
    fn find_inline_with_inner_class_def() {
        let source = indoc! {r#"
            def test_custom():
                class Custom:
                    def __repr__(self) -> str:
                        return "CustomRepr"

                karva.assert_snapshot(Custom(), inline="")
        "#};
        let loc = locate(source, 1, Some("test_custom")).expect("should find");
        insta::assert_snapshot!(&source[loc.start..loc.end], @r#""""#);
    }
}
