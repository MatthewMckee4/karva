use std::path::PathBuf;

use clap::Parser;

#[derive(Debug, Parser)]
/// Parsed arguments for `karva migrate`.
pub struct MigrateCommand {
    /// Show a unified diff without changing files. This is the default mode.
    #[arg(long, conflicts_with = "fix")]
    pub diff: bool,

    /// Apply only transformations that are fully understood and safe.
    #[arg(long, conflicts_with = "diff")]
    pub fix: bool,

    /// Python files to inspect. Directories are intentionally rejected in this first version.
    #[arg(value_name = "PATH", required = true)]
    pub paths: Vec<PathBuf>,
}
