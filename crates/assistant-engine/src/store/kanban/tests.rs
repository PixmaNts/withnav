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
        .execute_batch(concat!(
            include_str!("../migrations/task.sql"),
            include_str!("../migrations/task_agent.sql"),
            include_str!("../migrations/task_dependency.sql")
        ))
        .unwrap();
    let store = Store::start_writer(path, writer, 4).unwrap();
    let task = fixture("source", Creator::Owner, Assignee::Owner, TaskKind::Task);
    let input = CreateTask {
        task: task.clone(),
        creator: Creator::Owner,
        coordinator: "coord".into(),
        incident: None,
        result_request: false,
        after: vec![],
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
                incident: None,
                result_request: false,
                after: vec![],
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
                incident: None,
                result_request: false,
                after: vec![],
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
        result_request: false,
        after: vec![],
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
        .execute_batch(concat!(
            include_str!("../migrations/task.sql"),
            include_str!("../migrations/task_agent.sql"),
            include_str!("../migrations/task_dependency.sql")
        ))
        .unwrap();
    writer.execute_batch("INSERT INTO task(id,title,description,kind,category,state,assignee_kind,creator_kind,required_rights,evidence,last_lock_generation,lock_owner,lock_expiry) VALUES ('task','t','d','task','x','running','owner','owner','[]','[]',7,'session',100)").unwrap();
    let store = Store::start_writer(path.clone(), writer, 4).unwrap();
    for (actor, target) in [
        (Actor::AssignedPersona, TaskState::Done),
        (Actor::Recovery, TaskState::Todo),
    ] {
        assert_eq!(
            store
                .write(move |tx| {
                    apply_state_update(
                        tx,
                        StateUpdate {
                            task_id: "task".into(),
                            expected_revision: 0,
                            target,
                            actor,
                        },
                    )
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
        store.write({
            let update = update.clone();
            move |tx| apply_state_update(tx, update)
        }),
        store.write(move |tx| apply_state_update(tx, update))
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
            .write(|tx| {
                apply_state_update(
                    tx,
                    StateUpdate {
                        task_id: "task".into(),
                        expected_revision: 1,
                        target: TaskState::Todo,
                        actor: Actor::Owner,
                    },
                )
            })
            .await
            .unwrap(),
        UpdateResult::Applied { revision: 2 }
    );
    assert_eq!(
        store
            .write(|tx| {
                apply_state_update(
                    tx,
                    StateUpdate {
                        task_id: "task".into(),
                        expected_revision: 2,
                        target: TaskState::Blocked,
                        actor: Actor::Owner,
                    },
                )
            })
            .await
            .unwrap(),
        UpdateResult::Refused
    );
    assert_eq!(
        store
            .write(|tx| {
                apply_state_update(
                    tx,
                    StateUpdate {
                        task_id: "missing".into(),
                        expected_revision: 0,
                        target: TaskState::Done,
                        actor: Actor::Owner,
                    },
                )
            })
            .await
            .unwrap(),
        UpdateResult::Missing
    );
    assert_eq!(
        store
            .write(|tx| {
                apply_state_update(
                    tx,
                    StateUpdate {
                        task_id: "task".into(),
                        expected_revision: 2,
                        target: TaskState::Done,
                        actor: Actor::Workflow,
                    },
                )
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
            .write(|tx| {
                apply_state_update(
                    tx,
                    StateUpdate {
                        task_id: "task".into(),
                        expected_revision: i64::MAX as u64,
                        target: TaskState::Todo,
                        actor: Actor::Owner,
                    },
                )
            })
            .await
            .unwrap(),
        UpdateResult::Stale
    );
    assert_eq!(
        store
            .write(|tx| {
                apply_state_update(
                    tx,
                    StateUpdate {
                        task_id: "task".into(),
                        expected_revision: 2,
                        target: TaskState::Running,
                        actor: Actor::Dispatcher,
                    },
                )
            })
            .await
            .unwrap(),
        UpdateResult::Refused
    );
}

#[tokio::test]
async fn a_find_by_waiting_for_matches_every_named_pair_exactly() {
    let dir = tempfile::tempdir().unwrap();
    let db = open_writer(&dir.path().join("engine.db")).unwrap();
    db.execute_batch(concat!(
        include_str!("../migrations/task.sql"),
        include_str!("../migrations/task_agent.sql"),
        include_str!("../migrations/task_dependency.sql")
    ))
    .unwrap();
    db.execute_batch(include_str!("../migrations/waiting_task.sql"))
        .unwrap();
    db.execute_batch(
        r#"
        INSERT INTO task(id,title,description,kind,category,state,assignee_kind,creator_kind,required_rights,evidence,ever_terminal,waiting_for) VALUES
         ('t1','t','d','task','invoices','waiting','owner','owner','[]','[]',0,'{"reference":"F1"}'),
         ('t2','t','d','task','invoices','waiting','owner','owner','[]','[]',0,'{"reference":"F2"}'),
         ('t3','t','d','task','invoices','waiting','owner','owner','[]','[]',0,'{"reference":"F3"}'),
         ('t4','t','d','task','other','waiting','owner','owner','[]','[]',0,'{"reference":"F1"}'),
         ('t5','t','d','task','invoices','done','owner','owner','[]','[]',1,'{"reference":"F1"}'),
         ('t6','t','d','task','invoices','waiting','owner','owner','[]','[]',0,'{"reference":"F1","supplier":"EDF"}'),
         ('t7','t','d','task','invoices','waiting','owner','owner','[]','[]',0,'{"reference":"O''Brien"}');
        INSERT INTO waiting_task_key(task_id,key,value) VALUES
         ('t1','reference','F1'),('t1','amount','82'),
         ('t2','reference','F2'),
         ('t3','reference','F3'),
         ('t4','reference','F1'),
         ('t6','reference','F1'),('t6','supplier','EDF'),
         ('t7','reference','O''Brien');
        "#,
    )
    .unwrap();
    let store = Store::start_writer(dir.path().join("engine.db"), db, 4).unwrap();
    let query = |pairs: &[(&str, &str)], category: Option<&str>| TaskFind {
        category: category.map(str::to_owned),
        waiting_for: pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect(),
        ..TaskFind::default()
    };
    let ids = |find: TaskFind| -> Vec<String> {
        store
            .find_task_ids(find)
            .unwrap()
            .into_iter()
            .map(|(id, _)| id)
            .collect()
    };
    assert_eq!(ids(query(&[("reference", "F2")], None)), vec!["t2"]);
    assert_eq!(ids(query(&[("reference", "F3")], None)), vec!["t3"]);
    assert_eq!(
        ids(query(&[("reference", "F1"), ("amount", "82")], None)),
        vec!["t1"]
    );
    assert_eq!(
        ids(query(&[("reference", "F1"), ("supplier", "EDF")], None)),
        vec!["t6"]
    );
    assert_eq!(
        ids(query(&[("reference", "F1")], None)),
        vec!["t1", "t4", "t6"],
        "a task holding the pair and another matches; the done task without index rows does not"
    );
    assert_eq!(
        ids(query(&[("reference", "F1")], Some("invoices"))),
        vec!["t1", "t6"],
        "category and waiting_for combine"
    );
    assert_eq!(ids(query(&[("reference", "O'Brien")], None)), vec!["t7"]);
    assert!(
        ids(query(&[("reference", "O'Brien' OR 1=1 --")], None)).is_empty(),
        "the pair value is bound, never read as SQL"
    );
    assert_eq!(
        ids(query(&[], Some("invoices"))),
        vec!["t1", "t2", "t3", "t5", "t6", "t7"],
        "a find without waiting_for still ignores state and the index"
    );
}

#[tokio::test]
async fn two_concurrent_closes_of_a_waiting_task_apply_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let db = open_writer(&path).unwrap();
    db.execute_batch(concat!(
        include_str!("../migrations/task.sql"),
        include_str!("../migrations/task_agent.sql"),
        include_str!("../migrations/task_dependency.sql")
    ))
    .unwrap();
    db.execute_batch(include_str!("../migrations/waiting_task.sql"))
        .unwrap();
    db.execute_batch("INSERT INTO task(id,title,description,kind,category,state,assignee_kind,creator_kind,required_rights,evidence,waiting_for) VALUES ('invoice','t','d','task','invoice','waiting','owner','owner','[]','[]','{\"reference\":\"F1\"}'); INSERT INTO waiting_task_key VALUES ('invoice','reference','F1');").unwrap();
    let store = Store::start_writer(path, db, 4).unwrap();
    let find = || TaskFind {
        waiting_for: vec![("reference".into(), "F1".into())],
        ..TaskFind::default()
    };
    let first = store.find_task_ids(find()).unwrap();
    let second = store.find_task_ids(find()).unwrap();
    assert_eq!(first, second);
    let [(id, revision)] = <[(String, u64); 1]>::try_from(first).unwrap();
    let update = StateUpdate {
        task_id: id,
        expected_revision: revision,
        target: TaskState::Done,
        actor: Actor::Workflow,
    };
    // The workflow's close: the shared transition write, then the receipt in the same
    // transaction, so the loser of the race writes neither.
    let close = |update: StateUpdate, receipt: &'static str| {
        store.write(move |tx| {
            let applied = apply_state_update(tx, update)?;
            if matches!(applied, UpdateResult::Applied { .. }) {
                tx.execute(
                    "INSERT INTO task_receipt(task_id,evidence) VALUES (?1,?2)",
                    rusqlite::params!["invoice", receipt],
                )?;
            }
            Ok(applied)
        })
    };
    let (a, b) = tokio::join!(
        close(update.clone(), "receipt-1"),
        close(update, "receipt-2")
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
    db.execute_batch(concat!(
        include_str!("../migrations/task.sql"),
        include_str!("../migrations/task_agent.sql"),
        include_str!("../migrations/task_dependency.sql")
    ))
    .unwrap();
    db.execute_batch(include_str!("../migrations/waiting_task.sql"))
        .unwrap();
    db.execute_batch("INSERT INTO task(id,title,description,kind,category,state,assignee_kind,creator_kind,required_rights,evidence,waiting_for) VALUES ('t','t','d','task','invoice','waiting','owner','owner','[]','[]','{\"reference\":\"F1\"}'); INSERT INTO waiting_task_key VALUES ('t','reference','F1'); CREATE TRIGGER reject_receipt BEFORE INSERT ON task_receipt BEGIN SELECT RAISE(ABORT,'injected failure'); END;").unwrap();
    let store = Store::start_writer(dir.path().join("engine.db"), db, 4).unwrap();
    // A workflow may not move a task to waiting: the shared write owns that matrix.
    assert_eq!(
        store
            .write(|tx| {
                apply_state_update_inner(
                    tx,
                    StateUpdate {
                        task_id: "t".into(),
                        expected_revision: 0,
                        target: TaskState::Waiting,
                        actor: Actor::Workflow,
                    },
                    Some(&serde_json::json!({"reference": "other"})),
                    None,
                )
            })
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
            .write(move |tx| {
                let applied = apply_state_update(tx, update)?;
                if matches!(applied, UpdateResult::Applied { .. }) {
                    tx.execute(
                        "INSERT INTO task_receipt(task_id,evidence) VALUES (?1,?2)",
                        rusqlite::params!["t", "receipt"],
                    )?;
                }
                Ok(applied)
            })
            .await
            .is_err()
    );
    let state = store.write(|tx| tx.query_row("SELECT state,revision,(SELECT count(*) FROM waiting_task_key WHERE task_id='t'),(SELECT count(*) FROM task_receipt WHERE task_id='t') FROM task WHERE id='t'", [], |r| Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?,r.get::<_,i64>(3)?)))).await.unwrap();
    assert_eq!(state, ("waiting".into(), 0, 1, 0));
}

#[tokio::test]
async fn create_waiting_task_populates_index_in_same_transaction() {
    let dir = tempfile::tempdir().unwrap();
    let db = open_writer(&dir.path().join("engine.db")).unwrap();
    db.execute_batch(concat!(
        include_str!("../migrations/task.sql"),
        include_str!("../migrations/task_agent.sql"),
        include_str!("../migrations/task_dependency.sql")
    ))
    .unwrap();
    db.execute_batch(include_str!("../migrations/waiting_task.sql"))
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
                incident: None,
                result_request: false,
                after: vec![],
            })
            .await
            .unwrap(),
        CreateResult::Created
    );
    assert_eq!(store.write(|tx| tx.query_row("SELECT count(*) FROM waiting_task_key WHERE task_id='w' AND key='reference' AND value='F1'", [], |r| r.get::<_,i64>(0))).await.unwrap(), 1);
}

fn delegated_input(id: &str) -> CreateTask {
    let creator = Creator::Persona("coordinator".into());
    CreateTask {
        task: Task {
            id: id.into(),
            title: "Compare chairs".into(),
            description: "Compare two chairs".into(),
            kind: TaskKind::Task,
            category: "delegation".into(),
            state: TaskState::Todo,
            assignee: Assignee::Persona("shopper".into()),
            creator: creator.clone(),
            parent: None,
            required_rights: vec![],
            due_at_ms: None,
            expires_at_ms: None,
            data: None,
            source_label: None,
            result: None,
            evidence: vec![],
            waiting_for: None,
            block_reason: None,
            wake_reason: None,
            lock: None,
            last_lock_generation: 0,
            ever_terminal: false,
            revision: 0,
        },
        creator,
        coordinator: "coordinator".into(),
        incident: None,
        result_request: false,
        after: vec![],
    }
}

#[tokio::test]
async fn a_delegated_task_is_inserted_and_started_in_one_store_transaction() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let writer = open_writer(&path).unwrap();
    writer
        .execute_batch(concat!(
            include_str!("../migrations/task.sql"),
            include_str!("../migrations/task_agent.sql"),
            include_str!("../migrations/task_dependency.sql"),
            // The start reads whether the task's persona is paused.
            include_str!("../migrations/definition_grant_settings.sql")
        ))
        .unwrap();
    let store = Store::start_writer(path, writer, 4).unwrap();
    let now = std::time::UNIX_EPOCH + std::time::Duration::from_millis(1_000_000);
    let clock = std::sync::Arc::new(crate::test_support::clock::ControlledClock::new(now));
    let started = store
        .create_delegated_task(
            delegated_input("delegated"),
            "session-1".into(),
            5_000,
            None,
            clock,
        )
        .await
        .unwrap();
    assert_eq!(started, DelegationStart::Started(1));
    assert_eq!(
        store.enqueued_for_test(),
        1,
        "the insert and the start are one write"
    );
    let task = store.load_task("delegated".into()).await.unwrap().unwrap();
    assert_eq!(task.state, TaskState::Running);
    assert_eq!(task.revision, 1);
    assert_eq!(task.last_lock_generation, 1);
    assert_eq!(
        task.lock,
        Some(assistant_core::execution::Claim {
            owner: "delegation:session-1".into(),
            generation: 1,
            expires_at: 1_005_000,
        })
    );
    let reader = open_reader(&dir.path().join("engine.db")).unwrap();
    let first: (String, i64) = reader
        .query_row(
            "SELECT state, revision FROM task WHERE id='delegated'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(first, ("running".into(), 1));
}

#[tokio::test]
async fn a_delegated_task_refused_or_unstartable_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let writer = open_writer(&path).unwrap();
    writer
        .execute_batch(concat!(
            include_str!("../migrations/task.sql"),
            include_str!("../migrations/task_agent.sql"),
            include_str!("../migrations/task_dependency.sql"),
            // The start reads whether the task's persona is paused.
            include_str!("../migrations/definition_grant_settings.sql")
        ))
        .unwrap();
    let store = Store::start_writer(path, writer, 4).unwrap();
    let now = std::time::UNIX_EPOCH + std::time::Duration::from_millis(1_000_000);
    let clock = || std::sync::Arc::new(crate::test_support::clock::ControlledClock::new(now));
    for (session, lease_ms) in [("session-1", 0), ("", 5_000)] {
        let started = store
            .create_delegated_task(
                delegated_input("delegated"),
                session.into(),
                lease_ms,
                None,
                clock(),
            )
            .await
            .unwrap();
        assert_eq!(
            started,
            DelegationStart::NotStarted,
            "{session:?} {lease_ms}"
        );
        assert_eq!(store.load_task("delegated".into()).await.unwrap(), None);
    }
    let mut forged = delegated_input("forged");
    forged.creator = Creator::Owner;
    let refused = store
        .create_delegated_task(forged, "session-1".into(), 5_000, None, clock())
        .await
        .unwrap();
    assert_eq!(refused, DelegationStart::Refused(CreateResult::Refused));
    assert_eq!(store.load_task("forged".into()).await.unwrap(), None);
}

#[tokio::test]
async fn claiming_a_workflow_task_takes_it_once_among_racing_claims() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let writer = open_writer(&path).unwrap();
    writer
        .execute_batch(concat!(
            include_str!("../migrations/task.sql"),
            include_str!("../migrations/task_agent.sql"),
            include_str!("../migrations/task_dependency.sql")
        ))
        .unwrap();
    writer
        .execute_batch(include_str!("../migrations/definition_grant_settings.sql"))
        .unwrap();
    writer
        .execute_batch(
            "INSERT INTO persona(id,state) VALUES ('shopper','enabled');
             INSERT INTO task(id,title,description,kind,category,state,assignee_kind,assignee_id,creator_kind,creator_id,required_rights,evidence)
             VALUES ('wf','Compare chairs','Compare two chairs','task','delegation','todo','persona','shopper','workflow','budget','[]','[]');",
        )
        .unwrap();
    let store = Store::start_writer(path, writer, 4).unwrap();
    let now = std::time::UNIX_EPOCH + std::time::Duration::from_millis(1_000_000);
    let clock: std::sync::Arc<dyn crate::ports::clock::Clock> =
        std::sync::Arc::new(crate::test_support::clock::ControlledClock::new(now));
    let (first, second) = tokio::join!(
        store.claim_owner_task(
            "wf".into(),
            0,
            "shopper".into(),
            "lock-a".into(),
            5_000,
            clock.clone(),
        ),
        store.claim_owner_task(
            "wf".into(),
            0,
            "shopper".into(),
            "lock-b".into(),
            5_000,
            clock.clone(),
        ),
    );
    let (first, second) = (first.unwrap(), second.unwrap());
    assert_eq!(
        usize::from(first.is_some()) + usize::from(second.is_some()),
        1,
        "{first:?} {second:?}"
    );
    let task = store.load_task("wf".into()).await.unwrap().unwrap();
    assert_eq!(task.state, TaskState::Running);
    assert_eq!(task.revision, 1);
    let owner = task.lock.as_ref().unwrap().owner.clone();
    assert!(
        owner == "delegation:lock-a" || owner == "delegation:lock-b",
        "{owner}"
    );
}

#[test]
fn task_schema_rejects_duplicate_incident_and_reversed_monotonic_fields() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch(concat!(
        include_str!("../migrations/task.sql"),
        include_str!("../migrations/task_agent.sql"),
        include_str!("../migrations/task_dependency.sql")
    ))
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
