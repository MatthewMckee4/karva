use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use karva_cli::MigrateCommand;
use karva_python_semantic::{DecoratorBindings, KnownBinding};
use ruff_python_ast::{Expr, Stmt};
use ruff_python_parser::{Mode, ParseOptions, parse};
use ruff_text_size::Ranged;
use similar::TextDiff;

use crate::ExitStatus;

/// Applies the first conservative pytest-to-Karva migration.
pub fn migrate(args: MigrateCommand) -> Result<ExitStatus> {
    let apply = args.fix;
    let mut changed = 0;
    let mut stdout = io::stdout().lock();

    for path in args.paths {
        let path = validate_path(path)?;
        let original = fs::read_to_string(&path)
            .with_context(|| format!("failed to read `{}`", path.display()))?;
        let migrated = migrate_source(&original);
        if migrated == original {
            continue;
        }

        changed += 1;
        if apply {
            write_atomically(&path, migrated.as_bytes())?;
            writeln!(stdout, "updated {}", path.display())?;
        } else {
            write_diff(&mut stdout, &path, &original, &migrated)?;
        }
    }

    if !apply && changed == 0 {
        writeln!(stdout, "no safe migrations found")?;
    }
    Ok(ExitStatus::Success)
}

fn validate_path(path: PathBuf) -> Result<PathBuf> {
    if !path.is_file() {
        bail!("migration path `{}` is not a regular file", path.display());
    }
    if path.extension().and_then(|extension| extension.to_str()) != Some("py") {
        bail!("migration path `{}` is not a Python file", path.display());
    }
    Ok(path)
}

/// Rewrites only a complete, single-line direct parametrization decorator.
/// Multiline calls and indirect parametrization remain untouched for an explicit review.
fn migrate_source(source: &str) -> String {
    let Some(module) = parse(source, ParseOptions::from(Mode::Module))
        .ok()
        .and_then(ruff_python_parser::Parsed::try_into_module)
    else {
        return source.to_owned();
    };
    let statements = module.suite();
    let mut replacements = Vec::new();
    for statement in statements {
        let Stmt::FunctionDef(function) = statement else {
            continue;
        };
        let bindings = DecoratorBindings::before(statements, statement.range().start());
        for decorator in &function.decorator_list {
            let Expr::Call(call) = &decorator.expression else {
                continue;
            };
            let Expr::Attribute(attribute) = call.func.as_ref() else {
                continue;
            };
            if attribute.attr.as_str() != "parametrize"
                || bindings.binding_for(&attribute.value) != Some(KnownBinding::PytestMark)
                || call.arguments.args.len() != 2
                || !call.arguments.keywords.is_empty()
                || !is_safe_argnames(&call.arguments.args[0])
                || !is_safe_values(&call.arguments.args[1])
                || source[call.range().start().to_usize()..call.range().end().to_usize()]
                    .contains('\n')
            {
                continue;
            }
            replacements.push((
                call.func.range().start().to_usize(),
                call.func.range().end().to_usize(),
            ));
        }
    }
    if replacements.is_empty() {
        return source.to_owned();
    }
    let mut output = source.to_owned();
    for (start, end) in replacements.into_iter().rev() {
        output.replace_range(start..end, "karva.tags.parametrize");
    }
    if has_karva_import(statements) {
        return output;
    }
    insert_karva_import(&output, statements)
}

fn has_karva_import(statements: &[Stmt]) -> bool {
    statements.iter().any(|statement| match statement {
        Stmt::Import(import) => import
            .names
            .iter()
            .any(|alias| alias.name.as_str() == "karva" && alias.asname.is_none()),
        _ => false,
    })
}

fn is_safe_values(expression: &Expr) -> bool {
    let elements = match expression {
        Expr::List(list) => &list.elts,
        Expr::Tuple(tuple) => &tuple.elts,
        _ => return false,
    };
    elements.iter().all(|element| {
        matches!(
            element,
            Expr::StringLiteral(_)
                | Expr::NumberLiteral(_)
                | Expr::BooleanLiteral(_)
                | Expr::NoneLiteral(_)
        )
    })
}

fn is_safe_argnames(expression: &Expr) -> bool {
    match expression {
        Expr::StringLiteral(_) => true,
        Expr::List(list) => list
            .elts
            .iter()
            .all(|element| matches!(element, Expr::StringLiteral(_))),
        Expr::Tuple(tuple) => tuple
            .elts
            .iter()
            .all(|element| matches!(element, Expr::StringLiteral(_))),
        _ => false,
    }
}

fn insert_karva_import(source: &str, statements: &[Stmt]) -> String {
    let offset = statements
        .iter()
        .take_while(|statement| {
            matches!(statement, Stmt::Import(_) | Stmt::ImportFrom(_))
                || matches!(statement, Stmt::Expr(expression) if matches!(expression.value.as_ref(), Expr::StringLiteral(_)))
        })
        .last()
        .map_or(0, |statement| statement.range().end().to_usize());
    let line_end = if offset == 0 {
        source
            .split_inclusive('\n')
            .take_while(|line| {
                let content = line.trim_end_matches(['\r', '\n']);
                content.starts_with("#!")
                    || content.contains("coding[:=]")
                    || content.contains("coding=")
            })
            .map(str::len)
            .sum()
    } else {
        source[offset..]
            .find('\n')
            .map_or(source.len(), |end| offset + end + 1)
    };
    let newline = if source.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut output = String::with_capacity(source.len() + 12);
    output.push_str(&source[..line_end]);
    output.push_str("import karva");
    output.push_str(newline);
    output.push_str(&source[line_end..]);
    output
}

fn write_diff(output: &mut impl Write, path: &Path, original: &str, migrated: &str) -> Result<()> {
    let diff = TextDiff::from_lines(original, migrated);
    let path = path.display().to_string();
    write!(output, "{}", diff.unified_diff().header(&path, &path))?;
    Ok(())
}

fn write_atomically(path: &Path, contents: &[u8]) -> Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let permissions = fs::metadata(path)
        .with_context(|| format!("failed to inspect `{}`", path.display()))?
        .permissions();
    let mut temporary = tempfile::NamedTempFile::new_in(parent).with_context(|| {
        format!(
            "failed to create a temporary file beside `{}`",
            path.display()
        )
    })?;
    temporary.write_all(contents).with_context(|| {
        format!(
            "failed to write a temporary file beside `{}`",
            path.display()
        )
    })?;
    temporary
        .as_file()
        .set_permissions(permissions)
        .with_context(|| format!("failed to preserve permissions for `{}`", path.display()))?;
    temporary
        .persist(path)
        .map_err(|error| error.error)
        .with_context(|| format!("failed to replace `{}`", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::migrate_source;

    #[test]
    fn migrates_simple_pytest_parametrize_and_preserves_pytest_import() {
        let source = "import pytest\n\n@pytest.mark.parametrize(\"value\", [1, 2])\ndef test_value(value):\n    assert value\n";

        assert_eq!(
            migrate_source(source),
            "import pytest\nimport karva\n\n@karva.tags.parametrize(\"value\", [1, 2])\ndef test_value(value):\n    assert value\n"
        );
    }

    #[test]
    fn inserts_karva_after_future_import() {
        let source = "from __future__ import annotations\n\nimport pytest\n\n@pytest.mark.parametrize(\"value\", [1])\ndef test_value(value):\n    pass\n";

        assert!(
            migrate_source(source)
                .starts_with("from __future__ import annotations\n\nimport pytest\nimport karva\n")
        );
    }

    #[test]
    fn adds_module_import_for_from_karva_import() {
        let source = "from karva import tags\n\nimport pytest\n\n@pytest.mark.parametrize(\"value\", [1])\ndef test_value(value):\n    pass\n";

        assert!(
            migrate_source(source)
                .starts_with("from karva import tags\n\nimport pytest\nimport karva\n")
        );
    }

    #[test]
    fn leaves_multiline_and_indirect_parametrize_unchanged() {
        let source = "import pytest\n\n@pytest.mark.parametrize(\n    \"value\", [1, 2]\n)\ndef test_value(value):\n    pass\n\n@pytest.mark.parametrize(\"value\", [1], indirect=True)\ndef test_indirect(value):\n    pass\n";

        assert_eq!(migrate_source(source), source);
    }

    #[test]
    fn declines_shadowed_and_late_pytest_bindings() {
        let source = "@pytest.mark.parametrize(\"value\", [1])\ndef test_late(value):\n    pass\n\npytest = object()\n\nimport pytest\n@pytest.mark.parametrize(\"value\", [1])\ndef test_shadowed(value):\n    pass\n";

        assert_eq!(
            migrate_source(source),
            "import karva\n@pytest.mark.parametrize(\"value\", [1])\ndef test_late(value):\n    pass\n\npytest = object()\n\nimport pytest\n@karva.tags.parametrize(\"value\", [1])\ndef test_shadowed(value):\n    pass\n"
        );
    }

    #[test]
    fn preserves_docstring_and_crlf_when_adding_import() {
        let source = "#!/usr/bin/env uv run karva\r\n\"\"\"module docs\"\"\"\r\n\r\nimport pytest\r\n\r\n@pytest.mark.parametrize(\"value\", [1])\r\ndef test_value(value):\r\n    pass\r\n";

        let migrated = migrate_source(source);
        assert!(migrated.starts_with(
            "#!/usr/bin/env uv run karva\r\n\"\"\"module docs\"\"\"\r\n\r\nimport pytest\r\nimport karva\r\n"
        ));
        assert!(migrated.contains("@karva.tags.parametrize(\"value\", [1])\r\n"));
    }

    #[test]
    fn migration_is_idempotent() {
        let source = "import pytest\n\n@pytest.mark.parametrize(\"value\", [1, 2])\ndef test_value(value):\n    assert value\n";
        let once = migrate_source(source);
        assert_eq!(migrate_source(&once), once);
    }
}
