use super::*;
use crate::ports::clock::{Clock, Wait};
use crate::run::ClaimToken;
use crate::store::{open_reader, open_writer};
use rusqlite::Connection;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

struct ControlledClock {
    now: AtomicI64,
    calls: AtomicUsize,
}

impl Clock for ControlledClock {
    fn now(&self) -> SystemTime {
        self.calls.fetch_add(1, Ordering::SeqCst);
        UNIX_EPOCH + Duration::from_millis(self.now.load(Ordering::SeqCst) as u64)
    }
    fn wait_until(&self, _: SystemTime) -> Wait<'_> {
        Box::pin(std::future::pending())
    }
    fn monotonic_now(&self) -> Instant {
        Instant::now()
    }
    fn wait_until_monotonic(&self, _: Instant) -> Wait<'_> {
        Box::pin(std::future::pending())
    }
}

fn request(owner: &str, generation: i64, node: &str, next: &str, remaining_ms: i64) -> Checkpoint {
    Checkpoint {
        token: ClaimToken::new("run".into(), owner.into(), generation),
        node_id: node.into(),
        iteration: 0,
        next_iteration: 0,
        result: format!("result-{node}"),
        next_node: next.into(),
        remaining_ms,
        duration_ms: None,
        outputs: vec![],
        task: None,
        task_update: None,
        seen: None,
    }
}

fn committed(outcome: CheckpointOutcome) {
    assert!(
        matches!(outcome, CheckpointOutcome::Committed(_)),
        "expected a committed checkpoint, got {outcome:?}"
    );
}

fn snapshot(conn: &Connection) -> (String, i64, i64, Vec<String>) {
    let run = conn
        .query_row(
            "SELECT next_node, iteration, remaining_allowance_ms FROM run WHERE id='run'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    let nodes = conn
        .prepare("SELECT node_id FROM node_result WHERE run_id='run' ORDER BY node_id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    (run.0, run.1, run.2, nodes)
}

fn seeded_database(path: &std::path::Path) -> Connection {
    let writer = open_writer(path).unwrap();
    writer.execute_batch(r#"
        INSERT INTO definition_version(target_kind,target_id,version,content_hash,definition) VALUES ('workflow', 'wf', 1, 'fixture', '{}');
        INSERT INTO workflow (id, mode, state, active_version) VALUES ('wf', 'parallel', 'enabled', 1);
        INSERT INTO run (id, workflow_id, definition_version, state, admission_sequence,
                         claim_owner, claim_generation, claim_expiry, next_node, iteration, remaining_allowance_ms)
          VALUES ('run', 'wf', 1, 'running', 1, 'worker', 1, 100, 'first', 0, 50),
                 ('other-run', 'wf', 1, 'running', 2, 'worker', 2, 200, 'other', 0, 99);
    "#).unwrap();
    writer
}

#[tokio::test]
async fn declared_outputs_commit_with_their_node_result_and_never_twice() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let writer = seeded_database(&path);
    let store = Store::start_writer(path.clone(), writer, 4).unwrap();
    let observer = open_reader(&path).unwrap();
    let clock = Arc::new(ControlledClock {
        now: AtomicI64::new(10),
        calls: AtomicUsize::new(0),
    });
    let output = |value: &str| NodeOutput {
        name: "matched".into(),
        value: value.into(),
        triggering_time: 7,
    };
    let mut first = request("worker", 1, "first", "second", 40);
    first.duration_ms = Some(3);
    first.outputs = vec![output("true")];
    committed(store.checkpoint(first, clock.clone()).await.unwrap());
    let outputs = || {
        observer
            .prepare("SELECT run_id,workflow_id,name,triggering_time,admission_sequence,schema_version,value FROM output")
            .unwrap()
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, String>(6)?,
                ))
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
    };
    let written = vec![(
        "run".to_owned(),
        "wf".to_owned(),
        "matched".to_owned(),
        7,
        1,
        1,
        "true".to_owned(),
    )];
    assert_eq!(outputs(), written);
    let duration: Option<i64> = observer
        .query_row(
            "SELECT duration_ms FROM node_result WHERE run_id='run' AND node_id='first'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(duration, Some(3));
    // A second write of the same output is refused, and its node result and position with it.
    let mut second = request("worker", 1, "second", "third", 30);
    second.outputs = vec![output("false")];
    let error = store.checkpoint(second, clock.clone()).await.unwrap_err();
    assert!(matches!(error, crate::run::RunError::Store), "{error:?}");
    assert_eq!(outputs(), written);
    assert_eq!(
        snapshot(&observer),
        ("second".into(), 0, 40, vec!["first".into()])
    );
}

#[tokio::test]
async fn a_checkpoint_outside_its_fence_writes_no_output() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let writer = seeded_database(&path);
    let store = Store::start_writer(path.clone(), writer, 4).unwrap();
    let observer = open_reader(&path).unwrap();
    let clock = Arc::new(ControlledClock {
        now: AtomicI64::new(10),
        calls: AtomicUsize::new(0),
    });
    let with_output = |generation: i64| {
        let mut request = request("worker", generation, "first", "second", 40);
        request.outputs = vec![NodeOutput {
            name: "matched".into(),
            value: "true".into(),
            triggering_time: 7,
        }];
        request
    };
    let count = || -> i64 {
        observer
            .query_row("SELECT count(*) FROM output", [], |r| r.get(0))
            .unwrap()
    };
    // A superseded generation, then the right one after its claim expired (expiry 100).
    assert_eq!(
        store
            .checkpoint(with_output(2), clock.clone())
            .await
            .unwrap(),
        CheckpointOutcome::Moved
    );
    clock.now.store(100, Ordering::SeqCst);
    assert_eq!(
        store
            .checkpoint(with_output(1), clock.clone())
            .await
            .unwrap(),
        CheckpointOutcome::Moved
    );
    assert_eq!(count(), 0);
    assert_eq!(snapshot(&observer), ("first".into(), 0, 50, vec![]));
}

fn node_task(id: &str, title: &str) -> NodeTask {
    use assistant_core::kanban::{Assignee, Creator, TaskKind, TaskState, task::Task};
    let creator = Creator::Workflow {
        linked_persona: "budget".into(),
    };
    NodeTask {
        create: CreateTask {
            task: Task {
                id: id.into(),
                title: title.into(),
                description: String::new(),
                kind: TaskKind::Task,
                category: "factures".into(),
                state: TaskState::Todo,
                assignee: Assignee::Owner,
                creator: creator.clone(),
                parent: None,
                required_rights: vec![],
                due_at_ms: None,
                expires_at_ms: None,
                data: Some(serde_json::json!({"reference": "F-1"})),
                source_label: Some("synthétique".into()),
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
        },
        external_text: true,
        auto_start: false,
    }
}

/// A store with one running run `run` of `wf`, claimed by `worker` at generation 1
/// until 100, at node `first`.
async fn claimed_store(path: &std::path::Path) -> Store {
    let store = Store::open(path).unwrap();
    store
        .execute_batch_for_test(
            "INSERT INTO definition_version(target_kind,target_id,version,content_hash,definition) VALUES ('workflow', 'wf', 1, 'fixture', '{}');
             INSERT INTO workflow (id, mode, state, active_version) VALUES ('wf', 'parallel', 'enabled', 1);
             INSERT INTO run (id, workflow_id, definition_version, state, admission_sequence,
                              claim_owner, claim_generation, claim_expiry, next_node, iteration, remaining_allowance_ms)
               VALUES ('run', 'wf', 1, 'running', 1, 'worker', 1, 100, 'first', 0, 50);"
                .into(),
        )
        .await;
    store
}

fn clock_at(now: i64) -> Arc<ControlledClock> {
    Arc::new(ControlledClock {
        now: AtomicI64::new(now),
        calls: AtomicUsize::new(0),
    })
}

fn task_count(store: &Store) -> Option<String> {
    store.text_for_test(
        "SELECT count(*) || ':' || (SELECT count(*) FROM task_external_text) FROM task",
    )
}

// Given a claimed run at a task step
// When the checkpoint carries the step's task, marked as outside text and asking for an
//   automatic start
// Then the task and its automatic-start mark commit with the node result and the next position
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_commits_with_its_checkpoint() {
    let dir = tempfile::tempdir().unwrap();
    let store = claimed_store(&dir.path().join("engine.db")).await;
    let mut checkpoint = request("worker", 1, "first", "$end", 40);
    let mut created = node_task("run:run:first:0", "Facture F-1");
    created.auto_start = true;
    checkpoint.task = Some(created);
    committed(store.checkpoint(checkpoint, clock_at(99)).await.unwrap());
    assert_eq!(task_count(&store).as_deref(), Some("1:1"));
    assert_eq!(
        store
            .text_for_test(
                "SELECT count(*) || '' FROM task_auto_start WHERE task_id='run:run:first:0'"
            )
            .as_deref(),
        Some("1")
    );
    assert_eq!(
        store
            .text_for_test("SELECT next_node FROM run WHERE id='run'")
            .as_deref(),
        Some("$end")
    );
    let item = store
        .task_detail("run:run:first:0".into())
        .unwrap()
        .unwrap()
        .item;
    assert_eq!(item.provenance, assistant_api::web::Provenance::External);
    assert_eq!(item.creator.kind, "workflow");
    assert!(item.auto_start);
}

// Given a claimed run at a task step
// When its fence went stale, its task id is already taken, or its task breaks the task rules
// Then no task is written, no node result either, and the run keeps its position
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_or_unfenced_task_writes_nothing_and_does_not_advance() {
    let dir = tempfile::tempdir().unwrap();
    let store = claimed_store(&dir.path().join("engine.db")).await;
    let position = || {
        store.text_for_test(
            "SELECT next_node || ':' || (SELECT count(*) FROM node_result) FROM run WHERE id='run'",
        )
    };
    let with = |task: NodeTask| {
        let mut checkpoint = request("worker", 1, "first", "$end", 40);
        checkpoint.task = Some(task);
        checkpoint
    };
    // Past the claim's expiry.
    assert_eq!(
        store
            .checkpoint(with(node_task("t-stale", "x")), clock_at(100))
            .await
            .unwrap(),
        CheckpointOutcome::Moved
    );
    assert_eq!(task_count(&store).as_deref(), Some("0:0"));
    store
        .execute_batch_for_test(
            "INSERT INTO task(id,title,description,kind,category,state,assignee_kind,creator_kind,required_rights,evidence)
             VALUES ('taken','x','','task','x','todo','owner','owner','[]','[]');"
                .into(),
        )
        .await;
    let mut duplicate = node_task("taken", "x");
    duplicate.auto_start = true;
    assert_eq!(
        store
            .checkpoint(with(duplicate), clock_at(99))
            .await
            .unwrap(),
        CheckpointOutcome::TaskRefused(CreateResult::DuplicateId)
    );
    let mut persona = node_task("t-persona", "x");
    persona.create.task.assignee = assistant_core::kanban::Assignee::Persona(String::new());
    assert_eq!(
        store.checkpoint(with(persona), clock_at(99)).await.unwrap(),
        CheckpointOutcome::TaskRefused(CreateResult::Refused)
    );
    assert_eq!(task_count(&store).as_deref(), Some("1:0"));
    assert_eq!(
        store
            .text_for_test("SELECT count(*) || '' FROM task_auto_start")
            .as_deref(),
        Some("0"),
        "a refused task writes no automatic-start mark"
    );
    assert_eq!(position().as_deref(), Some("first:0"));
}

/// A claimed store with one workflow task, `t1`, in `state` at the default revision 0.
async fn claimed_store_with_task(path: &std::path::Path, state: &str) -> Store {
    let store = claimed_store(path).await;
    store
        .execute_batch_for_test(format!(
            "INSERT INTO task(id,title,description,kind,category,state,assignee_kind,creator_kind,creator_id,required_rights,evidence)
               VALUES ('t1','Facture','','task','factures','{state}','owner','workflow','budget','[]','[]');"
        ))
        .await;
    store
}

fn moving(task_id: &str, target: assistant_core::kanban::TaskState) -> TaskStepUpdate {
    TaskStepUpdate {
        task_id: task_id.into(),
        target,
        expected_revision: None,
        result: None,
        external_text: false,
        acting_persona: "budget".into(),
    }
}

// Given the owner's task, moved twice with a result
// When the first result is the workflow's own and the second came from outside it
// Then only the second marks the task as holding outside text
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_result_from_outside_marks_the_task_it_is_written_to() {
    use assistant_core::kanban::TaskState;
    for (external_text, marked) in [(false, "0"), (true, "1")] {
        let dir = tempfile::tempdir().unwrap();
        let store = claimed_store_with_task(&dir.path().join("engine.db"), "waiting").await;
        let mut checkpoint = request("worker", 1, "first", "second", 40);
        checkpoint.task_update = Some(TaskStepUpdate {
            result: Some("lu ailleurs".into()),
            external_text,
            ..moving("t1", TaskState::Done)
        });
        committed(store.checkpoint(checkpoint, clock_at(99)).await.unwrap());
        assert_eq!(
            store
                .text_for_test("SELECT CAST(count(*) AS TEXT) FROM task_external_text")
                .as_deref(),
            Some(marked)
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_update_writes_the_task_and_the_position_or_neither() {
    use assistant_core::kanban::TaskState;
    let dir = tempfile::tempdir().unwrap();
    let store = claimed_store_with_task(&dir.path().join("engine.db"), "waiting").await;
    let mut checkpoint = request("worker", 1, "first", "second", 40);
    checkpoint.task_update = Some(TaskStepUpdate {
        expected_revision: Some(0),
        result: Some("traitée".into()),
        ..moving("t1", TaskState::Done)
    });
    committed(store.checkpoint(checkpoint, clock_at(99)).await.unwrap());
    assert_eq!(
        store
            .text_for_test(
                "SELECT state || ':' || revision || ':' || result FROM task WHERE id='t1'"
            )
            .as_deref(),
        Some("done:1:\"traitée\"")
    );
    assert_eq!(
        store
            .text_for_test(
                "SELECT next_node || ':' || (SELECT count(*) FROM node_result) FROM run WHERE id='run'"
            )
            .as_deref(),
        Some("second:1")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_update_whose_revision_moved_writes_nothing() {
    use assistant_core::kanban::TaskState;
    let dir = tempfile::tempdir().unwrap();
    let store = claimed_store_with_task(&dir.path().join("engine.db"), "waiting").await;
    store
        .execute_batch_for_test("UPDATE task SET revision=5 WHERE id='t1'".into())
        .await;
    let mut checkpoint = request("worker", 1, "first", "second", 40);
    checkpoint.task_update = Some(TaskStepUpdate {
        expected_revision: Some(2),
        ..moving("t1", TaskState::Done)
    });
    assert_eq!(
        store.checkpoint(checkpoint, clock_at(99)).await.unwrap(),
        CheckpointOutcome::TaskUpdateRefused(TaskUpdateRefusal::RevisionChanged)
    );
    assert_eq!(
        store
            .text_for_test("SELECT state || ':' || revision FROM task WHERE id='t1'")
            .as_deref(),
        Some("waiting:5")
    );
    assert_eq!(
        store
            .text_for_test(
                "SELECT next_node || ':' || (SELECT count(*) FROM node_result) FROM run WHERE id='run'"
            )
            .as_deref(),
        Some("first:0")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workflow_closes_the_todo_task_it_created_for_its_persona() {
    use assistant_core::kanban::TaskState;
    let dir = tempfile::tempdir().unwrap();
    // `claimed_store_with_task` records a `workflow` creator linked to `budget`, and the
    // update acts for that same persona.
    let store = claimed_store_with_task(&dir.path().join("engine.db"), "todo").await;
    let mut checkpoint = request("worker", 1, "first", "second", 40);
    checkpoint.task_update = Some(moving("t1", TaskState::Done));
    committed(store.checkpoint(checkpoint, clock_at(99)).await.unwrap());
    assert_eq!(
        store
            .text_for_test("SELECT state || ':' || revision FROM task WHERE id='t1'")
            .as_deref(),
        Some("done:1")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workflow_cannot_close_a_todo_task_an_owner_created() {
    use assistant_core::kanban::TaskState;
    let dir = tempfile::tempdir().unwrap();
    let store = claimed_store_with_task(&dir.path().join("engine.db"), "todo").await;
    // The same task, but created by the owner: the close loses its only basis.
    store
        .execute_batch_for_test(
            "UPDATE task SET creator_kind='owner', creator_id=NULL WHERE id='t1'".into(),
        )
        .await;
    let mut checkpoint = request("worker", 1, "first", "second", 40);
    checkpoint.task_update = Some(moving("t1", TaskState::Done));
    assert_eq!(
        store.checkpoint(checkpoint, clock_at(99)).await.unwrap(),
        CheckpointOutcome::TaskUpdateRefused(TaskUpdateRefusal::TransitionRefused)
    );
    assert_eq!(
        store
            .text_for_test("SELECT state || ':' || revision FROM task WHERE id='t1'")
            .as_deref(),
        Some("todo:0")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workflow_cannot_close_a_todo_task_another_workflow_linked_to_another_persona() {
    use assistant_core::kanban::TaskState;
    let dir = tempfile::tempdir().unwrap();
    let store = claimed_store_with_task(&dir.path().join("engine.db"), "todo").await;
    store
        .execute_batch_for_test("UPDATE task SET creator_id='ops' WHERE id='t1'".into())
        .await;
    let mut checkpoint = request("worker", 1, "first", "second", 40);
    checkpoint.task_update = Some(moving("t1", TaskState::Done));
    assert_eq!(
        store.checkpoint(checkpoint, clock_at(99)).await.unwrap(),
        CheckpointOutcome::TaskUpdateRefused(TaskUpdateRefusal::TransitionRefused)
    );
    assert_eq!(
        store
            .text_for_test("SELECT state || ':' || revision FROM task WHERE id='t1'")
            .as_deref(),
        Some("todo:0")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_update_the_domain_forbids_writes_nothing() {
    use assistant_core::kanban::TaskState;
    let dir = tempfile::tempdir().unwrap();
    // A blocked task: no workflow may move one from there.
    let store = claimed_store_with_task(&dir.path().join("engine.db"), "blocked").await;
    let mut checkpoint = request("worker", 1, "first", "second", 40);
    checkpoint.task_update = Some(moving("t1", TaskState::Todo));
    assert_eq!(
        store.checkpoint(checkpoint, clock_at(99)).await.unwrap(),
        CheckpointOutcome::TaskUpdateRefused(TaskUpdateRefusal::TransitionRefused)
    );
    assert_eq!(
        store
            .text_for_test("SELECT state || ':' || revision FROM task WHERE id='t1'")
            .as_deref(),
        Some("blocked:0")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_update_of_a_task_that_is_not_there_writes_nothing() {
    use assistant_core::kanban::TaskState;
    let dir = tempfile::tempdir().unwrap();
    let store = claimed_store_with_task(&dir.path().join("engine.db"), "waiting").await;
    let mut checkpoint = request("worker", 1, "first", "second", 40);
    checkpoint.task_update = Some(moving("missing", TaskState::Done));
    assert_eq!(
        store.checkpoint(checkpoint, clock_at(99)).await.unwrap(),
        CheckpointOutcome::TaskUpdateRefused(TaskUpdateRefusal::NotFound)
    );
    assert_eq!(
        store
            .text_for_test(
                "SELECT next_node || ':' || (SELECT count(*) FROM node_result) FROM run WHERE id='run'"
            )
            .as_deref(),
        Some("first:0")
    );
}
