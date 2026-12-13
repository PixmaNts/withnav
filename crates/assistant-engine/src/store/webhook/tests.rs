use super::*;
use crate::ports::clock::SystemClock;
use crate::store::{open_reader, open_writer};
use rusqlite::{Connection, TransactionBehavior};

const VERIFIER: &str = "1111111111111111111111111111111111111111111111111111111111111111";

fn fixture() -> (tempfile::TempDir, Store, Connection, Connection) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let db = open_writer(&path).unwrap();
    db.execute_batch(include_str!("../migrations/definition_grant_settings.sql"))
        .unwrap();
    db.execute_batch(include_str!("../migrations/event_workflow_run.sql"))
        .unwrap();
    let configuration = Configuration {
        kind: kind_ref(),
        generation: 1,
        workflow: "relance".into(),
        verifier: VERIFIER.into(),
        state: SourceState::Active,
    };
    db.execute(
        "INSERT INTO source(id,kind,configuration) VALUES (?1,?2,?3)",
        params![SOURCE, SOURCE_KIND, configuration.text()],
    )
    .unwrap();
    let definition = serde_json::json!({"id":"relance", "subscribe":[{"event":"webhook.wake@1", "source":"webhook", "generation":1}], "limits":{"allowance_s":60}}).to_string();
    db.execute(
        "INSERT INTO definition_version VALUES ('workflow','relance',1,'hash',?1)",
        [definition],
    )
    .unwrap();
    db.execute(
        "INSERT INTO definition_version VALUES ('event_kind',?1,1,'hash','{}')",
        [KIND],
    )
    .unwrap();
    db.execute_batch("INSERT INTO workflow(id,mode,state,active_version) VALUES ('relance','parallel','enabled',1);
        INSERT INTO subscription(workflow_id,kind,kind_version) VALUES ('relance','webhook.wake',1);").unwrap();
    let store = Store::start_writer(path.clone(), db, 4).unwrap();
    let writer = open_writer(&path).unwrap();
    let reader = open_reader(&path).unwrap();
    (dir, store, writer, reader)
}

fn event(occurred: &str) -> ParsedEvent {
    ParsedEvent::parse(
        serde_json::json!({"id":"e-1", "kind":"webhook.wake@1", "occurred":occurred, "payload":{}})
            .to_string()
            .as_bytes(),
    )
    .unwrap()
}

fn count(db: &Connection, table: &str) -> i64 {
    db.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
        row.get(0)
    })
    .unwrap()
}

#[test]
fn webhook_transaction_visibility_duplicate_and_conflict() {
    let (_dir, store, mut writer, reader) = fixture();
    let boundary = store.admission_boundary();
    let tx = writer
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    let result = admit_webhook_within(
        &tx,
        &boundary,
        VERIFIER.into(),
        event("2026-12-09T09:00:00Z"),
        &SystemClock,
    )
    .unwrap();
    let Outcome::Admitted(id) = result else {
        panic!("unexpected outcome: {result:?}")
    };
    assert_eq!(count(&tx, "event"), 1);
    assert_eq!(count(&tx, "run"), 1);
    assert_eq!(count(&reader, "event"), 0);
    assert_eq!(count(&reader, "run"), 0);
    tx.commit().unwrap();
    assert_eq!(count(&reader, "event"), 1);
    assert_eq!(count(&reader, "run"), 1);

    let tx = writer
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    assert_eq!(
        admit_webhook_within(
            &tx,
            &boundary,
            VERIFIER.into(),
            event("2026-12-09T09:00:00Z"),
            &SystemClock
        )
        .unwrap(),
        Outcome::Duplicate(id)
    );
    assert_eq!(
        admit_webhook_within(
            &tx,
            &boundary,
            VERIFIER.into(),
            event("2026-12-09T09:00:01Z"),
            &SystemClock
        )
        .unwrap(),
        Outcome::Conflict
    );
    tx.commit().unwrap();
    assert_eq!(count(&reader, "event"), 1);
    assert_eq!(count(&reader, "run"), 1);
    assert_eq!(count(&reader, "event_conflict"), 1);
}

#[test]
fn webhook_transaction_rolls_back_event_after_run_insert_failure() {
    let (_dir, store, mut writer, reader) = fixture();
    writer.execute_batch("CREATE TRIGGER fail_run BEFORE INSERT ON run BEGIN SELECT RAISE(ABORT, 'injected run failure'); END;").unwrap();
    let boundary = store.admission_boundary();
    let tx = writer
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    let error = admit_webhook_within(
        &tx,
        &boundary,
        VERIFIER.into(),
        event("2026-12-09T09:00:00Z"),
        &SystemClock,
    )
    .unwrap_err();
    assert!(
        error.to_string().contains("injected run failure"),
        "{error}"
    );
    assert_eq!(count(&tx, "event"), 1);
    assert_eq!(count(&tx, "run"), 0);
    tx.rollback().unwrap();
    assert_eq!(count(&reader, "event"), 0);
    assert_eq!(count(&reader, "run"), 0);
}
