use std::hash::Hasher;
use std::io;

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
        let source = fs::read_to_string(&source_path)?;
        let location = locate_inline_argument(&source, source_path.as_str(), line, function_name)?;
        Ok(Self {
            source_fingerprint: source_fingerprint(&source),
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
    let mut result = String::with_capacity(source.len());
    let mut copied = 0;
    for update in updates {
        result.push_str(&source[copied..update.start]);
        result.push_str(&update.literal);
        copied = update.end;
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
    source: &str,
    line_number: u32,
    function_name: Option<&str>,
) -> Option<InlineLocation> {
    let start_line_idx = (line_number as usize).checked_sub(1)?;

    // Compute the byte offset of the start of start_line_idx
    let line_byte_offset = source
        .split_inclusive('\n')
        .take(start_line_idx)
        .map(str::len)
        .sum();

    let mut search_offset = line_byte_offset;
    loop {
        let (abs_call_start, call_pattern) = find_snapshot_call(source, search_offset)?;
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

const SNAPSHOT_CALL_PATTERNS: &[&str] = &[
    "assert_snapshot(",
    "assert_json_snapshot(",
    "assert_cmd_snapshot(",
];

/// Find the first snapshot assertion call at or after `start` in the source.
///
/// Returns `(position, pattern)` of the earliest match.
fn find_snapshot_call(source: &str, start: usize) -> Option<(usize, &'static str)> {
    let bytes = source.as_bytes();
    let mut i = 0;

    while i < source.len() {
        match bytes[i] {
            b'"' | b'\'' => {
                i = skip_string_literal(source, i, bytes[i])?;
                continue;
            }
            b'#' => {
                while i < source.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            _ if i >= start => {
                let preceded_by_identifier =
                    i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
                if !preceded_by_identifier
                    && let Some(pattern) = SNAPSHOT_CALL_PATTERNS
                        .iter()
                        .find(|pattern| bytes[i..].starts_with(pattern.as_bytes()))
                {
                    return Some((i, *pattern));
                }
            }
            _ => {}
        }
        i += 1;
    }

    None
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

/// Replace a byte range in source text.
fn apply_edit(source: &str, start: usize, end: usize, replacement: &str) -> String {
    let mut result = String::with_capacity(source.len() + replacement.len());
    result.push_str(&source[..start]);
    result.push_str(replacement);
    result.push_str(&source[end..]);
    result
}

/// High-level function: read file, find inline argument, generate new literal, write file.
///
/// When `function_name` is provided, ensures the correct `assert_snapshot` call is
/// found even if line numbers are stale from a previous multiline inline accept.
pub(super) fn rewrite_inline_snapshot(
    source_path: &str,
    line_number: u32,
    new_value: &str,
    function_name: Option<&str>,
) -> io::Result<()> {
    let source = fs::read_to_string(source_path)?;
    let new_source =
        apply_inline_snapshot_update(&source, source_path, line_number, new_value, function_name)?;

    crate::storage::write_file_atomically(Utf8Path::new(source_path), new_source.as_bytes())
}

/// Applies one inline snapshot update to source text without writing it.
pub(super) fn apply_inline_snapshot_update(
    source: &str,
    source_path: &str,
    line_number: u32,
    new_value: &str,
    function_name: Option<&str>,
) -> io::Result<String> {
    let location = locate_inline_argument(source, source_path, line_number, function_name)?;

    let new_literal = generate_inline_literal(new_value, location.indent);
    Ok(apply_edit(
        source,
        location.start,
        location.end,
        &new_literal,
    ))
}

fn locate_inline_argument(
    source: &str,
    source_path: &str,
    line_number: u32,
    function_name: Option<&str>,
) -> io::Result<InlineLocation> {
    find_inline_argument(source, line_number, function_name).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("Could not find inline= argument at {source_path}:{line_number}"),
        )
    })
}

#[cfg(test)]
mod tests {
    use indoc::indoc;

    use super::*;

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
        let loc = find_inline_argument(source, 1, None).expect("should find");
        insta::assert_snapshot!(&source[loc.start..loc.end], @r#""""#);
        assert_eq!(loc.indent, 4);
    }

    #[test]
    fn find_inline_with_content() {
        let source = "    karva.assert_snapshot('hello', inline=\"hello world\")\n";
        let loc = find_inline_argument(source, 1, None).expect("should find");
        insta::assert_snapshot!(&source[loc.start..loc.end], @r#""hello world""#);
    }

    #[test]
    fn find_inline_triple_quoted() {
        let source = "    karva.assert_snapshot('hello', inline=\"\"\"hello world\"\"\")\n";
        let loc = find_inline_argument(source, 1, None).expect("should find");
        insta::assert_snapshot!(&source[loc.start..loc.end], @r#""""hello world""""#);
    }

    #[test]
    fn find_inline_single_quoted() {
        let source = "    karva.assert_snapshot('hello', inline='')\n";
        let loc = find_inline_argument(source, 1, None).expect("should find");
        insta::assert_snapshot!(&source[loc.start..loc.end], @"''");
    }

    #[test]
    fn find_inline_multiline_call() {
        let source = "    karva.assert_snapshot(\n        'hello',\n        inline=\"\"\n    )\n";
        let loc = find_inline_argument(source, 1, None).expect("should find");
        insta::assert_snapshot!(&source[loc.start..loc.end], @r#""""#);
        assert_eq!(loc.indent, 4);
    }

    #[test]
    fn find_inline_not_found() {
        let source = "    karva.assert_snapshot('hello')\n";
        assert!(find_inline_argument(source, 1, None).is_none());
    }

    #[test]
    fn find_inline_line_2() {
        let source = indoc! {r#"
            import karva
                karva.assert_snapshot('hello', inline="")
        "#};
        let loc = find_inline_argument(source, 2, None).expect("should find");
        insta::assert_snapshot!(&source[loc.start..loc.end], @r#""""#);
    }

    #[test]
    fn find_inline_does_not_match_later_call() {
        let source = "\
    karva.assert_snapshot('hello')
    karva.assert_snapshot('world', inline=\"\")
";
        assert!(find_inline_argument(source, 1, None).is_none());
        let loc = find_inline_argument(source, 2, None).expect("should find on line 2");
        insta::assert_snapshot!(&source[loc.start..loc.end], @r#""""#);
    }

    #[test]
    fn find_inline_json_snapshot() {
        let source = "    karva.assert_json_snapshot({'a': 1}, inline=\"\")\n";
        let loc = find_inline_argument(source, 1, None).expect("should find");
        insta::assert_snapshot!(&source[loc.start..loc.end], @r#""""#);
    }

    #[test]
    fn find_inline_skips_string_containing_inline() {
        let source = "    karva.assert_snapshot('inline=bad', inline=\"good\")\n";
        let loc = find_inline_argument(source, 1, None).expect("should find");
        insta::assert_snapshot!(&source[loc.start..loc.end], @r#""good""#);
    }

    #[test]
    fn find_inline_skips_comments_and_strings_before_call() {
        let source = indoc! {r#"
            # karva.assert_snapshot('comment', inline="wrong")
            text = 'karva.assert_snapshot("string", inline="wrong")'
            karva.assert_snapshot('real', inline="right")
        "#};
        let loc = find_inline_argument(source, 1, None).expect("should find");
        insta::assert_snapshot!(&source[loc.start..loc.end], @r#""right""#);
    }

    #[test]
    fn find_inline_ignores_snapshot_name_suffixes() {
        let source = indoc! {r#"
            myassert_snapshot('fake', inline="wrong")
            karva.assert_snapshot('real', inline="right")
        "#};
        let loc = find_inline_argument(source, 1, None).expect("should find");
        assert_eq!(&source[loc.start..loc.end], "\"right\"");
    }

    #[test]
    fn find_inline_handles_crlf_source() {
        let source = "\r\n\r\ndef test_snapshot():\r\n    # 界\r\n    karva.assert_snapshot('real', inline=\"right\")\r\n";
        let loc = find_inline_argument(source, 5, Some("test_snapshot")).expect("should find");
        assert_eq!(&source[loc.start..loc.end], "\"right\"");
    }

    #[test]
    fn dedent_handles_unicode_indentation() {
        assert_eq!(dedent(" one\n\u{3000}two"), "one\ntwo");
    }

    #[test]
    fn apply_edit_simple() {
        insta::assert_snapshot!(apply_edit("hello world", 6, 11, "rust"), @"hello rust");
    }

    #[test]
    fn apply_edit_empty_to_content() {
        insta::assert_snapshot!(apply_edit("inline=\"\"", 7, 9, "\"hello\""), @r#"inline="hello""#);
    }

    #[test]
    fn apply_edit_beginning() {
        insta::assert_snapshot!(apply_edit("hello", 0, 5, "world"), @"world");
    }

    #[test]
    fn find_inline_skips_wrong_function() {
        let source = indoc! {r#"
            def test_wrong():
                karva.assert_snapshot('wrong', inline="wrong_value")

            def test_right():
                karva.assert_snapshot('right', inline="")
        "#};
        let loc =
            find_inline_argument(source, 1, Some("test_right")).expect("should find test_right");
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
        let loc = find_inline_argument(source, 1, None).expect("should find first");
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
        let loc = find_inline_argument(source, 1, Some("test_custom")).expect("should find");
        insta::assert_snapshot!(&source[loc.start..loc.end], @r#""""#);
    }
}
