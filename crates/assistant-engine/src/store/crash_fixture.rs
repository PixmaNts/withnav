//! Test-only access to the actual checkpoint writer and isolated schema.

use super::{Store, checkpoint::Checkpoint, open_writer};
use crate::run::ClaimToken;
use crate::test_support::{clock::ControlledClock, crash_points::park};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

pub(crate) fn seed(path: &Path) {
    let writer = open_writer(path).unwrap();
    writer
        .execute_batch(include_str!("migrations/event_workflow_run.sql"))
        .unwrap();
    writer
        .execute_batch(include_str!("migrations/node_effect_output.sql"))
        .unwrap();
    writer
        .execute_batch(include_str!("migrations/definition_grant_settings.sql"))
        .unwrap();
    writer.execute_batch("INSERT INTO definition_version VALUES ('workflow', 'wf', 1, 'fixture', '{}');
        INSERT INTO workflow (id, mode, state, active_version) VALUES ('wf', 'parallel', 'enabled', 1);
        INSERT INTO run (id, workflow_id, definition_version, state, admission_sequence, claim_owner, claim_generation, claim_expiry, next_node, iteration, remaining_allowance_ms)
        VALUES ('run', 'wf', 1, 'running', 1, 'worker', 1, 100, 'first', 0, 50);").unwrap();
}

pub(crate) fn snapshot(path: &Path) -> (String, i64, i64, Vec<String>) {
    let reader = open_writer(path).unwrap();
    let (node, iteration, remaining) = reader
        .query_row(
            "SELECT next_node, iteration, remaining_allowance_ms FROM run WHERE id='run'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    let nodes = reader
        .prepare("SELECT node_id FROM node_result WHERE run_id='run' ORDER BY node_id")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    (node, iteration, remaining, nodes)
}

pub(crate) fn child(path: &Path, stage: &str) {
    assert!(matches!(stage, "before" | "after"));
    let mut writer = open_writer(path).unwrap();
    if stage == "before" {
        writer
            .update_hook(Some(
                |action: rusqlite::hooks::Action, database: &str, table: &str, _: i64| {
                    if action == rusqlite::hooks::Action::SQLITE_INSERT
                        && database == "main"
                        && table == "node_result"
                    {
                        park("CHECKPOINT_BEFORE_COMMIT").unwrap();
                    }
                },
            ))
            .unwrap();
    }
    let store = Store::start_writer(path.to_owned(), writer, 4).unwrap();
    let clock = Arc::new(ControlledClock::new(UNIX_EPOCH + Duration::from_millis(99)));
    let request = Checkpoint {
        token: ClaimToken::new("run".into(), "worker".into(), 1).unwrap(),
        node_id: "first".into(),
        iteration: 0,
        result: "result-first".into(),
        next_node: "second".into(),
        remaining_ms: 40,
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    assert!(runtime.block_on(store.checkpoint(request, clock)).unwrap());
    assert_eq!(stage, "after");
    park("CHECKPOINT_AFTER_COMMIT").unwrap();
}
