#![cfg(all(unix, feature = "test-support", assistant_test_support))]
//! One demonstration event runs both demonstration workflows, and a seeding killed before one
//! run finishes neither blocks its sibling nor runs a step twice when seeding resumes.

mod common;
use assistant_engine::demo;
use assistant_engine::test_support::crash_points::demo_runs;
use std::process::Command;

fn seeded_home() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    std::fs::write(demo::marker(&path), "demo\n").unwrap();
    (dir, path)
}

fn child(path: &std::path::Path, stage: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_assistant-crash-fixture"));
    command.arg(path).arg(stage);
    command
}

#[test]
fn a_run_killed_before_it_finishes_leaves_its_sibling_finished_and_resumes_without_a_second_step() {
    let (_dir, path) = seeded_home();
    common::process::kill_at_marker(&mut child(&path, "demo-park"), "DEMO_BEFORE_FINISH");
    let [first, second] = <[_; 2]>::try_from(demo_runs(&path)).unwrap();
    assert_eq!(first.workflow_id, demo::workflows::WORKFLOWS[0]);
    assert_eq!(first.state, "succeeded");
    assert_eq!(first.failure_streak, 0);
    assert!(!first.claimed);
    assert_eq!(first.outputs.len(), 1);
    // The parked run committed its step and output, and still holds its claim.
    assert_eq!(second.workflow_id, demo::workflows::WORKFLOWS[1]);
    assert_eq!(second.state, "running");
    assert!(second.claimed);
    assert_eq!(second.failure_streak, 0);
    assert_eq!(second.node_results.len(), 1);
    assert_eq!(second.outputs.len(), 1);
    assert_eq!(first.event_admission_id, second.event_admission_id);

    let output = child(&path, "demo-resume").output().unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "runs_finished=1\n"
    );
    let runs = demo_runs(&path);
    assert_eq!(runs.len(), 2);
    for run in &runs {
        assert_eq!(run.state, "succeeded", "{}", run.run_id);
        assert_eq!(run.failure_streak, 0);
        assert!(!run.claimed);
        assert_eq!(run.node_results.len(), 1, "{}", run.run_id);
        assert_eq!(run.outputs.len(), 1, "{}", run.run_id);
    }
    assert_eq!(runs[0], first);
    assert_eq!(runs[1].node_results, second.node_results);
    assert_eq!(runs[1].outputs, second.outputs);
}

#[test]
fn the_first_run_killed_before_it_finishes_does_not_hold_back_its_sibling() {
    let (_dir, path) = seeded_home();
    common::process::kill_at_marker(&mut child(&path, "demo-park-first"), "DEMO_BEFORE_FINISH");
    let [first, second] = <[_; 2]>::try_from(demo_runs(&path)).unwrap();
    assert_eq!(first.workflow_id, demo::workflows::WORKFLOWS[0]);
    assert_eq!((first.state.as_str(), first.claimed), ("running", true));
    assert_eq!(first.node_results.len(), 1);
    assert_eq!(first.outputs.len(), 1);
    assert_eq!(second.workflow_id, demo::workflows::WORKFLOWS[1]);
    assert_eq!((second.state.as_str(), second.claimed), ("queued", false));
    assert!(second.node_results.is_empty() && second.outputs.is_empty());

    // While the first run's claim holds, seeding again runs the sibling and leaves it alone.
    let early = child(&path, "demo-resume-early").output().unwrap();
    assert!(early.status.success());
    assert_eq!(
        String::from_utf8(early.stdout).unwrap(),
        "runs_finished=1\n"
    );
    let [held, sibling] = <[_; 2]>::try_from(demo_runs(&path)).unwrap();
    assert_eq!(held, first);
    assert_eq!(sibling.state, "succeeded");
    assert_eq!(sibling.failure_streak, 0);
    assert!(!sibling.claimed);
    assert_eq!((sibling.node_results.len(), sibling.outputs.len()), (1, 1));
    assert_eq!(held.failure_streak, 0);

    // Once the claim expired, the first run is reclaimed and finishes without a second step.
    let late = child(&path, "demo-resume").output().unwrap();
    assert!(late.status.success());
    assert_eq!(String::from_utf8(late.stdout).unwrap(), "runs_finished=1\n");
    let [finished, unchanged] = <[_; 2]>::try_from(demo_runs(&path)).unwrap();
    assert_eq!(finished.state, "succeeded");
    assert!(!finished.claimed);
    assert_eq!(finished.node_results, first.node_results);
    assert_eq!(finished.outputs, first.outputs);
    assert_eq!(unchanged, sibling);
}
