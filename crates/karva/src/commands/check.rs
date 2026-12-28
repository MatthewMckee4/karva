//! Static compatibility checks that never import project code.

use std::collections::BTreeSet;
use std::io::Write;

use anyhow::{Context as _, Result};
use camino::{Utf8Path, Utf8PathBuf};
use ignore::WalkBuilder;
use karva_cli::CheckCommand;
use karva_collector::{CompatibilityFinding, PytestCompatibility};
use karva_python_semantic::current_python_version;

use crate::ExitStatus;
use crate::utils::cwd;

/// Run the requested static compatibility check.
pub fn check(args: CheckCommand) -> Result<ExitStatus> {
    if !args.pytest {
        anyhow::bail!("specify a compatibility target, such as `--pytest`");
    }

    let cwd = cwd().context("failed to determine the current directory")?;
    let roots = if args.paths.is_empty() {
        vec![cwd.clone()]
    } else {
        args.paths
            .into_iter()
            .map(|path| {
                if path.is_absolute() {
                    path
                } else {
                    cwd.join(path)
                }
            })
            .collect()
    };
    let mut paths = BTreeSet::new();
    for root in roots {
        paths.extend(python_files(&root)?);
    }
    let mut findings = BTreeSet::new();
    let version = current_python_version();
    let mut report = PytestCompatibility::default();
    for path in paths {
        let bytes = std::fs::read(&path).with_context(|| format!("failed to read `{path}`"))?;
        let Ok(source) = String::from_utf8(bytes) else {
            findings.insert(CompatibilityFinding {
                path,
                line: 1,
                is_guidance: false,
                code: "pytest-compatibility-encoding",
                message: "Karva could not inspect this non-UTF-8 file.".into(),
                action: "Review the file manually or convert it to UTF-8.".into(),
            });
            continue;
        };
        report.check_file(&path, &source, version);
    }
    findings.extend(report.findings(&cwd));
    let mut stdout = std::io::stdout().lock();
    for finding in &findings {
        write_finding(&mut stdout, finding, &cwd)?;
    }
    let warnings = findings
        .iter()
        .filter(|finding| !finding.is_guidance)
        .count();
    if warnings == 0 {
        writeln!(stdout, "pytest compatibility check passed")?;
        Ok(ExitStatus::Success)
    } else {
        writeln!(stdout, "{warnings} pytest compatibility finding(s)")?;
        Ok(ExitStatus::Failure)
    }
}

fn python_files(root: &Utf8Path) -> Result<Vec<Utf8PathBuf>> {
    if root.is_file() {
        return Ok(root
            .extension()
            .is_some_and(|extension| extension == "py")
            .then(|| root.to_path_buf())
            .into_iter()
            .collect());
    }
    let mut paths = Vec::new();
    for entry in WalkBuilder::new(root)
        .standard_filters(true)
        .follow_links(false)
        .build()
    {
        let entry = entry.with_context(|| format!("failed to walk `{root}`"))?;
        if !entry
            .file_type()
            .is_some_and(|file_type| file_type.is_file())
            || entry.path().extension().is_none_or(|ext| ext != "py")
        {
            continue;
        }
        let path = Utf8PathBuf::from_path_buf(entry.into_path())
            .map_err(|path| anyhow::anyhow!("non-UTF-8 test path: {}", path.display()))?;
        paths.push(path);
    }
    paths.sort();
    Ok(paths)
}

fn write_finding(
    stdout: &mut impl Write,
    finding: &CompatibilityFinding,
    cwd: &Utf8Path,
) -> Result<()> {
    let path = finding
        .path
        .strip_prefix(cwd)
        .unwrap_or(finding.path.as_path());
    let level = if finding.is_guidance {
        "note"
    } else {
        "warning"
    };
    writeln!(
        stdout,
        "{path}:{}: {level}[{}]: {}\n  help: {}",
        finding.line, finding.code, finding.message, finding.action
    )?;
    Ok(())
}
