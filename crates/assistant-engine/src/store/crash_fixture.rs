//! Test-only access to the actual checkpoint writer and isolated schema.

use super::{Store, open_writer};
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
        VALUES ('run', 'wf', 1, 'running', 1, 'worker', 1, 10000, 'first', 0, 50);").unwrap();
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

pub(crate) fn child(path: &Path, stage: &str, boundary: usize) {
    assert!(matches!(stage, "before" | "after" | "resume"));
    let mut writer = open_writer(path).unwrap();
    if stage == "resume" {
        // Stand-in for the recovery lane, which must classify in-flight effects first.
        assert_eq!(writer.execute("UPDATE run SET claim_owner='replacement', claim_generation=2, claim_expiry=10000 WHERE id='run'", []).unwrap(), 1);
    }
    if stage == "before" {
        let mut seen = 0;
        writer
            .update_hook(Some(
                move |action: rusqlite::hooks::Action, database: &str, table: &str, _: i64| {
                    if action == rusqlite::hooks::Action::SQLITE_INSERT
                        && database == "main"
                        && table == "node_result"
                    {
                        if seen == boundary {
                            park("CHECKPOINT_BEFORE_COMMIT").unwrap();
                        }
                        seen += 1;
                    }
                },
            ))
            .unwrap();
    }
    let store = Store::start_writer(path.to_owned(), writer, 4).unwrap();
    let clock = Arc::new(ControlledClock::new(UNIX_EPOCH + Duration::from_millis(99)));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        use crate::{
            ports::clock::Clock,
            workers::checkpoint::{self as worker, CompletedNode},
        };
        use std::io::Write;
        let owner = if stage == "resume" {
            "replacement"
        } else {
            "worker"
        };
        let generation = if stage == "resume" { 2 } else { 1 };
        let token = ClaimToken::new("run".into(), owner.into(), generation).unwrap();
        if stage == "resume" {
            let old = ClaimToken::new("run".into(), "worker".into(), 1).unwrap();
            assert!(matches!(
                worker::resume(&store, &old, 10000, clock.clone()).await,
                Err(crate::run::RunError::StaleClaim)
            ));
        }
        let mut run = worker::resume(&store, &token, 10000, clock.clone())
            .await
            .unwrap();
        let nodes = ["first", "second", "third", "done"];
        let mut completed = 0;
        while run.position().unwrap().next_node != "done" {
            let node = run.position().unwrap().next_node.clone();
            let i = nodes.iter().position(|value| *value == node).unwrap();
            let mut log = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path.with_extension("executed"))
                .unwrap();
            writeln!(log, "{node}").unwrap();
            log.sync_all().unwrap();
            let started = clock.monotonic_now();
            clock.advance(Duration::from_millis(4));
            worker::checkpoint(
                &store,
                &mut run,
                &token,
                CompletedNode {
                    node_id: node.clone(),
                    result: format!("{owner}-{node}"),
                    next_node: nodes[i + 1].into(),
                    next_iteration: (i + 1) as u64,
                },
                started,
                clock.clone(),
            )
            .await
            .unwrap();
            if stage == "after" && completed == boundary {
                park("CHECKPOINT_AFTER_COMMIT").unwrap();
            }
            completed += 1;
        }
        assert_eq!(stage, "resume");
    });
}

pub(crate) fn results(path: &Path) -> Vec<(String, i64, String)> {
    let reader = open_writer(path).unwrap();
    reader.prepare("SELECT node_id,iteration,result FROM node_result WHERE run_id='run' ORDER BY iteration").unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))).unwrap()
        .collect::<rusqlite::Result<_>>().unwrap()
}
