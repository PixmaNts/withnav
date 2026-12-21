#![cfg(all(unix, feature = "test-support", assistant_test_support))]

mod common;

use assistant_engine::test_support::crash_points::{results, seed, snapshot};
use std::process::Command;

#[test]
fn checkpoint_fixture_reopens_after_sigkill_at_commit_boundaries() {
    for stage in ["before", "after"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("engine.db");
        seed(&path);
        let mut child = Command::new(env!("CARGO_BIN_EXE_assistant-crash-fixture"));
        child.arg(&path).arg(stage);
        common::process::kill_at_marker(
            &mut child,
            if stage == "before" {
                "CHECKPOINT_BEFORE_COMMIT"
            } else {
                "CHECKPOINT_AFTER_COMMIT"
            },
        );
        let expected = if stage == "before" {
            ("first".into(), 0, 50, vec![])
        } else {
            ("second".into(), 1, 46, vec!["first".into()])
        };
        assert_eq!(snapshot(&path), expected);
    }
}

#[test]
fn restart_resumes_each_checkpoint() {
    let nodes = ["first", "second", "third", "done"];
    for boundary in 0..3 {
        for stage in ["before", "after"] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("engine.db");
            seed(&path);
            let mut child = Command::new(env!("CARGO_BIN_EXE_assistant-crash-fixture"));
            child.arg(&path).arg(stage).arg(boundary.to_string());
            common::process::kill_at_marker(
                &mut child,
                if stage == "before" {
                    "CHECKPOINT_BEFORE_COMMIT"
                } else {
                    "CHECKPOINT_AFTER_COMMIT"
                },
            );
            let committed = boundary + usize::from(stage == "after");
            let expected_nodes = nodes[..committed]
                .iter()
                .map(|node| (*node).to_owned())
                .collect();
            // Time spent in an uncommitted attempt is not persisted by this recovery model.
            assert_eq!(
                snapshot(&path),
                (
                    nodes[committed].into(),
                    committed as i64,
                    50 - 4 * committed as i64,
                    expected_nodes
                )
            );
            let status = Command::new(env!("CARGO_BIN_EXE_assistant-crash-fixture"))
                .arg(&path)
                .arg("resume")
                .status()
                .unwrap();
            assert!(status.success());
            assert_eq!(
                snapshot(&path),
                (
                    "done".into(),
                    3,
                    38,
                    vec!["first".into(), "second".into(), "third".into()]
                )
            );
            let expected = (0..3)
                .map(|i| {
                    (
                        nodes[i].to_owned(),
                        i as i64,
                        format!(
                            "{}-{}",
                            if i < committed {
                                "worker"
                            } else {
                                "replacement"
                            },
                            nodes[i]
                        ),
                    )
                })
                .collect::<Vec<_>>();
            assert_eq!(results(&path), expected);
            let actual = std::fs::read_to_string(path.with_extension("executed")).unwrap();
            let mut expected_log = nodes[..=boundary].to_vec();
            expected_log.extend_from_slice(&nodes[committed..3]);
            assert_eq!(actual.lines().collect::<Vec<_>>(), expected_log);
        }
    }
}

#[test]
fn accepted_then_timeout_is_not_resent_after_sigkill() {
    use assistant_engine::test_support::crash_points::recovery_snapshot;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("effect.db");
    seed(&path);
    let mut child = Command::new(env!("CARGO_BIN_EXE_assistant-crash-fixture"));
    child.arg(&path).arg("effect");
    common::process::kill_at_marker(&mut child, "EFFECT_ACCEPTED_TIMEOUT");
    assert!(
        Command::new(env!("CARGO_BIN_EXE_assistant-crash-fixture"))
            .arg(&path)
            .arg("effect-resume")
            .status()
            .unwrap()
            .success()
    );
    assert_eq!(
        recovery_snapshot(&path),
        ("stopped".into(), "unknown".into(), 1)
    );
    assert!(
        Command::new(env!("CARGO_BIN_EXE_assistant-crash-fixture"))
            .arg(&path)
            .arg("effect-resume")
            .status()
            .unwrap()
            .success()
    );
    assert_eq!(
        recovery_snapshot(&path),
        ("stopped".into(), "unknown".into(), 1)
    );
    assert_eq!(
        std::fs::read_to_string(path.with_extension("deliveries"))
            .unwrap()
            .lines()
            .count(),
        1
    );
}
