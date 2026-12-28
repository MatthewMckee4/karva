//! Static coverage opportunities of source files, independent of any interpreter.
//!
//! Workers analyze only the sources they executed. The controller analyzes the
//! remaining files once per run, so files no test imported still appear in
//! reports at 0% without every worker parsing the whole source tree.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};

use fs_err as fs;
use karva_coverage::data::{BranchEntry, FileEntry};

use crate::branches::{CoveragePartials, branch_analysis_with_exclusions};
use crate::executable::{CoverageExclusions, SourceLines, executable_lines_with_exclusions};
use crate::tracer::{PATH_EXCLUDES, is_python_source};

/// Settings that determine which lines and branches of a source can execute.
pub struct SourceAnalysis<'a> {
    /// Whether to discover possible branch arcs in addition to lines.
    pub branches: bool,

    pub exclusions: &'a CoverageExclusions,

    pub partials: &'a CoveragePartials,

    /// Whether the measuring interpreter defers annotations (Python 3.14 and
    /// later), which then produce no line events.
    pub deferred_annotations: bool,
}

impl SourceAnalysis<'_> {
    /// Analyzes every source under `roots` that `is_measured` does not claim.
    ///
    /// Fails on the first unreadable source, because omitting it would
    /// overstate total coverage.
    pub fn unexecuted_sources(
        &self,
        roots: &[PathBuf],
        is_measured: impl Fn(&Path) -> bool,
    ) -> io::Result<BTreeMap<String, FileEntry>> {
        let mut files = BTreeMap::new();
        for path in walk_source_files(roots) {
            // Errors show ordinary paths wherever Windows can still open them.
            let path = dunce::simplified(&path);
            if is_measured(path) {
                continue;
            }
            if let Some((file, _)) = self.analyze(path)? {
                files.insert(path.to_string_lossy().into_owned(), file);
            }
        }
        Ok(files)
    }

    /// Returns the unobserved coverage of `path` and its continuation lines, each
    /// mapped to the first line of its statement, or `None` without executable lines.
    pub(super) fn analyze(
        &self,
        path: &Path,
    ) -> io::Result<Option<(FileEntry, HashMap<u32, u32>)>> {
        let SourceLines {
            executable,
            excluded,
            continuations,
        } = executable_lines_with_exclusions(path, self.exclusions, self.deferred_annotations)?;
        if executable.is_empty() {
            return Ok(None);
        }

        let branches = if self.branches {
            let (possible, partial) = branch_analysis_with_exclusions(
                path,
                self.exclusions,
                self.partials,
                self.deferred_annotations,
            )?;
            Some(BranchEntry {
                possible: possible.into_iter().collect(),
                executed: Vec::new(),
                partial: partial.into_iter().collect(),
                contexts: Vec::new(),
            })
        } else {
            None
        };

        let file = FileEntry {
            executable: sorted(executable),
            excluded: sorted(excluded),
            executed: Vec::new(),
            contexts: BTreeMap::new(),
            branches,
        };
        Ok(Some((file, continuations)))
    }
}

fn sorted(lines: HashSet<u32>) -> Vec<u32> {
    let mut lines: Vec<_> = lines.into_iter().collect();
    lines.sort_unstable();
    lines
}

/// Collects `.py` files under `roots`.
///
/// Skips directories matching [`PATH_EXCLUDES`] and never follows symlinks
/// (avoids descending into a symlinked `.venv`).
fn walk_source_files(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    for root in roots {
        let metadata = match fs::symlink_metadata(root) {
            Ok(metadata) => metadata,
            Err(err) => {
                tracing::warn!(
                    path = %root.display(),
                    "failed to inspect coverage source root: {err}"
                );
                continue;
            }
        };
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_file() {
            if is_python_source(root) && seen.insert(root.clone()) {
                out.push(root.clone());
            }
        } else if metadata.is_dir() {
            walk_dir(root, &mut out, &mut seen);
        }
    }
    out
}

fn walk_dir(dir: &Path, out: &mut Vec<PathBuf>, seen: &mut HashSet<PathBuf>) {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) => {
            tracing::warn!(
                path = %dir.display(),
                "failed to read coverage source directory: {err}"
            );
            return;
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(err) => {
                tracing::warn!(
                    path = %dir.display(),
                    "failed to read coverage source directory entry: {err}"
                );
                continue;
            }
        };
        let file_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(err) => {
                tracing::warn!(
                    path = %entry.path().display(),
                    "failed to inspect coverage source path: {err}"
                );
                continue;
            }
        };
        if file_type.is_symlink() {
            continue;
        }
        let path = entry.path();
        if file_type.is_dir() {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if PATH_EXCLUDES.contains(&name) {
                continue;
            }
            walk_dir(&path, out, seen);
        } else if file_type.is_file() && is_python_source(&path) && seen.insert(path.clone()) {
            out.push(path);
        }
    }
}
