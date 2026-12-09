use super::*;
use crate::kanban::ValidatedMatch;
use crate::kanban::{StateUpdate, UpdateResult};
use crate::store::{Store, open_writer};
use assistant_core::kanban::{Actor, TaskState};
use assistant_core::n0::{schema::Type, syntax};

#[tokio::test]
async fn parallel_receipts_close_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let db = open_writer(&path).unwrap();
    db.execute_batch(include_str!("../../migrations/task.sql"))
        .unwrap();
    db.execute_batch(include_str!("../../migrations/waiting_task.sql"))
        .unwrap();
    db.execute_batch("INSERT INTO task(id,title,description,kind,category,state,assignee_kind,creator_kind,required_rights,evidence,waiting_for) VALUES ('invoice','t','d','task','invoice','waiting','owner','owner','[]','[]','{\"reference\":\"F1\"}'); INSERT INTO waiting_task_key VALUES ('invoice','reference','F1');").unwrap();
    let store = Store::start_writer(path, db, 4).unwrap();
    let expr = syntax::parse(
        "waiting_for.reference == fields.reference",
        &syntax::Limits::default(),
    )
    .unwrap();
    let ty = Type::Object(BTreeMap::from([("reference".into(), Type::Str)]));
    let checked = ValidatedMatch::new(
        expr.clone(),
        ty.clone(),
        ty.clone(),
        &serde_json::json!({"reference":"F1"}),
    )
    .unwrap();
    assert!(
        ValidatedMatch::new(
            expr.clone(),
            ty.clone(),
            ty,
            &serde_json::json!({"reference": 1})
        )
        .is_err()
    );
    let select = |store: Store, checked: ValidatedMatch| async move {
        store
            .write(move |tx| {
                find_waiting(
                    tx,
                    "invoice",
                    ("reference", "F1"),
                    &checked,
                    OffsetDateTime::UNIX_EPOCH,
                )
            })
            .await
            .unwrap()
    };
    let (first, second) = tokio::join!(
        select(store.clone(), checked.clone()),
        select(store.clone(), checked)
    );
    let Matches::One { id, revision } = first else {
        panic!("expected one")
    };
    assert_eq!(
        second,
        Matches::One {
            id: id.clone(),
            revision
        }
    );
    let update = StateUpdate {
        task_id: id,
        expected_revision: revision,
        target: TaskState::Done,
        actor: Actor::Workflow,
    };
    let (a, b) = tokio::join!(
        store.close_with_receipt(update.clone(), "receipt-1".into()),
        store.close_with_receipt(update, "receipt-2".into())
    );
    let outcomes = [a.unwrap(), b.unwrap()];
    assert_eq!(
        outcomes
            .iter()
            .filter(|r| **r == UpdateResult::Applied { revision: 1 })
            .count(),
        1
    );
    assert_eq!(
        outcomes
            .iter()
            .filter(|r| **r == UpdateResult::Stale)
            .count(),
        1
    );
    let remaining = store
        .write(|tx| {
            tx.query_row(
                "SELECT count(*) FROM waiting_task_key WHERE task_id='invoice'",
                [],
                |r| r.get::<_, i64>(0),
            )
        })
        .await
        .unwrap();
    assert_eq!(remaining, 0);
    let receipts = store
        .write(|tx| {
            tx.query_row(
                "SELECT count(*) FROM task_receipt WHERE task_id='invoice'",
                [],
                |r| r.get::<_, i64>(0),
            )
        })
        .await
        .unwrap();
    assert_eq!(receipts, 1);
}

#[tokio::test]
async fn receipt_insert_failure_rolls_back_close_and_index() {
    let dir = tempfile::tempdir().unwrap();
    let db = open_writer(&dir.path().join("engine.db")).unwrap();
    db.execute_batch(include_str!("../../migrations/task.sql"))
        .unwrap();
    db.execute_batch(include_str!("../../migrations/waiting_task.sql"))
        .unwrap();
    db.execute_batch("INSERT INTO task(id,title,description,kind,category,state,assignee_kind,creator_kind,required_rights,evidence,waiting_for) VALUES ('t','t','d','task','invoice','waiting','owner','owner','[]','[]','{\"reference\":\"F1\"}'); INSERT INTO waiting_task_key VALUES ('t','reference','F1'); CREATE TRIGGER reject_receipt BEFORE INSERT ON task_receipt BEGIN SELECT RAISE(ABORT,'injected failure'); END;").unwrap();
    let store = Store::start_writer(dir.path().join("engine.db"), db, 4).unwrap();
    let invalid = StateUpdate {
        task_id: "t".into(),
        expected_revision: 0,
        target: TaskState::Done,
        actor: Actor::Workflow,
    };
    assert_eq!(
        store
            .enter_waiting(invalid, serde_json::json!({"reference":"other"}))
            .await
            .unwrap(),
        UpdateResult::Refused
    );
    let update = StateUpdate {
        task_id: "t".into(),
        expected_revision: 0,
        target: TaskState::Done,
        actor: Actor::Workflow,
    };
    assert!(
        store
            .close_with_receipt(update, "receipt".into())
            .await
            .is_err()
    );
    let state = store.write(|tx| tx.query_row("SELECT state,revision,(SELECT count(*) FROM waiting_task_key WHERE task_id='t'),(SELECT count(*) FROM task_receipt WHERE task_id='t') FROM task WHERE id='t'", [], |r| Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?,r.get::<_,i64>(3)?)))).await.unwrap();
    assert_eq!(state, ("waiting".into(), 0, 1, 0));
}

#[tokio::test]
async fn create_waiting_task_populates_index_in_same_transaction() {
    use crate::kanban::{CreateResult, CreateTask};
    use assistant_core::kanban::{Assignee, Creator, TaskKind, task::Task};
    let dir = tempfile::tempdir().unwrap();
    let db = open_writer(&dir.path().join("engine.db")).unwrap();
    db.execute_batch(include_str!("../../migrations/task.sql"))
        .unwrap();
    db.execute_batch(include_str!("../../migrations/waiting_task.sql"))
        .unwrap();
    let store = Store::start_writer(dir.path().join("engine.db"), db, 4).unwrap();
    let creator = Creator::Workflow {
        linked_persona: "p".into(),
    };
    let task = Task {
        id: "w".into(),
        title: "t".into(),
        description: "d".into(),
        kind: TaskKind::Task,
        category: "invoice".into(),
        state: TaskState::Waiting,
        assignee: Assignee::Owner,
        creator: creator.clone(),
        parent: None,
        required_rights: vec![],
        due_at_ms: None,
        expires_at_ms: None,
        data: None,
        source_label: None,
        result: None,
        evidence: vec![],
        waiting_for: Some(serde_json::json!({"reference":"F1"})),
        block_reason: None,
        wake_reason: None,
        lock: None,
        last_lock_generation: 0,
        ever_terminal: false,
        revision: 0,
    };
    assert_eq!(
        store
            .create_task(CreateTask {
                task,
                creator,
                coordinator: "coord".into(),
                incident: None
            })
            .await
            .unwrap(),
        CreateResult::Created
    );
    assert_eq!(store.write(|tx| tx.query_row("SELECT count(*) FROM waiting_task_key WHERE task_id='w' AND key='reference' AND value='F1'", [], |r| r.get::<_,i64>(0))).await.unwrap(), 1);
}
