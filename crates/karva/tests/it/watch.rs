#![cfg(unix)]

use std::io::{BufRead, BufReader};
use std::process::Stdio;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use crate::common::TestContext;

#[test]
fn test_watch_runs_and_can_be_killed() -> anyhow::Result<()> {
    let context = TestContext::with_file("test.py", "def test_1(): pass");
    let mut child = context
        .command()
        .args(["--watch", "--no-parallel"])
        .stdout(Stdio::piped())
        .spawn()?;
    let stdout = child.stdout.take().expect("piped watch output");
    let (sender, receiver) = mpsc::channel();
    let reader = thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if line.contains("PASS") && line.contains("test::test_1") {
                let _ = sender.send(());
                break;
            }
        }
    });

    // Keep the old five-second wait as a deadline for the first result.
    let result = receiver.recv_timeout(Duration::from_secs(5));
    child.kill()?;
    child.wait()?;
    reader.join().expect("watch output reader");
    result.expect("expected a passing test::test_1 from watch mode");
    Ok(())
}
