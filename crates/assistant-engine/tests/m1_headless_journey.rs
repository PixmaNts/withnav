#![cfg(all(unix, feature = "test-support", assistant_test_support))]

mod common;
use assistant_engine::test_support::crash_points::{m1_counts, m1_seed, m1_snapshot};
use std::process::Command;

fn run(path: &std::path::Path, stage: &str) {
    assert!(
        Command::new(env!("CARGO_BIN_EXE_assistant-crash-fixture"))
            .arg(path)
            .arg(stage)
            .status()
            .unwrap()
            .success()
    );
}

#[test]
fn admitted_workflow_finishes_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("journey.db");
    m1_seed(&path);
    run(&path, "m1-run");
    assert_eq!(
        m1_snapshot(&path),
        (1, "succeeded".into(), "sent".into(), 0, "done".into())
    );
    assert_eq!(m1_counts(&path), (1, 1, 1, 0));
    assert_eq!(
        std::fs::read_to_string(path.with_extension("deliveries"))
            .unwrap()
            .lines()
            .count(),
        1
    );
}

#[test]
fn journey_recovers_at_each_transaction_boundary() {
    for boundary in 0..5 {
        for stage in ["m1-before", "m1-after"] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("journey.db");
            m1_seed(&path);
            let mut child = Command::new(env!("CARGO_BIN_EXE_assistant-crash-fixture"));
            child.arg(&path).arg(stage).arg(boundary.to_string());
            common::process::kill_at_marker(
                &mut child,
                if stage == "m1-before" {
                    "M1_BEFORE_COMMIT"
                } else {
                    "M1_AFTER_COMMIT"
                },
            );
            let before = stage == "m1-before";
            let expected_before = match (boundary, before) {
                (0, true) => (0, "absent", "absent", 0, ""),
                (0, false) | (1, true) => (
                    1,
                    "queued",
                    "absent",
                    0,
                    if boundary == 0 { "" } else { "effect" },
                ),
                (1, false) | (2, true) => (1, "running", "absent", 0, "effect"),
                (2, false) | (3, true) => (1, "running", "dispatching", 0, "effect"),
                (3, false) | (4, true) => (1, "running", "sent", 0, "done"),
                (4, false) => (1, "succeeded", "sent", 0, "done"),
                _ => unreachable!(),
            };
            let killed = m1_snapshot(&path);
            assert_eq!(
                (
                    killed.0,
                    killed.1.as_str(),
                    killed.2.as_str(),
                    killed.3,
                    killed.4.as_str()
                ),
                expected_before,
                "after kill {stage} {boundary}"
            );
            run(&path, "m1-resume");
            let snapshot = m1_snapshot(&path);
            let stopped =
                (stage == "m1-after" && boundary == 2) || (stage == "m1-before" && boundary == 3);
            let expected = if stopped {
                (1, "stopped", "unknown", 1, "effect")
            } else {
                (1, "succeeded", "sent", 0, "done")
            };
            assert_eq!(
                (
                    snapshot.0,
                    snapshot.1.as_str(),
                    snapshot.2.as_str(),
                    snapshot.3,
                    snapshot.4.as_str()
                ),
                expected,
                "{stage} {boundary}"
            );
            assert_eq!(
                m1_counts(&path),
                if stopped { (1, 1, 0, 0) } else { (1, 1, 1, 0) }
            );
            let deliveries = std::fs::read_to_string(path.with_extension("deliveries"))
                .unwrap_or_default()
                .lines()
                .count();
            assert_eq!(
                deliveries,
                usize::from(!(stage == "m1-after" && boundary == 2)),
                "{stage} {boundary}"
            );
            run(&path, "m1-resume");
            assert_eq!(m1_snapshot(&path), snapshot);
            assert_eq!(
                m1_counts(&path),
                if stopped { (1, 1, 0, 0) } else { (1, 1, 1, 0) }
            );
            assert_eq!(
                std::fs::read_to_string(path.with_extension("deliveries"))
                    .unwrap_or_default()
                    .lines()
                    .count(),
                deliveries
            );
        }
    }
}

#[test]
fn entry_and_incident_transactions_survive_process_stop() {
    for stage in ["m1-before", "m1-after"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("entry.db");
        m1_seed(&path);
        let mut child = Command::new(env!("CARGO_BIN_EXE_assistant-crash-fixture"));
        child.arg(&path).arg(stage).arg("5");
        common::process::kill_at_marker(
            &mut child,
            if stage == "m1-before" {
                "M1_BEFORE_COMMIT"
            } else {
                "M1_AFTER_COMMIT"
            },
        );
        assert_eq!(
            m1_snapshot(&path).4,
            if stage == "m1-before" { "" } else { "effect" }
        );
        run(&path, "m1-resume");
        assert_eq!(m1_snapshot(&path).1, "succeeded");

        let path = dir.path().join("incident.db");
        m1_seed(&path);
        let mut initial = Command::new(env!("CARGO_BIN_EXE_assistant-crash-fixture"));
        initial.arg(&path).arg("m1-after").arg("2");
        common::process::kill_at_marker(&mut initial, "M1_AFTER_COMMIT");
        let mut recovery = Command::new(env!("CARGO_BIN_EXE_assistant-crash-fixture"));
        recovery.arg(&path).arg(stage).arg("6");
        common::process::kill_at_marker(
            &mut recovery,
            if stage == "m1-before" {
                "M1_BEFORE_COMMIT"
            } else {
                "M1_AFTER_COMMIT"
            },
        );
        let snap = m1_snapshot(&path);
        assert_eq!(
            (snap.1.as_str(), snap.2.as_str(), snap.3),
            if stage == "m1-before" {
                ("running", "dispatching", 0)
            } else {
                ("stopped", "unknown", 1)
            }
        );
        run(&path, "m1-resume");
        run(&path, "m1-resume");
        let snap = m1_snapshot(&path);
        assert_eq!(
            (snap.1.as_str(), snap.2.as_str(), snap.3),
            ("stopped", "unknown", 1)
        );
    }
}

#[test]
fn timeout_effect_audit_survives_restart_without_resuming_run() {
    for stage in ["m1-timeout", "m1-timeout-verify"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("timeout.db");
        m1_seed(&path);
        let mut child = Command::new(env!("CARGO_BIN_EXE_assistant-crash-fixture"));
        child.arg(&path).arg(stage);
        common::process::kill_at_marker(&mut child, "M1_TIMEOUT_COMMITTED");
        let snap = m1_snapshot(&path);
        assert_eq!(
            (snap.1.as_str(), snap.2.as_str(), snap.3),
            ("timed_out", "dispatching", 0)
        );
        run(&path, "m1-audit");
        run(&path, "m1-audit");
        let snap = m1_snapshot(&path);
        assert_eq!(
            (snap.1.as_str(), snap.2.as_str(), snap.3),
            ("timed_out", "unknown", 1)
        );
        assert_eq!(
            std::fs::read_to_string(path.with_extension("deliveries"))
                .unwrap_or_default()
                .lines()
                .count(),
            0
        );
    }
}
