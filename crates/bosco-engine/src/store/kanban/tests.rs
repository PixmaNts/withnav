use super::*;
use crate::kanban::CreateTask;
use crate::store::open_writer;
use bosco_core::kanban::Creator;

/// The task's state, revision, lock owner and lock expiry.
async fn lock_of(store: &Store, id: &str) -> (String, i64, String, i64) {
    let id = id.to_owned();
    store
        .write(move |tx| {
            tx.query_row(
                "SELECT state,revision,lock_owner,lock_expiry FROM task WHERE id=?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
        })
        .await
        .unwrap()
}

fn created(id: &str, creator: Creator, assignee: Assignee) -> CreateTask {
    CreateTask {
        id: id.into(),
        title: "Compare chairs".into(),
        description: "Compare two chairs".into(),
        category: "delegation".into(),
        assignee,
        creator,
        due_at_ms: None,
        data: None,
        source_label: None,
        waiting_for: None,
        after: vec![],
        external_text: false,
        auto_start: false,
        result_request: false,
    }
}

/// A workflow's close of the task at the revision it read.
fn done_at(task_id: &str, revision: u64) -> TaskStepUpdate {
    TaskStepUpdate {
        task_id: task_id.into(),
        target: TaskState::Done,
        expected_revision: revision,
        result: None,
        external_text: false,
        acting_persona: "budget".into(),
    }
}

#[tokio::test]
async fn a_find_by_waiting_for_matches_every_named_pair_exactly() {
    let dir = tempfile::tempdir().unwrap();
    let db = open_writer(&dir.path().join("engine.db")).unwrap();
    db.execute_batch(
        r#"
        INSERT INTO task(id,title,description,kind,category,state,assignee_kind,creator_kind,evidence,ever_terminal,waiting_for) VALUES
         ('t1','t','d','task','invoices','waiting','owner','owner','[]',0,'{"reference":"F1"}'),
         ('t2','t','d','task','invoices','waiting','owner','owner','[]',0,'{"reference":"F2"}'),
         ('t3','t','d','task','invoices','waiting','owner','owner','[]',0,'{"reference":"F3"}'),
         ('t4','t','d','task','other','waiting','owner','owner','[]',0,'{"reference":"F1"}'),
         ('t5','t','d','task','invoices','done','owner','owner','[]',1,'{"reference":"F1"}'),
         ('t6','t','d','task','invoices','waiting','owner','owner','[]',0,'{"reference":"F1","supplier":"EDF"}'),
         ('t7','t','d','task','invoices','waiting','owner','owner','[]',0,'{"reference":"O''Brien"}');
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
    db.execute_batch("INSERT INTO task(id,title,description,kind,category,state,assignee_kind,creator_kind,evidence,waiting_for) VALUES ('invoice','t','d','task','invoice','waiting','owner','owner','[]','{\"reference\":\"F1\"}'); INSERT INTO waiting_task_key VALUES ('invoice','reference','F1');").unwrap();
    let store = Store::start_writer(path, db, 4).unwrap();
    let close = || store.write(|tx| move_task_for_workflow(tx, &done_at("invoice", 0)));
    let (a, b) = tokio::join!(close(), close());
    let outcomes = [a.unwrap(), b.unwrap()];
    assert_eq!(outcomes.iter().filter(|r| r.is_ok()).count(), 1);
    assert!(outcomes.contains(&Err(TaskUpdateRefusal::RevisionChanged)));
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
}

#[tokio::test]
async fn an_index_write_failure_rolls_back_the_close() {
    let dir = tempfile::tempdir().unwrap();
    let db = open_writer(&dir.path().join("engine.db")).unwrap();
    db.execute_batch("INSERT INTO task(id,title,description,kind,category,state,assignee_kind,creator_kind,evidence,waiting_for) VALUES ('t','t','d','task','invoice','waiting','owner','owner','[]','{\"reference\":\"F1\"}'); INSERT INTO waiting_task_key VALUES ('t','reference','F1'); CREATE TRIGGER reject_index BEFORE DELETE ON waiting_task_key BEGIN SELECT RAISE(ABORT,'injected failure'); END;").unwrap();
    let store = Store::start_writer(dir.path().join("engine.db"), db, 4).unwrap();
    assert!(
        store
            .write(|tx| move_task_for_workflow(tx, &done_at("t", 0)))
            .await
            .is_err()
    );
    let state = store.write(|tx| tx.query_row("SELECT state,revision,(SELECT count(*) FROM waiting_task_key WHERE task_id='t') FROM task WHERE id='t'", [], |r| Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?)))).await.unwrap();
    assert_eq!(state, ("waiting".into(), 0, 1));
}

#[tokio::test]
async fn create_waiting_task_populates_index_in_same_transaction() {
    let dir = tempfile::tempdir().unwrap();
    let db = open_writer(&dir.path().join("engine.db")).unwrap();
    let store = Store::start_writer(dir.path().join("engine.db"), db, 4).unwrap();
    let creator = Creator::Workflow {
        linked_persona: "p".into(),
    };
    let task = CreateTask {
        waiting_for: serde_json::json!({"reference":"F1"}).as_object().cloned(),
        ..created("w", creator, Assignee::Owner)
    };
    assert_eq!(store.create_task(task).await.unwrap(), Ok(()));
    assert_eq!(store.write(|tx| tx.query_row("SELECT count(*) FROM waiting_task_key k JOIN task t ON t.id=k.task_id WHERE t.id='w' AND t.state='waiting' AND key='reference' AND value='F1'", [], |r| r.get::<_,i64>(0))).await.unwrap(), 1);
}

fn delegated_input(id: &str) -> CreateTask {
    created(
        id,
        Creator::Persona("bosco".into()),
        Assignee::Persona("shopper".into()),
    )
}

#[tokio::test]
async fn a_delegated_task_is_inserted_and_started_in_one_store_transaction() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let writer = open_writer(&path).unwrap();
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
    assert_eq!(
        lock_of(&store, "delegated").await,
        (
            "running".into(),
            1,
            "delegation:session-1".into(),
            1_005_000
        )
    );
}

#[tokio::test]
async fn claiming_a_workflow_task_takes_it_once_among_racing_claims() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let writer = open_writer(&path).unwrap();
    writer
        .execute_batch(
            "INSERT INTO persona(id,state) VALUES ('shopper','enabled');
             INSERT INTO task(id,title,description,kind,category,state,assignee_kind,assignee_id,creator_kind,creator_id,evidence)
             VALUES ('wf','Compare chairs','Compare two chairs','task','delegation','todo','persona','shopper','workflow','budget','[]');",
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
            TaskState::Todo,
            "lock-a".into(),
            5_000,
            clock.clone(),
        ),
        store.claim_owner_task(
            "wf".into(),
            0,
            "shopper".into(),
            TaskState::Todo,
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
    let (state, revision, owner, _) = lock_of(&store, "wf").await;
    assert_eq!((state.as_str(), revision), ("running", 1));
    assert!(
        owner == "delegation:lock-a" || owner == "delegation:lock-b",
        "{owner}"
    );
}

#[test]
fn task_schema_rejects_duplicate_incident_and_reversed_monotonic_fields() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch(crate::store::SCHEMA).unwrap();
    assert!(conn.execute_batch("INSERT INTO task(id,title,description,kind,category,state,assignee_kind,assignee_id,creator_kind,evidence) VALUES ('invalid','t','d','incident','x','todo','persona','coord','watchdog','[]')").is_err());
    conn.execute_batch("INSERT INTO task(id,title,description,kind,category,state,assignee_kind,creator_kind,evidence) VALUES ('source','t','d','task','x','todo','owner','owner','[]'); INSERT INTO task(id,title,description,kind,category,state,assignee_kind,assignee_id,creator_kind,evidence,last_lock_generation,interrupted_task_id,interrupted_generation,ever_terminal) VALUES ('a','t','d','incident','x','todo','persona','coord','watchdog','[]',7,'source',1,1)").unwrap();
    assert!(conn.execute_batch("INSERT INTO task(id,title,description,kind,category,state,assignee_kind,assignee_id,creator_kind,evidence,interrupted_task_id,interrupted_generation) VALUES ('b','t','d','incident','x','todo','persona','coord','watchdog','[]','source',1)").is_err());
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
