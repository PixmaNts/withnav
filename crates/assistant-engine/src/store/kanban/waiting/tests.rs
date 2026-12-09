use super::*;
use crate::kanban::{StateUpdate, UpdateResult};
use crate::store::{Store, open_writer};
use assistant_core::kanban::{Actor, TaskState};
use assistant_core::n0::syntax;

#[tokio::test]
async fn fixture_receipt_race_state_cas_allows_one_update() {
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
    let fields = Value::Object(BTreeMap::from([(
        "reference".into(),
        Value::Str("F1".into()),
    )]));
    let select = |store: Store, expr: Expr, fields: Value| async move {
        store
            .write(move |tx| {
                find_waiting(
                    tx,
                    "invoice",
                    "reference",
                    "F1",
                    &expr,
                    fields,
                    OffsetDateTime::UNIX_EPOCH,
                )
            })
            .await
            .unwrap()
    };
    let (first, second) = tokio::join!(
        select(store.clone(), expr.clone(), fields.clone()),
        select(store.clone(), expr, fields)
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
        store.update_task_state(update.clone()),
        store.update_task_state(update)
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
}
