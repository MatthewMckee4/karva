use camino::Utf8PathBuf;
use clap::Args;

#[derive(Debug, Args)]
/// Inspect a test suite for unsupported pytest features without running it.
pub struct CheckCommand {
    /// Check compatibility with pytest conventions.
    #[arg(long)]
    pub pytest: bool,

    /// Files or directories to inspect. Defaults to the current directory.
    pub paths: Vec<Utf8PathBuf>,
}
