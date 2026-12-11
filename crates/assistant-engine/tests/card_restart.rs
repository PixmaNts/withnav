#![cfg(all(unix, feature = "test-support", assistant_test_support))]

mod common;

use assistant_engine::test_support::crash_points::{
    card_seed, card_snapshot, proposal_seed, proposal_snapshot,
};
use std::path::Path;
use std::process::Command;

fn fixture(path: &Path, stage: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_assistant-crash-fixture"));
    command.arg(path).arg(stage);
    command
}

/// Run a stage to completion in a new process and return its printed outcome.
fn run(path: &Path, stage: &str) -> String {
    let output = fixture(path, stage).output().unwrap();
    assert!(output.status.success(), "{stage}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    stdout
        .lines()
        .find_map(|line| line.strip_prefix("OUTCOME "))
        .unwrap_or_else(|| panic!("{stage}: {stdout}"))
        .to_owned()
}

fn state(path: &Path) -> (String, Option<String>, Option<String>, bool) {
    card_snapshot(path)
}

fn approved_on_web(applied: bool) -> (String, Option<String>, Option<String>, bool) {
    (
        "approved".into(),
        Some("pay".into()),
        Some("web".into()),
        applied,
    )
}

/// A card is answered and applied at most once, whichever process dies where.
#[test]
fn card_single_answer_after_restart() {
    let dir = tempfile::tempdir().unwrap();

    // Killed inside the answering transaction: nothing is recorded, and after the restart the
    // same answer is accepted, once.
    let path = dir.path().join("before.db");
    card_seed(&path);
    common::process::kill_at_marker(
        &mut fixture(&path, "card-answer-web-before"),
        "CARD_BEFORE_COMMIT",
    );
    assert_eq!(state(&path), ("pending".into(), None, None, false));
    assert_eq!(run(&path, "card-answer-web"), "Accepted(Approved)");
    assert_eq!(state(&path), approved_on_web(false));

    // Killed right after the answer committed: the answer survives the restart, and a later
    // answer from either surface is told the card was already answered on the web.
    let path = dir.path().join("after.db");
    card_seed(&path);
    common::process::kill_at_marker(
        &mut fixture(&path, "card-answer-web-after"),
        "CARD_AFTER_COMMIT",
    );
    assert_eq!(state(&path), approved_on_web(false));
    let already = "AlreadyAnswered { state: Approved, answer: Some(\"pay\"), surface: Some(Web) }";
    assert_eq!(run(&path, "card-answer-telegram"), already);
    assert_eq!(run(&path, "card-answer-web"), already);
    assert_eq!(state(&path), approved_on_web(false));

    // Application: killed before its commit, it is claimed after the restart; killed after its
    // commit, it is never claimed again. (Production claims inside the applying transaction; this
    // proves only that the claim itself is once-only across processes.)
    common::process::kill_at_marker(
        &mut fixture(&path, "card-apply-before"),
        "CARD_BEFORE_COMMIT",
    );
    assert_eq!(state(&path), approved_on_web(false));
    common::process::kill_at_marker(&mut fixture(&path, "card-apply-after"), "CARD_AFTER_COMMIT");
    assert_eq!(state(&path), approved_on_web(true));
    assert_eq!(run(&path, "card-apply"), "false");
    assert_eq!(state(&path), approved_on_web(true));

    // Withdrawn for a cancelled run, then the process dies: no answer is taken afterwards.
    let path = dir.path().join("withdrawn.db");
    card_seed(&path);
    common::process::kill_at_marker(
        &mut fixture(&path, "card-withdraw-after"),
        "CARD_AFTER_COMMIT",
    );
    assert_eq!(
        run(&path, "card-answer-web"),
        "Withdrawn { replaced_by: None }"
    );
    assert_eq!(state(&path), ("withdrawn".into(), None, None, false));

    // Past its deadline across a restart: the late answer expires the card, and nothing else
    // is taken.
    let path = dir.path().join("expired.db");
    card_seed(&path);
    assert_eq!(run(&path, "card-answer-web-late"), "Expired");
    assert_eq!(run(&path, "card-answer-telegram"), "Expired");
    assert_eq!(state(&path), ("expired".into(), None, None, false));
    assert_eq!(run(&path, "card-apply"), "false");
}

/// A workflow proposal's approval and activation commit together, whichever process dies where.
#[test]
fn proposal_activates_once_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let approved = "Card(Accepted(Approved))";

    // Killed inside the activating transaction: neither the answer nor the workflow is kept, and
    // the replayed approval activates it once.
    let path = dir.path().join("before.db");
    proposal_seed(&path);
    common::process::kill_at_marker(
        &mut fixture(&path, "proposal-approve-before"),
        "CARD_BEFORE_COMMIT",
    );
    assert_eq!(proposal_snapshot(&path), ("pending".into(), false, 0, 0));
    assert_eq!(run(&path, "proposal-approve"), approved);
    assert_eq!(proposal_snapshot(&path), ("approved".into(), true, 1, 1));

    // Killed right after the commit: the activation survives, and a replay applies nothing.
    let path = dir.path().join("after.db");
    proposal_seed(&path);
    common::process::kill_at_marker(
        &mut fixture(&path, "proposal-approve-after"),
        "CARD_AFTER_COMMIT",
    );
    assert_eq!(proposal_snapshot(&path), ("approved".into(), true, 1, 1));
    assert!(run(&path, "proposal-approve").starts_with("Card(AlreadyAnswered"));
    assert_eq!(proposal_snapshot(&path), ("approved".into(), true, 1, 1));
}
