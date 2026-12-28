//! Single writer for inline snapshots updated by a run.
//!
//! Workers executing tests from one file cannot rewrite it independently
//! without losing each other's edits. They send located replacements instead,
//! and the controller applies them together once no worker is running.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use camino::Utf8Path;
use fs_err as fs;
use karva_python_semantic::TestCacheKey;
use karva_snapshot::inline::{InlineUpdate, apply_inline_updates};
use karva_snapshot::storage::write_file_atomically;

/// Updates received so far, in arrival order.
#[derive(Default)]
pub(super) struct InlineUpdates {
    received: Vec<ReceivedUpdate>,
}

/// Outcome of writing one run's inline snapshots.
pub(super) struct AppliedInlineUpdates {
    /// Contents written to each changed file, keyed by canonical path.
    pub(super) written: HashMap<PathBuf, String>,

    /// Descriptions of updates that were left unwritten.
    pub(super) problems: Vec<String>,
}

/// One update and the execution that produced it.
struct ReceivedUpdate {
    cache_key: TestCacheKey,

    /// Worker generation, then attempt. Replacement workers have higher ids,
    /// so the greatest value is always a case's latest execution.
    execution: (usize, u32),

    update: InlineUpdate,
}

impl InlineUpdates {
    pub(super) fn push(
        &mut self,
        cache_key: TestCacheKey,
        worker_id: usize,
        attempt: u32,
        update: InlineUpdate,
    ) {
        self.received.push(ReceivedUpdate {
            cache_key,
            execution: (worker_id, attempt),
            update,
        });
    }

    /// Rewrites every updated file once and describes each update left unwritten.
    ///
    /// Paths in messages are shown relative to `cwd`.
    pub(super) fn apply(self, cwd: &Utf8Path) -> AppliedInlineUpdates {
        let mut written = HashMap::new();
        let mut problems = Vec::new();
        // Different import paths can name one file through symbolic links.
        let mut files: BTreeMap<PathBuf, Vec<ReceivedUpdate>> = BTreeMap::new();
        for received in self.received {
            let source_path = received.update.source_path.as_std_path();
            let file = fs::canonicalize(source_path).unwrap_or_else(|_| source_path.to_path_buf());
            files.entry(file).or_default().push(received);
        }

        for (file, updates) in files {
            let Some(first) = updates.first() else {
                continue;
            };
            let source_path = &first.update.source_path;
            let display_path = source_path.strip_prefix(cwd).unwrap_or(source_path);
            match apply_to_file(&file, display_path, &updates, &mut problems) {
                Ok(Some(contents)) => {
                    written.insert(file, contents);
                }
                Ok(None) => {}
                Err(error) => problems.push(format!(
                    "failed to update inline snapshots in `{display_path}`: {error:#}"
                )),
            }
        }
        AppliedInlineUpdates { written, problems }
    }
}

/// Writes one file's updates, or fails without changing it.
///
/// Returns the new contents, or `None` when the file was already up to date.
///
/// Call sites with contradictory values are left alone and added to `problems`.
fn apply_to_file(
    file: &Path,
    display_path: &Utf8Path,
    updates: &[ReceivedUpdate],
    problems: &mut Vec<String>,
) -> Result<Option<String>> {
    let file = Utf8Path::from_path(file).context("path is not valid UTF-8")?;
    let source = fs::read_to_string(file)?;
    if updates
        .iter()
        .any(|received| !received.update.matches_source(&source))
    {
        bail!("the file changed while tests were running; run `--snapshot-update` again");
    }

    let mut call_sites: BTreeMap<usize, Vec<&ReceivedUpdate>> = BTreeMap::new();
    for received in updates {
        call_sites
            .entry(received.update.position())
            .or_default()
            .push(received);
    }

    let mut accepted = Vec::with_capacity(call_sites.len());
    for received in call_sites.into_values() {
        let current = latest_executions(&received);
        let Some((first, rest)) = current.split_first() else {
            continue;
        };
        if rest.iter().all(|update| update.same_value(first)) {
            accepted.push(*first);
        } else {
            problems.push(format!(
                "inline snapshot at `{display_path}:{}` was not updated because it received \
                 different values in one run; use a separate assertion for each value, or a \
                 snapshot file",
                first.line
            ));
        }
    }

    let updated = apply_inline_updates(&source, accepted);
    if updated == source {
        return Ok(None);
    }
    write_file_atomically(file, updated.as_bytes())?;
    Ok(Some(updated))
}

/// Drops values from attempts that were retried, keeping each case's latest execution.
fn latest_executions<'a>(received: &[&'a ReceivedUpdate]) -> Vec<&'a InlineUpdate> {
    let mut latest: HashMap<&TestCacheKey, (usize, u32)> = HashMap::new();
    for item in received {
        let execution = latest.entry(&item.cache_key).or_insert(item.execution);
        *execution = item.execution.max(*execution);
    }
    received
        .iter()
        .filter(|item| latest.get(&item.cache_key) == Some(&item.execution))
        .map(|item| &item.update)
        .collect()
}
