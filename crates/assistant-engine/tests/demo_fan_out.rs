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
