use super::*;
use crate::store::{open_reader, open_writer};
use assistant_core::kanban::Actor;

#[tokio::test]
async fn task_revision_cas_serializes_updates_and_preserves_terminal_and_generation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let writer = open_writer(&path).unwrap();
    writer
        .execute_batch(include_str!("../migrations/task.sql"))
        .unwrap();
    writer.execute_batch("INSERT INTO task(id,title,description,kind,category,state,assignee_kind,creator_kind,required_rights,evidence,last_lock_generation,lock_owner,lock_expiry) VALUES ('task','t','d','task','x','running','owner','owner','[]','[]',7,'session',100)").unwrap();
    let store = Store::start_writer(path.clone(), writer, 4).unwrap();
    for (actor, target) in [
        (Actor::AssignedPersona, TaskState::Done),
        (Actor::Recovery, TaskState::Todo),
    ] {
        assert_eq!(
            store
                .update_task_state(StateUpdate {
                    task_id: "task".into(),
                    expected_revision: 0,
                    target,
                    actor
                })
                .await
                .unwrap(),
            UpdateResult::Refused
        );
    }
    let before = open_reader(&path).unwrap();
    assert_eq!(
        before
            .query_row("SELECT lock_owner FROM task WHERE id='task'", [], |r| {
                r.get::<_, String>(0)
            })
            .unwrap(),
        "session"
    );
    let update = StateUpdate {
        task_id: "task".into(),
        expected_revision: 0,
        target: TaskState::Failure,
        actor: Actor::Owner,
    };
    let (first, second) = tokio::join!(
        store.update_task_state(update.clone()),
        store.update_task_state(update)
    );
    let outcomes = [first.unwrap(), second.unwrap()];
    assert_eq!(
        outcomes
            .iter()
            .filter(|outcome| **outcome == UpdateResult::Applied { revision: 1 })
            .count(),
        1
    );
    assert_eq!(
        outcomes
            .iter()
            .filter(|outcome| **outcome == UpdateResult::Stale)
            .count(),
        1
    );
    let reader = open_reader(&path).unwrap();
    let row: (String, i64, i64, i64, Option<String>, Option<i64>) = reader.query_row("SELECT state, revision, ever_terminal, last_lock_generation, lock_owner, lock_expiry FROM task WHERE id='task'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))).unwrap();
    assert_eq!(row, ("failure".into(), 1, 1, 7, None, None));
    assert_eq!(
        store
            .update_task_state(StateUpdate {
                task_id: "task".into(),
                expected_revision: 1,
                target: TaskState::Todo,
                actor: Actor::Owner
            })
            .await
            .unwrap(),
        UpdateResult::Applied { revision: 2 }
    );
    assert_eq!(
        store
            .update_task_state(StateUpdate {
                task_id: "task".into(),
                expected_revision: 2,
                target: TaskState::Blocked,
                actor: Actor::Owner
            })
            .await
            .unwrap(),
        UpdateResult::Refused
    );
    assert_eq!(
        store
            .update_task_state(StateUpdate {
                task_id: "missing".into(),
                expected_revision: 0,
                target: TaskState::Done,
                actor: Actor::Owner
            })
            .await
            .unwrap(),
        UpdateResult::Missing
    );
    assert_eq!(
        store
            .update_task_state(StateUpdate {
                task_id: "task".into(),
                expected_revision: 2,
                target: TaskState::Done,
                actor: Actor::Workflow
            })
            .await
            .unwrap(),
        UpdateResult::Refused
    );
    assert_eq!(
        reader
            .query_row("SELECT ever_terminal FROM task WHERE id='task'", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap(),
        1
    );
    assert_eq!(
        store
            .update_task_state(StateUpdate {
                task_id: "task".into(),
                expected_revision: i64::MAX as u64,
                target: TaskState::Todo,
                actor: Actor::Owner
            })
            .await
            .unwrap(),
        UpdateResult::Stale
    );
    assert_eq!(
        store
            .update_task_state(StateUpdate {
                task_id: "task".into(),
                expected_revision: 2,
                target: TaskState::Running,
                actor: Actor::Dispatcher
            })
            .await
            .unwrap(),
        UpdateResult::Refused
    );
}

#[test]
fn task_schema_rejects_duplicate_incident_and_reversed_monotonic_fields() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch(include_str!("../migrations/task.sql"))
        .unwrap();
    conn.execute_batch("INSERT INTO task(id,title,description,kind,category,state,assignee_kind,assignee_id,creator_kind,required_rights,evidence,last_lock_generation,incident_key,ever_terminal) VALUES ('a','t','d','incident','x','todo','persona','coord','watchdog','[]','[]',7,'incident-a',1)").unwrap();
    assert!(conn.execute_batch("INSERT INTO task(id,title,description,kind,category,state,assignee_kind,assignee_id,creator_kind,required_rights,evidence,incident_key) VALUES ('b','t','d','incident','x','todo','persona','coord','watchdog','[]','[]','incident-a')").is_err());
    assert!(
        conn.execute("UPDATE task SET ever_terminal=0 WHERE id='a'", [])
            .is_err()
    );
    assert!(
        conn.execute("UPDATE task SET last_lock_generation=6 WHERE id='a'", [])
            .is_err()
    );
    assert!(
        conn.execute(
            "UPDATE task SET state='failure', ever_terminal=0 WHERE id='a'",
            []
        )
        .is_err()
    );
}
