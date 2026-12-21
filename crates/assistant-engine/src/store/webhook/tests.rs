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
    db.execute_batch(include_str!("../migrations/workflow_pause_control.sql"))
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

/// A filesystem below the admission floor.
struct Full;

impl crate::store::disk::DiskProbe for Full {
    fn sample(&self, _: &std::path::Path) -> std::io::Result<crate::store::disk::DiskSample> {
        Ok(crate::store::disk::DiskSample {
            database_bytes: 1,
            available_bytes: 0,
        })
    }
}

// Given a paused workflow whose backlog is full, with one event admitted before it filled
// When that event is resent on a disk below the floor, then on a sufficient disk, then a new one
// Then the floor answers first (unavailable, nothing written), the resend is then a duplicate,
//   and the new event is refused for now: no event, no run and the watermark unchanged
#[test]
fn a_full_paused_backlog_keeps_the_disk_floor_before_duplicates() {
    let (_dir, store, mut writer, reader) = fixture();
    let boundary = store.admission_boundary();
    let tx = writer
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    let Outcome::Admitted(id) = admit_webhook_within(
        &tx,
        &boundary,
        VERIFIER.into(),
        event("2026-12-09T09:00:00Z"),
        &SystemClock,
    )
    .unwrap() else {
        panic!("not admitted")
    };
    tx.execute_batch(
        "INSERT INTO workflow_pause_control(workflow_id,paused) VALUES ('relance',1);
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<99)
         INSERT INTO run(id,workflow_id,state,admission_sequence) SELECT 'old-'||i,'relance','held',i FROM n;",
    )
    .unwrap();
    tx.commit().unwrap();
    let full = store.admission_boundary_with_probe(Arc::new(Full));
    let tx = writer
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    assert_eq!(
        admit_webhook_within(
            &tx,
            &full,
            VERIFIER.into(),
            event("2026-12-09T09:00:00Z"),
            &SystemClock
        )
        .unwrap(),
        Outcome::Unavailable
    );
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
    let other = ParsedEvent::parse(
        serde_json::json!({"id":"e-2", "kind":"webhook.wake@1", "occurred":"2026-12-09T09:00:00Z", "payload":{}})
            .to_string()
            .as_bytes(),
    )
    .unwrap();
    assert_eq!(
        admit_webhook_within(&tx, &boundary, VERIFIER.into(), other, &SystemClock).unwrap(),
        Outcome::Unavailable
    );
    tx.commit().unwrap();
    assert_eq!(count(&reader, "event"), 1);
    assert_eq!(count(&reader, "run"), 100);
    assert_eq!(
        reader
            .query_row(
                "SELECT admission_watermark FROM workflow_pause_control",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        0
    );
}
