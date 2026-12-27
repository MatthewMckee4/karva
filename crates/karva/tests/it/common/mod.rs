#![allow(clippy::print_stderr)]
use std::collections::hash_map::DefaultHasher;
use std::fs::File;
use std::hash::{Hash, Hasher};
use std::io::{Read, Seek, Write};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::Instant;

use anyhow::Context;
use camino::{Utf8Path, Utf8PathBuf};
use directories::ProjectDirs;
use insta::Settings;
use insta::internals::SettingsBindDropGuard;
use karva_static::{EnvVars, ToolEnvVars};
use tempfile::TempDir;

/// Lazily initialized shared venv path for test reuse (within a single test process).
///
/// All tests use one venv: the karva and karva-worker binaries live there, and
/// each command we spawn sets `VIRTUAL_ENV` to point at it so karva can locate
/// the worker. No per-test `.venv` is created in the project temp dir, which
/// matters on Windows where copying a venv tree per test is expensive.
static SHARED_VENV: OnceLock<Utf8PathBuf> = OnceLock::new();

pub struct TestContext {
    _temp_dir: TempDir,
    project_dir_path: Utf8PathBuf,
    venv_path: Utf8PathBuf,
    _settings_scope: SettingsBindDropGuard,
}

impl TestContext {
    pub fn new() -> Self {
        let start = Instant::now();
        let cache_dir = get_test_cache_dir();

        std::fs::create_dir_all(&cache_dir).expect("Failed to create cache directory");

        let temp_dir =
            TempDir::new_in(&cache_dir).expect("Failed to create temp directory in cache");

        let project_path = Utf8PathBuf::from_path_buf(
            dunce::simplified(
                &temp_dir
                    .path()
                    .canonicalize()
                    .context("Failed to canonicalize project path")
                    .unwrap(),
            )
            .to_path_buf(),
        )
        .expect("Path is not valid UTF-8");

        let python_version =
            std::env::var(ToolEnvVars::PYTHON_VERSION).unwrap_or_else(|_| "3.15".to_string());

        let karva_wheel = karva_project::find_karva_wheel()
            .expect("Could not find karva wheel. Run `maturin build` before running tests.")
            .to_string();

        let venv_path =
            get_or_create_shared_venv(&cache_dir, &python_version, &karva_wheel).clone();

        let mut settings = Settings::clone_current();

        settings.add_filter(&tempdir_filter(&project_path), "<temp_dir>/");
        settings.add_filter(r#"\\(\w\w|\s|\.|")"#, "/$1");
        settings.add_filter(r"\x1b\[[0-9;]*m", "");
        settings.add_filter(r"\[\s*\d+\.\d+s\]", "[TIME]");
        settings.add_filter(r"(\s|\()(\d+m )?(\d+\.)?\d+(ms|s)", "$1[TIME]");
        settings.add_filter(
            r#"("(?:duration|elapsed)_seconds"\s*:\s*)\d+(?:\.\d+)?(?:[eE][+-]?\d+)?"#,
            r#"$1"[TIME]""#,
        );
        settings.add_filter(r#"(timestamp=")\d+(")"#, "$1[TIMESTAMP]$2");
        settings.add_filter(r"\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}", "[DATETIME]");
        settings.add_filter(
            r"run-\d+(-[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})?",
            "run-[TIMESTAMP]",
        );
        settings.add_filter(r"[-─]{30,}", "[LONG-LINE]");
        settings.add_filter(r"karva \d+\.\d+\.\d+[a-zA-Z0-9._-]*", "karva [VERSION]");
        settings.add_filter(r"karva\.exe", "karva");
        settings.add_filter(r"Random seed: \d+", "Random seed: [SEED]");
        // Review prompts leave a trailing space when piped input is not echoed.
        settings.add_filter(r"(?m)^> +$", ">");
        // asyncio numbers tasks per event loop, so the counter depends on how
        // much of the suite ran first and on the interpreter version.
        settings.add_filter(r"Task-\d+", "Task-[N]");
        settings.add_filter(
            r"Current thread 0x[0-9a-f]+(?: \[karva-worker\])?",
            "Current thread [THREAD]",
        );
        settings.add_filter(
            r"(?s)\nCurrent thread's C stack trace \(most recent call first\):.*?<truncated rest of calls>\n",
            "",
        );
        settings.add_filter(
            r#"File "[^"]+/shared-venv-[^/]+/bin/karva-worker""#,
            r#"File "<venv>/bin/karva-worker""#,
        );
        settings.add_filter(
            r"(?:File exists \(os error 17\)|Cannot create a file when that file already exists\. \(os error 183\))",
            "[FILE EXISTS]",
        );

        let settings_scope = settings.bind_to_scope();

        eprintln!("Time to set up test context: {:?}", start.elapsed());

        Self {
            project_dir_path: project_path,
            venv_path,
            _temp_dir: temp_dir,
            _settings_scope: settings_scope,
        }
    }

    pub fn root(&self) -> Utf8PathBuf {
        self.project_dir_path.clone()
    }

    pub fn with_files(
        files: impl IntoIterator<Item = (impl AsRef<Utf8Path>, impl AsRef<str>)>,
    ) -> Self {
        let case = Self::default();
        case.write_files(files);
        case
    }

    pub fn with_file(path: impl AsRef<Utf8Path>, content: impl AsRef<str>) -> Self {
        let case = Self::default();
        case.write_file(path, content);
        case
    }

    pub fn write_files(
        &self,
        files: impl IntoIterator<Item = (impl AsRef<Utf8Path>, impl AsRef<str>)>,
    ) {
        for (path, content) in files {
            self.write_file(path, content);
        }
    }

    pub fn write_file(&self, path: impl AsRef<Utf8Path>, content: impl AsRef<str>) {
        let path = path.as_ref();

        let path = self.project_dir_path.join(path);

        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("Failed to create directory `{parent}`"))
                .unwrap();
        }

        std::fs::write(
            &path,
            &*ruff_python_trivia::textwrap::dedent(content.as_ref()),
        )
        .with_context(|| format!("Failed to write file `{path}`"))
        .unwrap();
    }

    fn venv_binary(&self, binary: &str) -> Utf8PathBuf {
        self.venv_path
            .join(if cfg!(windows) { "Scripts" } else { "bin" })
            .join(if cfg!(windows) {
                format!("{binary}.exe")
            } else {
                binary.to_string()
            })
    }

    pub fn read_file(&self, path: impl AsRef<Utf8Path>) -> String {
        let full_path = self.project_dir_path.join(path.as_ref());
        std::fs::read_to_string(&full_path)
            .unwrap_or_else(|e| panic!("Failed to read file `{full_path}`: {e}"))
    }

    fn karva_command(&self) -> Command {
        let mut command = Command::new(self.venv_binary("karva"));
        command.env(EnvVars::VIRTUAL_ENV, self.venv_path.as_str());
        command
    }

    pub fn command(&self) -> Command {
        let mut command = self.karva_command();
        // Keep default scheduling deterministic for snapshots. Explicit worker
        // requests and tests of the host default can override this environment.
        command
            .arg("test")
            .env("KARVA_MAX_PARALLELISM", "1")
            .current_dir(self.root());
        command
    }

    /// Returns the base karva `Command` with its working directory set to `dir`.
    ///
    /// Useful when the test needs to invoke karva from a subdirectory of the
    /// project root (e.g., to test project-discovery boundary behaviour).
    pub fn karva_command_in(&self, dir: impl AsRef<Utf8Path>) -> Command {
        let mut command = self.karva_command();
        command.current_dir(dir.as_ref());
        command
    }

    pub fn command_no_parallel(&self) -> Command {
        let mut command = self.command();
        command.arg("--no-parallel");
        command
    }

    pub fn snapshot(&self, subcommand: &str) -> Command {
        let mut command = self.karva_command();
        command
            .arg("snapshot")
            .arg(subcommand)
            .current_dir(self.root());
        command
    }

    pub fn cache(&self, subcommand: &str) -> Command {
        let mut command = self.karva_command();
        command
            .arg("cache")
            .arg(subcommand)
            .current_dir(self.root());
        command
    }

    pub fn coverage(&self, subcommand: &str) -> Command {
        let mut command = self.karva_command();
        command
            .arg("coverage")
            .arg(subcommand)
            .current_dir(self.root());
        command
    }

    pub fn mutate(&self, subcommand: &str) -> Command {
        let mut command = self.karva_command();
        command
            .arg("mutate")
            .arg(subcommand)
            .current_dir(self.root());
        command
    }

    pub fn version(&self) -> Command {
        let mut command = self.karva_command();
        command.arg("version").current_dir(self.root());
        command
    }

    pub fn show_config(&self) -> Command {
        let mut command = self.karva_command();
        command.arg("show-config").current_dir(self.root());
        command
    }
}

impl Default for TestContext {
    fn default() -> Self {
        Self::new()
    }
}

pub fn tempdir_filter(path: &Utf8Path) -> String {
    format!(r"{}\\?/?", regex::escape(path.as_str()))
}

// Use user cache directory so we can use `uv` caching.
pub fn get_test_cache_dir() -> Utf8PathBuf {
    let proj_dirs = ProjectDirs::from("", "", "karva").expect("Failed to get project directories");
    let cache_dir = proj_dirs.cache_dir();
    let test_cache = cache_dir.join("test-cache");
    Utf8PathBuf::from_path_buf(test_cache).expect("Path is not valid UTF-8")
}

/// Returns a reference to the shared venv path, creating it if necessary.
///
/// The shared venv is stored in the cache directory and reused across all tests.
/// Uses file locking to coordinate venv creation across parallel test processes.
fn get_or_create_shared_venv(
    cache_dir: &Utf8Path,
    python_version: &str,
    karva_wheel_path: &str,
) -> &'static Utf8PathBuf {
    SHARED_VENV.get_or_init(|| {
        let start = Instant::now();

        let worktree_path = Utf8Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Utf8Path::parent)
            .expect("Karva crate must be nested under the worktree root");
        let worktree_identity = checkout_id(worktree_path).expect("Failed to identify checkout");
        let lock_path = cache_dir.join(format!(
            "shared-venv-{worktree_identity}-py{python_version}.lock"
        ));
        let mut lock_file = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(lock_path)
            .expect("Failed to open venv lock");
        lock_file.lock().expect("Failed to acquire venv lock");

        let run = std::env::var("NEXTEST_RUN_ID").ok();
        let wheel_identity = wheel_id(&mut lock_file, run.as_deref(), karva_wheel_path)
            .expect("Failed to identify Karva wheel");
        let venv_path = cache_dir.join(format!(
            "shared-venv-{worktree_identity}-py{python_version}-{wheel_identity}"
        ));

        // Check if the shared venv already exists and is valid (after acquiring lock)
        let venv_python = if cfg!(windows) {
            venv_path.join("Scripts").join("python.exe")
        } else {
            venv_path.join("bin").join("python")
        };

        if venv_python.exists() {
            eprintln!("Reusing shared venv at {venv_path}");
        } else {
            // Clean up any partial/stale shared venvs
            if venv_path.exists() {
                let _ = std::fs::remove_dir_all(&venv_path);
            }

            create_and_populate_venv(&venv_path, python_version, karva_wheel_path)
                .expect("Failed to create shared venv");

            eprintln!(
                "Created shared venv at {venv_path} in {:?}",
                start.elapsed()
            );
        }

        // Lock is automatically released when lock_file goes out of scope
        drop(lock_file);

        venv_path
    })
}

fn checkout_id(worktree_path: &Utf8Path) -> anyhow::Result<String> {
    let worktree_path = dunce::canonicalize(worktree_path.as_std_path())
        .with_context(|| format!("Failed to canonicalize worktree path `{worktree_path}`"))?;
    let mut worktree_hasher = DefaultHasher::new();
    worktree_path.hash(&mut worktree_hasher);
    Ok(format!("{:016x}", worktree_hasher.finish()))
}

/// Nextest launches a process per test against one immutable wheel. Keep the
/// last run's digest under the venv lock so only its first process reads the
/// whole wheel. Other runners and new runs always hash the contents again.
fn wheel_id(lock: &mut File, run: Option<&str>, karva_wheel_path: &str) -> anyhow::Result<String> {
    if let Some(run) = run {
        let mut cached = String::new();
        lock.rewind()?;
        lock.read_to_string(&mut cached)?;
        if let Some((id, digest)) = cached.split_once(' ')
            && id == run
            && digest.len() == 16
            && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Ok(digest.to_owned());
        }
    }
    let mut wheel_file = File::open(karva_wheel_path)
        .with_context(|| format!("Failed to open Karva wheel `{karva_wheel_path}`"))?;
    let mut wheel_hasher = DefaultHasher::new();
    let mut buffer = [0; 8 * 1024];
    loop {
        let count = wheel_file
            .read(&mut buffer)
            .with_context(|| format!("Failed to hash Karva wheel `{karva_wheel_path}`"))?;
        if count == 0 {
            break;
        }
        wheel_hasher.write(&buffer[..count]);
    }
    let wheel_identity = format!("{:016x}", wheel_hasher.finish());

    if let Some(run) = run {
        lock.rewind()?;
        lock.set_len(0)?;
        write!(lock, "{run} {wheel_identity}")?;
    }
    Ok(wheel_identity)
}

fn create_and_populate_venv(
    venv_path: &Utf8PathBuf,
    python_version: &str,
    karva_wheel_path: &str,
) -> anyhow::Result<()> {
    // 1. Create the venv with uv venv
    let status = Command::new("uv")
        .args(["venv", venv_path.as_str(), "--python", python_version])
        .stderr(Stdio::inherit()) // Show errors directly
        .status()
        .context("Failed to execute `uv venv`")?;

    if !status.success() {
        anyhow::bail!("`uv venv` failed with exit code {status}");
    }

    // 2. Install karva wheel + test dependencies from requirements.txt
    let requirements_path = Utf8Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("it")
        .join("requirements.txt");

    let status = Command::new("uv")
        .args([
            "pip",
            "install",
            "--python",
            venv_path.as_str(),
            karva_wheel_path,
            "-r",
            requirements_path.as_str(),
        ])
        .stderr(Stdio::inherit())
        .status()
        .context("Failed to install base packages into venv")?;

    if !status.success() {
        anyhow::bail!("Package installation failed with exit code {status}");
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{checkout_id, wheel_id};
    use camino::Utf8Path;
    use tempfile::tempdir;

    #[test]
    fn shared_venv_name_scopes_checkout_identity() {
        let directory = tempdir().expect("temporary directory");
        let first_path = directory.path().join("first");
        let second_path = directory.path().join("second");
        std::fs::create_dir_all(&first_path).expect("first worktree");
        std::fs::create_dir_all(&second_path).expect("second worktree");
        let first_path = Utf8Path::from_path(&first_path).expect("UTF-8 worktree path");
        let second_path = Utf8Path::from_path(&second_path).expect("UTF-8 worktree path");

        let first = checkout_id(first_path).expect("first venv name");
        let second = checkout_id(second_path).expect("second venv name");

        assert_ne!(first, second);
    }

    #[test]
    fn wheel_digest_is_reused_only_within_one_nextest_run() -> anyhow::Result<()> {
        let directory = tempdir()?;
        let path = directory.path().join("karva.whl");
        let wheel = path.to_str().expect("UTF-8 wheel path");
        let mut lock = tempfile::tempfile()?;
        std::fs::write(wheel, b"first")?;
        let first = wheel_id(&mut lock, Some("first"), wheel)?;
        std::fs::remove_file(wheel)?;
        assert_eq!(wheel_id(&mut lock, Some("first"), wheel)?, first);
        std::fs::write(wheel, b"other")?;
        let second = wheel_id(&mut lock, Some("second"), wheel)?;
        assert_ne!(first, second);
        std::fs::write(wheel, b"first")?;
        assert_eq!(wheel_id(&mut lock, None, wheel)?, first);
        Ok(())
    }
}
