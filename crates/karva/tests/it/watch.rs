#![cfg(unix)]

use std::io::{BufRead, BufReader};
use std::process::{Child, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use camino::Utf8Path;

use crate::common::TestContext;

/// Fails a hung session; passing tests never wait this long.
const DEADLINE: Duration = Duration::from_secs(60);

/// A running `karva test --watch` process, stopped when dropped.
struct WatchSession {
    child: Child,
    lines: Receiver<String>,
}

impl WatchSession {
    fn start(context: &TestContext, args: &[&str]) -> Self {
        let mut child = context
            .command_no_parallel()
            .arg("--watch")
            .args(args)
            .stdout(Stdio::piped())
            .spawn()
            .expect("start watch mode");
        let stdout = child.stdout.take().expect("piped watch output");
        let (sender, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        Self { child, lines }
    }

    /// Returns the output of the next run, up to the message that watching resumed.
    fn next_run(&self) -> String {
        let deadline = Instant::now() + DEADLINE;
        let mut output = String::new();
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let line = self
                .lines
                .recv_timeout(remaining)
                .unwrap_or_else(|error| panic!("no finished run ({error}); output:\n{output}"));
            if line.starts_with("Watching for file changes") {
                return output;
            }
            output.push_str(&line);
            output.push('\n');
        }
    }
}

impl Drop for WatchSession {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Lists the files a rerun reported as changed; empty for the first run.
fn changed_files(run: &str) -> Vec<&str> {
    run.lines()
        .skip_while(|line| !line.ends_with("File changes detected:"))
        .skip(1)
        .take_while(|line| !line.is_empty())
        .map(str::trim)
        .collect()
}

fn wait_for_file(path: &Utf8Path) {
    let deadline = Instant::now() + DEADLINE;
    while !path.exists() {
        assert!(Instant::now() < deadline, "`{path}` was never created");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn file_saved_during_the_first_run_causes_a_rerun() {
    let context = TestContext::with_files([
        (
            "test_blocking.py",
            r#"
from pathlib import Path
import time

def test_blocking():
    Path("started").touch()
    while not Path("release").exists():
        time.sleep(0.005)
"#,
        ),
        ("test_edited.py", "def test_edited(): pass\n"),
    ]);
    let session = WatchSession::start(&context, &[]);

    wait_for_file(&context.root().join("started"));
    context.write_file("test_edited.py", "def test_edited(): assert False\n");
    context.write_file("release", "");

    let first = session.next_run();
    assert!(first.contains("2 passed"), "{first}");
    let rerun = session.next_run();
    assert_eq!(changed_files(&rerun), ["test_edited.py"], "{rerun}");
    assert!(rerun.contains("1 passed, 1 failed"), "{rerun}");
}

/// A rerun nobody asked for would come before, or list more than, the next save.
#[test]
fn only_saved_files_cause_reruns() {
    let context = TestContext::with_files([
        ("test_one.py", "def test_one(): pass\n"),
        ("test_two.py", "def test_two(): pass\n"),
    ]);
    let session = WatchSession::start(&context, &[]);
    let first = session.next_run();
    assert!(changed_files(&first).is_empty(), "{first}");

    for name in ["test_one", "test_two", "test_one"] {
        let file = format!("{name}.py");
        context.write_file(&file, format!("def {name}(): pass  # saved\n"));

        let rerun = session.next_run();
        assert_eq!(changed_files(&rerun), [file.as_str()], "{rerun}");
        assert!(rerun.contains("2 passed"), "{rerun}");
    }
}

#[test]
fn inline_snapshots_written_by_karva_do_not_cause_a_rerun() {
    let context = TestContext::with_files([
        (
            "test_inline.py",
            r#"
import karva

def test_inline():
    karva.assert_snapshot("value", inline="")
"#,
        ),
        ("test_other.py", "def test_other(): pass\n"),
    ]);
    let session = WatchSession::start(&context, &["--snapshot-update"]);
    session.next_run();
    let updated = context.read_file("test_inline.py");
    assert!(updated.contains(r#"inline="value""#), "{updated}");

    context.write_file("test_other.py", "def test_other(): pass  # saved\n");
    let rerun = session.next_run();
    assert_eq!(changed_files(&rerun), ["test_other.py"], "{rerun}");

    context.write_file("test_inline.py", format!("{updated}# saved\n"));
    let rerun = session.next_run();
    assert_eq!(changed_files(&rerun), ["test_inline.py"], "{rerun}");
}
