#![cfg(all(unix, feature = "test-support", assistant_test_support))]

mod common;

use assistant_engine::test_support::crash_points::{seed, snapshot};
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
            ("second".into(), 0, 40, vec!["first".into()])
        };
        assert_eq!(snapshot(&path), expected);
    }
}
