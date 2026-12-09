use super::*;
use crate::kanban::{CreateResult, CreateTask, IncidentIdentity};
use crate::store::{open_reader, open_writer};
use assistant_core::kanban::Actor;
use assistant_core::kanban::{Assignee, Creator, TaskKind, task::Task};

fn fixture(id: &str, creator: Creator, assignee: Assignee, kind: TaskKind) -> Task {
    Task {
        id: id.into(),
        title: "title".into(),
        description: "description".into(),
        kind,
        category: "invoice".into(),
        state: TaskState::Todo,
        assignee,
        creator,
        parent: None,
        required_rights: vec!["read".into()],
        due_at_ms: Some(123),
        expires_at_ms: None,
        data: Some(serde_json::json!({"amount": 42})),
        source_label: Some("mail".into()),
        result: None,
        evidence: vec!["ref".into()],
        waiting_for: None,
        block_reason: None,
        wake_reason: None,
        lock: None,
        last_lock_generation: 0,
        ever_terminal: false,
        revision: 0,
    }
}

#[tokio::test]
async fn task_create_load_round_trip_and_incident_identity() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let writer = open_writer(&path).unwrap();
    writer
        .execute_batch(include_str!("../migrations/task.sql"))
        .unwrap();
    let store = Store::start_writer(path, writer, 4).unwrap();
    let task = fixture("source", Creator::Owner, Assignee::Owner, TaskKind::Task);
    let input = CreateTask {
        task: task.clone(),
        creator: Creator::Owner,
        coordinator: "coord".into(),
        incident: None,
    };
    assert_eq!(
        store.create_task(input.clone()).await.unwrap(),
        CreateResult::Created
    );
    assert_eq!(store.load_task("source".into()).await.unwrap(), Some(task));
    assert_eq!(
        store.create_task(input).await.unwrap(),
        CreateResult::DuplicateId
    );
    let forged = fixture(
        "forged",
        Creator::Persona("other".into()),
        Assignee::Owner,
        TaskKind::Task,
    );
    assert_eq!(
        store
            .create_task(CreateTask {
                task: forged,
                creator: Creator::Owner,
                coordinator: "coord".into(),
                incident: None
            })
            .await
            .unwrap(),
        CreateResult::Refused
    );
    let mut denied = fixture("denied", Creator::Owner, Assignee::Owner, TaskKind::Task);
    denied.state = TaskState::Running;
    assert_eq!(
        store
            .create_task(CreateTask {
                task: denied,
                creator: Creator::Owner,
                coordinator: "coord".into(),
                incident: None
            })
            .await
            .unwrap(),
        CreateResult::Refused
    );
    store
        .write(|tx| {
            tx.execute(
                "UPDATE task SET last_lock_generation=1 WHERE id='source'",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let incident = IncidentIdentity::TaskInterruption {
        task_id: "source".into(),
        generation: 1,
    };
    let build = |id| CreateTask {
        task: fixture(
            id,
            Creator::Watchdog,
            Assignee::Persona("coord".into()),
            TaskKind::Incident,
        ),
        creator: Creator::Watchdog,
        coordinator: "coord".into(),
        incident: Some(incident.clone()),
    };
    assert_eq!(
        store.create_task(build("incident-1")).await.unwrap(),
        CreateResult::Created
    );
    assert_eq!(
        store.create_task(build("incident-2")).await.unwrap(),
        CreateResult::DuplicateIncident
    );
    let mut future = build("future");
    future.incident = Some(IncidentIdentity::TaskInterruption {
        task_id: "source".into(),
        generation: 2,
    });
    assert_eq!(
        store.create_task(future).await.unwrap(),
        CreateResult::Invalid
    );
    let mut missing = build("missing-incident");
    missing.incident = Some(IncidentIdentity::TaskInterruption {
        task_id: "missing".into(),
        generation: 1,
    });
    assert_eq!(
        store.create_task(missing).await.unwrap(),
        CreateResult::Invalid
    );
    let mut wrong_creator = build("effect");
    wrong_creator.creator = Creator::EffectRecovery;
    wrong_creator.task.creator = Creator::EffectRecovery;
    assert_eq!(
        store.create_task(wrong_creator).await.unwrap(),
        CreateResult::Invalid
    );
    let mut absent = build("no-identity");
    absent.incident = None;
    assert_eq!(
        store.create_task(absent).await.unwrap(),
        CreateResult::Invalid
    );
    let mut result_forgery = build("result-forgery");
    result_forgery.task.result = Some(serde_json::json!("forged"));
    assert_eq!(
        store.create_task(result_forgery).await.unwrap(),
        CreateResult::Invalid
    );
    let mut wake = build("invalid-wake");
    wake.task.wake_reason = Some("fabricated".into());
    assert_eq!(
        store.create_task(wake).await.unwrap(),
        CreateResult::Invalid
    );
    let mut waiting = build("invalid-waiting");
    waiting.task.waiting_for = Some(serde_json::json!({"id": 1}));
    assert_eq!(
        store.create_task(waiting).await.unwrap(),
        CreateResult::Invalid
    );
    store
        .write(|tx| {
            tx.execute(
                "UPDATE task SET last_lock_generation=1 WHERE id='incident-1'",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let mut nested = build("incident-source");
    nested.incident = Some(IncidentIdentity::TaskInterruption {
        task_id: "incident-1".into(),
        generation: 1,
    });
    assert_eq!(
        store.create_task(nested).await.unwrap(),
        CreateResult::Invalid
    );
    assert!(
        store
            .load_task("incident-2".into())
            .await
            .unwrap()
            .is_none()
    );
}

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
    assert!(conn.execute_batch("INSERT INTO task(id,title,description,kind,category,state,assignee_kind,assignee_id,creator_kind,required_rights,evidence) VALUES ('invalid','t','d','incident','x','todo','persona','coord','watchdog','[]','[]')").is_err());
    conn.execute_batch("INSERT INTO task(id,title,description,kind,category,state,assignee_kind,creator_kind,required_rights,evidence) VALUES ('source','t','d','task','x','todo','owner','owner','[]','[]'); INSERT INTO task(id,title,description,kind,category,state,assignee_kind,assignee_id,creator_kind,required_rights,evidence,last_lock_generation,interrupted_task_id,interrupted_generation,ever_terminal) VALUES ('a','t','d','incident','x','todo','persona','coord','watchdog','[]','[]',7,'source',1,1)").unwrap();
    assert!(conn.execute_batch("INSERT INTO task(id,title,description,kind,category,state,assignee_kind,assignee_id,creator_kind,required_rights,evidence,interrupted_task_id,interrupted_generation) VALUES ('b','t','d','incident','x','todo','persona','coord','watchdog','[]','[]','source',1)").is_err());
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
