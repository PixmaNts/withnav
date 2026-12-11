//! Controlled process stop points for test fixtures, not production hooks.

use std::io::{self, Write};
use std::path::Path;

/// Run a child to a named marker, then kill and reap it. On Unix require SIGKILL.
pub fn kill_at_marker(command: &mut std::process::Command, expected: &str) {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    use std::sync::mpsc;
    use std::time::Duration;

    struct ChildGuard(std::process::Child);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let mut child = ChildGuard(
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("spawn fixture"),
    );
    let stdout = child.0.stdout.take().expect("fixture stdout");
    let (tx, rx) = mpsc::channel();
    let expected_marker = expected.to_owned();
    let reader = std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            match line {
                Ok(line) if line.contains(&expected_marker) => {
                    let _ = tx.send(expected_marker);
                    return;
                }
                Ok(_) => {}
                Err(error) => {
                    let _ = tx.send(format!("read error: {error}"));
                    return;
                }
            }
        }
    });
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(10))
            .expect("child did not reach stop point"),
        expected
    );
    child.0.kill().expect("kill fixture");
    let status = child.0.wait().expect("reap fixture");
    assert!(!status.success());
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(status.signal(), Some(9));
    }
    reader.join().expect("join output reader");
}

/// A child reports a boundary and waits for the parent to kill it.
pub fn park(marker: &str) -> io::Result<()> {
    println!("{marker}");
    io::stdout().flush()?;
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    Err(io::Error::other(
        "park released without process termination",
    ))
}

/// Initialize the isolated real-schema checkpoint fixture.
pub fn seed(path: &Path) {
    crate::store::crash_fixture::seed(path);
}

/// Read state after reopening the same database.
pub fn snapshot(path: &Path) -> (String, i64, i64, Vec<String>) {
    crate::store::crash_fixture::snapshot(path)
}

/// Child fixture: run worker checkpoints to a stop point, or resume to completion.
pub fn checkpoint_child(path: &Path, stage: &str, boundary: usize) {
    crate::store::crash_fixture::child(path, stage, boundary);
}

/// Reopen and read the committed node results in iteration order.
pub fn results(path: &Path) -> Vec<(String, i64, String)> {
    crate::store::crash_fixture::results(path)
}

/// Read the run, effect and incident state after recovery.
pub fn recovery_snapshot(path: &Path) -> (String, String, i64) {
    crate::store::crash_fixture::recovery_snapshot(path)
}

/// Run the headless journey fixture in a separate process.
pub fn m1_child(path: &Path, stage: &str, boundary: usize) {
    crate::store::m1_fixture::child(path, stage, boundary);
}

/// Create the unregistered test schema and minimal fixture configuration.
pub fn m1_seed(path: &Path) {
    crate::store::m1_fixture::seed(path);
}

/// Observe event, run, effect and incident counts after reopening.
pub fn m1_snapshot(path: &Path) -> (i64, String, String, i64, String) {
    crate::store::m1_fixture::snapshot(path)
}

/// Count run, effect, node-result and live-claim rows.
pub fn m1_counts(path: &Path) -> (i64, i64, i64, i64) {
    crate::store::m1_fixture::counts(path)
}

/// Create the card schema and one pending card in a fresh database.
pub fn card_seed(path: &Path) {
    crate::store::card_fixture::seed_card(path);
}

/// Run one card stage (answer or apply) in a separate process.
pub fn card_child(path: &Path, stage: &str) {
    crate::store::card_fixture::child(path, stage);
}

/// Read the card's state, answer, surface and application after reopening.
pub fn card_snapshot(path: &Path) -> (String, Option<String>, Option<String>, bool) {
    crate::store::card_fixture::snapshot(path)
}

/// Create a migrated engine.db with one pending workflow proposal, card `card`.
pub fn proposal_seed(path: &Path) {
    crate::store::card_fixture::seed_proposal(path);
}

/// Approve the proposal in a separate process.
pub fn proposal_child(path: &Path, stage: &str) {
    crate::store::card_fixture::proposal_child(path, stage);
}

/// The proposal card's state and application, and the workflow and subscription counts.
pub fn proposal_snapshot(path: &Path) -> (String, bool, i64, i64) {
    crate::store::card_fixture::proposal_snapshot(path)
}

/// Seed a demo home in a separate process. `demo-park` and `demo-park-first` park just before
/// the second or the first claimed demonstration run is finished; `demo-resume-early` seeds
/// again 30 seconds later, while a parked run's one-minute claim still holds, and
/// `demo-resume` two minutes later, after it expired.
pub fn demo_child(path: &Path, stage: &str) {
    use std::time::{Duration, UNIX_EPOCH};
    let morning = UNIX_EPOCH + Duration::from_secs(1_796_806_800);
    let (now, park_on) = match stage {
        "demo-park" => (morning, Some(crate::demo::workflows::WORKFLOWS[1])),
        "demo-park-first" => (morning, Some(crate::demo::workflows::WORKFLOWS[0])),
        "demo-resume-early" => (morning + Duration::from_secs(30), None),
        "demo-resume" => (morning + Duration::from_secs(120), None),
        other => panic!("unknown demo stage {other}"),
    };
    let hook = move |run_id: &str| {
        if park_on.is_some_and(|workflow| run_id.ends_with(workflow)) {
            park("DEMO_BEFORE_FINISH").unwrap();
        }
        true
    };
    let report = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(crate::demo::seed_with(path, now, Some(&hook)))
        .unwrap();
    println!("runs_finished={}", report.runs_finished);
}

pub use crate::store::demo::RunRow;

/// The demonstration runs with their node results and outputs, after reopening the file.
pub fn demo_runs(path: &Path) -> Vec<RunRow> {
    crate::store::demo::runs(path)
}
