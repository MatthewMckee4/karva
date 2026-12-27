use crate::{Annotation, Diagnostic, RenderedDiagnostic, Severity};
use annotate_snippets::{
    Annotation as SnippetAnnotation, AnnotationKind, Element, Level, Renderer, Snippet,
};
use camino::{Utf8Path, Utf8PathBuf};
use ruff_source_file::SourceFile;
use ruff_text_size::TextRange;

/// Shape used when rendering diagnostics for users.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagnosticFormat {
    Full,
    Concise,
}

/// Terminal-specific diagnostic rendering settings.
#[derive(Debug, Clone, Copy)]
pub struct DisplayDiagnosticConfig {
    format: DiagnosticFormat,
    color: bool,
}

impl DisplayDiagnosticConfig {
    pub fn new(format: DiagnosticFormat, color: bool) -> Self {
        Self { format, color }
    }
}

/// Renders a worker diagnostic into transport-safe plain and terminal forms.
pub fn render_diagnostic(
    diagnostic: &Diagnostic,
    cwd: &Utf8Path,
    config: DisplayDiagnosticConfig,
) -> RenderedDiagnostic {
    let rendered = render(diagnostic, cwd, config.format, false);
    let colored_rendered = render(diagnostic, cwd, config.format, config.color);
    RenderedDiagnostic::new(
        diagnostic.code(),
        diagnostic.severity(),
        diagnostic.primary_message(),
        rendered,
    )
    .with_colored_rendered(colored_rendered)
    .with_exception(diagnostic.exception().cloned())
}

fn render(
    diagnostic: &Diagnostic,
    cwd: &Utf8Path,
    format: DiagnosticFormat,
    color: bool,
) -> String {
    if format == DiagnosticFormat::Concise {
        let mut rendered = render_concise(diagnostic, cwd);
        if let Some(exception) = diagnostic.exception() {
            rendered.push_str(&exception.render(cwd));
        }
        return rendered;
    }

    let mut rendered = render_message(
        diagnostic.severity(),
        Some(diagnostic.code()),
        diagnostic.primary_message(),
        diagnostic.annotations(),
        cwd,
        color,
    );
    for diagnostic in diagnostic.sub_diagnostics() {
        rendered.push_str(&render_message(
            diagnostic.severity(),
            None,
            diagnostic.message(),
            diagnostic.annotations(),
            cwd,
            color,
        ));
        if let Some(body) = diagnostic.body_text() {
            rendered.push_str(body);
            if !body.ends_with('\n') {
                rendered.push('\n');
            }
        }
    }
    if let Some(exception) = diagnostic.exception() {
        rendered.push_str(&exception.render(cwd));
    }
    rendered.push('\n');
    rendered
}

fn render_concise(diagnostic: &Diagnostic, cwd: &Utf8Path) -> String {
    let severity = severity_name(diagnostic.severity());
    if let Some(annotation) = diagnostic.primary_annotation() {
        let span = annotation.span();
        let location = span
            .source_file()
            .to_source_code()
            .line_column(span.range().start());
        format!(
            "{}:{location}: {severity}[{}] {}\n",
            display_path(span.source_file(), cwd),
            diagnostic.code(),
            diagnostic.concise_message()
        )
    } else {
        format!(
            "{severity}[{}] {}\n",
            diagnostic.code(),
            diagnostic.concise_message()
        )
    }
}

fn render_message(
    severity: Severity,
    code: Option<&str>,
    message: &str,
    annotations: &[Annotation],
    cwd: &Utf8Path,
    color: bool,
) -> String {
    let mut files: Vec<(&SourceFile, Vec<&Annotation>)> = Vec::new();
    for annotation in annotations {
        let source_file = annotation.span().source_file();
        if let Some((_, file_annotations)) = files
            .iter_mut()
            .find(|(existing, _)| *existing == source_file)
        {
            file_annotations.push(annotation);
        } else {
            files.push((source_file, vec![annotation]));
        }
    }
    let paths = files
        .iter()
        .map(|(source_file, _)| display_path(source_file, cwd).into_string())
        .collect::<Vec<_>>();
    let snippets = files
        .iter_mut()
        .zip(&paths)
        .flat_map(|((source_file, annotations), path)| {
            let groups = if annotations.windows(2).all(|pair| {
                source_file
                    .to_source_code()
                    .line_column(pair[0].span().range().start())
                    .line
                    == source_file
                        .to_source_code()
                        .line_column(pair[1].span().range().start())
                        .line
            }) {
                annotations.sort_by_key(|annotation| annotation.span().range().start());
                vec![annotations.clone()]
            } else {
                annotations
                    .iter()
                    .map(|annotation| vec![*annotation])
                    .collect()
            };
            groups
                .into_iter()
                .map(move |annotations| annotated_snippet(source_file, path, &annotations))
        });
    let level_name = match severity {
        Severity::Info => "info",
        Severity::Warning => "warning",
        Severity::Error | Severity::Fatal => "error",
    };
    let title_prefix_width = level_name.len() + 2 + code.map_or(0, |code| code.len() + 2);
    let continuation_prefix = format!("\n{}", " ".repeat(title_prefix_width));
    let message = message.replace(&continuation_prefix, "\n");
    let mut title = level(severity).primary_title(message);
    if let Some(code) = code {
        title = title.id(code);
    }
    let elements = snippets.map(Element::from).collect::<Vec<_>>();
    let report = [title.elements(elements)];
    let renderer = if color {
        Renderer::styled()
    } else {
        Renderer::plain()
    };
    let rendered = renderer.render(&report);
    let rendered = compact_gutter_padding(&rendered);
    format!("{rendered}\n")
}

/// Builds a snippet from only the source lines its annotations need.
///
/// `annotate-snippets` indexes every line it is given, so passing the whole file
/// would make each diagnostic cost time proportional to the file's length.
///
/// The window starts one line before the first annotation. The renderer sizes the
/// gutter from the text before the last annotation's end, and draws an annotation
/// at the end of the file on the preceding line, so both need that extra line.
fn annotated_snippet<'a>(
    source_file: &'a SourceFile,
    path: &'a str,
    annotations: &[&'a Annotation],
) -> Snippet<'a, SnippetAnnotation<'a>> {
    let source = source_file.to_source_code();
    let ranges = || {
        annotations
            .iter()
            .map(|annotation| annotation.span().range())
    };
    let start = ranges().map(TextRange::start).min().unwrap_or_default();
    let end = ranges().map(TextRange::end).max().unwrap_or_default();

    let first_line = source.line_index(start).saturating_sub(1);
    let window = TextRange::new(
        source.line_start(first_line),
        source.line_end(source.line_index(end)),
    );

    Snippet::source(source.slice(window))
        .line_start(first_line.get())
        .path(path)
        .fold(true)
        .annotations(annotations.iter().map(|annotation| {
            let range = annotation.span().range() - window.start();
            let kind = if annotation.is_primary() {
                AnnotationKind::Primary
            } else {
                AnnotationKind::Context
            };
            let rendered_annotation = kind.span(range.into());
            if let Some(message) = annotation.message_text() {
                rendered_annotation.label(message)
            } else {
                rendered_annotation
            }
        }))
}

fn compact_gutter_padding(rendered: &str) -> String {
    let lines = rendered.lines().collect::<Vec<_>>();
    lines
        .iter()
        .enumerate()
        .filter(|(index, line)| {
            !is_gutter_padding(line)
                || lines
                    .get(index + 1)
                    .is_some_and(|next| is_source_line(next))
        })
        .map(|(_, line)| *line)
        .collect::<Vec<_>>()
        .join("\n")
}

fn is_source_line(line: &str) -> bool {
    let visible = visible_text(line);
    let visible = visible.trim_start();
    let digits = visible
        .char_indices()
        .take_while(|(_, character)| character.is_ascii_digit())
        .map(|(index, character)| index + character.len_utf8())
        .last()
        .unwrap_or(0);
    digits > 0 && visible[digits..].starts_with(" |")
}

fn is_gutter_padding(line: &str) -> bool {
    visible_text(line).trim() == "|"
}

fn visible_text(line: &str) -> String {
    let mut visible = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(character) = chars.next() {
        if character == '\u{1b}' {
            for escape_character in chars.by_ref() {
                if escape_character.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            visible.push(character);
        }
    }
    visible
}

fn display_path(source_file: &SourceFile, cwd: &Utf8Path) -> Utf8PathBuf {
    let path = Utf8Path::new(source_file.name());
    path.strip_prefix(cwd).unwrap_or(path).to_path_buf()
}

fn level<'a>(severity: Severity) -> Level<'a> {
    match severity {
        Severity::Info => Level::INFO,
        Severity::Warning => Level::WARNING,
        Severity::Error | Severity::Fatal => Level::ERROR,
    }
}

fn severity_name(severity: Severity) -> &'static str {
    match severity {
        Severity::Info => "info",
        Severity::Warning => "warning",
        Severity::Error => "error",
        Severity::Fatal => "fatal",
    }
}

#[cfg(test)]
mod tests {
    use annotate_snippets::{AnnotationKind, Level, Renderer, Snippet};
    use insta::assert_snapshot;
    use rstest::rstest;
    use ruff_source_file::SourceFileBuilder;
    use ruff_text_size::{TextRange, TextSize};

    use super::{annotated_snippet, compact_gutter_padding, is_gutter_padding, render_message};
    use crate::{Annotation, Severity, Span};

    /// Compares every pair of spans rendered from the window and from the whole source.
    ///
    /// The ten-line source crosses a change in line-number gutter width.
    #[rstest]
    fn windowed_snippet_matches_whole_file(
        #[values(
            "",
            "\n",
            "a",
            "a\n\n",
            "\n\nab\n",
            "\t'é界'\n\n)",
            "a\r\n\r\n\tb\r\n",
            "\u{feff}a\nb\n",
            "\n\n\n\n\n\n\n\n\na"
        )]
        source: &str,
    ) -> Result<(), std::num::TryFromIntError> {
        let file = SourceFileBuilder::new("test.py", source).finish();
        let offsets = (0..=source.len())
            .filter(|offset| source.is_char_boundary(*offset))
            .collect::<Vec<_>>();
        let mut annotations = Vec::new();
        for (index, start) in offsets.iter().enumerate() {
            for end in &offsets[index..] {
                let range = TextRange::new(TextSize::try_from(*start)?, TextSize::try_from(*end)?);
                annotations.push(Span::from(file.clone()).with_range(range));
            }
        }

        let renderer = Renderer::styled();
        for primary in &annotations {
            for context in &annotations {
                let whole = Snippet::source(source).path("test.py").annotations([
                    AnnotationKind::Primary
                        .span(primary.range().into())
                        .label("here"),
                    AnnotationKind::Context.span(context.range().into()),
                ]);
                let primary = Annotation::primary(primary.clone()).message("here");
                let context = Annotation::secondary(context.clone());
                let windowed = annotated_snippet(&file, "test.py", &[&primary, &context]);

                assert_eq!(
                    renderer.render(&[Level::ERROR.primary_title("failed").element(windowed)]),
                    renderer.render(&[Level::ERROR.primary_title("failed").element(whole)]),
                    "{primary:?} {context:?}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn renders_line_numbers_from_the_whole_file() {
        let source = format!("{}def test():\n    assert x == y\n", "\n".repeat(998));
        let file = SourceFileBuilder::new("/project/test.py", source).finish();
        let annotation = |start: u32, end: u32| {
            Span::from(file.clone()).with_range(TextRange::new(start.into(), end.into()))
        };

        assert_snapshot!(
            render_message(
                Severity::Error,
                Some("test-failure"),
                "Test failed",
                &[
                    Annotation::primary(annotation(1002, 1006)),
                    Annotation::secondary(annotation(1026, 1027)).message("right"),
                    Annotation::secondary(annotation(1021, 1022)).message("left"),
                ],
                "/project".into(),
                false,
            ),
            @"
        error[test-failure]: Test failed
            --> test.py:999:5
             |
         999 | def test():
             |     ^^^^
            ::: test.py:1000:17
             |
        1000 |     assert x == y
             |                 - right
            ::: test.py:1000:12
             |
        1000 |     assert x == y
             |            - left
        "
        );
    }

    #[test]
    fn keeps_leading_gutter_padding() {
        assert_eq!(
            compact_gutter_padding(
                " --> test.py:4:5\n  |\n4 | def test():\n  | ^^^\n  |\ninfo: failed"
            ),
            " --> test.py:4:5\n  |\n4 | def test():\n  | ^^^\ninfo: failed"
        );
    }

    #[test]
    fn detects_gutter_padding() {
        assert!(is_gutter_padding("  |"));
        assert!(is_gutter_padding("  \u{1b}[1;94m|\u{1b}[0m"));
        assert!(!is_gutter_padding("4 | def test_example():"));
    }
}
