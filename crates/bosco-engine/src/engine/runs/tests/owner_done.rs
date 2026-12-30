//! Workflows woken once when the owner finishes the one ordinary task their approved version
//! names, at the revision it names.

use super::branch::{fresh, reopen};
use super::*;
use crate::engine::{Edit, Finish, NewTask, TaskEdit};
use crate::workers::drive;

/// A workflow `id` of Budget's, woken once when the owner finishes `task` at `revision`, that
/// writes the hour it runs at.
fn done_workflow(id: &str, task: &str, revision: u64) -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "kanban.owner_done@1", "task_id": task, "revision": revision}],
        "limits": {"allowance_s": 60},
        "outputs": {"hour": {"type": "integer"}},
        "steps": [{"id": "stamp", "output": {"hour": "dates.hour(now)"}}]
    })
}

/// An ordinary task for the owner, with a title and description no event may carry; its id.
pub(super) async fn owner_task(engine: &Engine, clock: &ControlledClock) -> String {
    engine
        .create_owner_task(
            NewTask {
                title: "Secret title".into(),
                description: "Secret description".into(),
                category: "private-category".into(),
                due_at: None,
                assignee: "owner".into(),
                result_request: false,
            },
            crate::ports::clock::Clock::now(clock),
        )
        .await
        .unwrap()
        .item
        .id
}

fn count(engine: &Engine, sql: &str) -> i64 {
    engine
        .store
        .text_for_test(Box::leak(
            format!("SELECT CAST(({sql}) AS TEXT)").into_boxed_str(),
        ))
        .unwrap()
        .parse()
        .unwrap()
}

fn kanban_events(engine: &Engine) -> i64 {
    count(
        engine,
        "SELECT COUNT(*) FROM event WHERE source_id='kanban'",
    )
}

fn wake_of(engine: &Engine, id: &str) -> bosco_core::api::web::OwnerDoneTrigger {
    engine
        .workflow(id)
        .unwrap()
        .unwrap()
        .item
        .owner_done
        .unwrap()
}

/// The runs of `workflow`, as `(id, state)`.
fn runs_of(engine: &Engine, workflow: &str) -> Vec<(String, String)> {
    let query = RunQuery {
        workflow: Some(workflow.into()),
        ..RunQuery::default()
    };
    engine
        .runs(&query)
        .unwrap()
        .items
        .into_iter()
        .map(|r| (r.id, r.state))
        .collect()
}

async fn finish(engine: &Engine, id: &str, revision: u64) -> Finish {
    engine.finish_task_as_owner(id, revision).await.unwrap()
}

async fn edit(engine: &Engine, id: &str, revision: u64, edit: TaskEdit) -> Edit {
    engine
        .edit_task_as_owner(id, revision, edit, SystemTime::now())
        .await
        .unwrap()
}

fn to(state: &str) -> TaskEdit {
    TaskEdit {
        state: Some(state.into()),
        ..TaskEdit::default()
    }
}

// Given an owner's task to do at revision 0 and a workflow approved for its completion there
// When the owner finishes it with the finish request, an hour later, and the worker drives
// Then the question and the view name the task and the revision; before, it is pending; the task's
//   new revision, one data-free event and one queued run commit together; the run succeeds with
//   `now` the transition's time; the view says started with that run; a retry with the old
//   revision changes nothing
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owner_finishing_the_task_wakes_its_workflow_once() {
    let (_dir, clock, engine) = fresh();
    let task = owner_task(&engine, &clock).await;
    let Proposal::Proposed { proposal, .. } = engine
        .propose_workflow(serde_json::to_vec(&done_workflow("suite", &task, 0)).unwrap())
        .await
        .unwrap()
    else {
        panic!("the owner-completion workflow is refused");
    };
    let sentence = &engine
        .proposed_definition(&proposal)
        .unwrap()
        .unwrap()
        .change
        .sentence;
    assert!(
        sentence.starts_with(&format!(
            "Une fois, quand vous terminez la tâche {task} (révision 0) :"
        )),
        "{sentence}"
    );
    engine
        .accept_definition(&proposal, Vec::new())
        .await
        .unwrap()
        .unwrap();
    let view = wake_of(&engine, "suite");
    assert_eq!(
        (view.task_id.as_str(), view.revision, view.state.as_str()),
        (task.as_str(), 0, "pending")
    );
    let graph = engine.workflow("suite").unwrap().unwrap().graph.unwrap();
    assert_eq!(
        graph.nodes[0].label,
        format!("kanban.owner_done@1 : une fois, quand vous terminez la tâche {task} (révision 0)")
    );
    assert_eq!(engine.drive_owner_done().await.unwrap(), 0);

    clock.advance(Duration::from_secs(3600));
    let Finish::Done(done) = finish(&engine, &task, 0).await else {
        panic!("the owner could not finish the task");
    };
    assert_eq!((done.item.state.as_str(), done.item.revision), ("done", 1));
    let runs = runs_of(&engine, "suite");
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].1, "queued", "committed with the task, driven after");
    assert_eq!(
        engine
            .store
            .text_for_test(
                "SELECT event_id || ' ' || kind || '@' || kind_version || ' ' || payload
                 FROM event WHERE source_id='kanban'"
            )
            .unwrap(),
        format!("owner_done:{task}:1 kanban.owner_done@1 {{}}")
    );
    assert_eq!(
        count(
            &engine,
            "SELECT COUNT(*) FROM event WHERE payload LIKE '%Secret%'
               OR payload LIKE '%private-category%'"
        ),
        0,
        "no field of the task travels with the event"
    );
    assert_eq!(engine.drive_owner_done().await.unwrap(), 1);
    let detail = engine.run(&runs[0].0).unwrap().unwrap();
    assert_eq!(detail.item.state, "succeeded");
    assert_eq!(
        detail.item.event_kind.as_deref(),
        Some("kanban.owner_done@1")
    );
    assert_eq!(
        detail.item.occurred_at.as_deref(),
        Some("2026-12-09T10:00:00Z")
    );
    assert_eq!(detail.item.definition_version, Some(1));
    assert_eq!(detail.outputs[0].value, json!(11), "now is the transition");
    let view = wake_of(&engine, "suite");
    assert_eq!(
        (
            view.state.as_str(),
            view.run_id.as_deref(),
            view.run_state.as_deref()
        ),
        ("started", Some(runs[0].0.as_str()), Some("succeeded"))
    );
    assert_eq!(finish(&engine, &task, 0).await, Finish::Changed);
    assert_eq!(engine.drive_owner_done().await.unwrap(), 0);
    assert_eq!(runs_of(&engine, "suite").len(), 1);
    assert_eq!(kanban_events(&engine), 1);
}

// Given an owner's task and a workflow approved for its completion at revision 0
// When the owner moves the task to done on the board, changing its title in the same edit
// Then the edit and the wake commit together and the run succeeds; reopening the task and
//   finishing it again wakes nothing more
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn moving_the_task_to_done_wakes_once_and_a_reopening_never_again() {
    let (_dir, clock, engine) = fresh();
    let task = owner_task(&engine, &clock).await;
    propose(&engine, &done_workflow("suite", &task, 0), true).await;
    let moved = TaskEdit {
        title: Some("Renamed while finished".into()),
        ..to("done")
    };
    let Edit::Edited(done) = edit(&engine, &task, 0, moved).await else {
        panic!("the board could not move the task");
    };
    assert_eq!((done.item.state.as_str(), done.item.revision), ("done", 1));
    assert_eq!(engine.drive_owner_done().await.unwrap(), 1);
    assert_eq!(runs_of(&engine, "suite")[0].1, "succeeded");
    assert!(matches!(
        edit(&engine, &task, 1, to("todo")).await,
        Edit::Edited(_)
    ));
    assert!(matches!(finish(&engine, &task, 2).await, Finish::Done(_)));
    assert!(matches!(
        edit(&engine, &task, 3, to("todo")).await,
        Edit::Edited(_)
    ));
    assert!(matches!(
        edit(&engine, &task, 4, to("done")).await,
        Edit::Edited(_)
    ));
    assert_eq!(engine.drive_owner_done().await.unwrap(), 0);
    assert_eq!(runs_of(&engine, "suite").len(), 1);
    assert_eq!(kanban_events(&engine), 1);
    assert_eq!(wake_of(&engine, "suite").state, "started");
}

// Given workflows approved for the completion of a task at revision 0
// When the task is assigned, its text edited, or it is finished from blocked or from a manual
//   wait, or by its assigned persona, before or instead of the owner finishing it to do
// Then nothing ever wakes: no event, no run; the view says stale once the revision moved
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_owner_finishing_the_task_to_do_at_its_revision_wakes() {
    let (_dir, clock, engine) = fresh();
    // Assigned to a persona: the revision moves, the binding is stale, a later finish is not
    // the transition approved.
    let assigned = owner_task(&engine, &clock).await;
    propose(&engine, &done_workflow("assigned", &assigned, 0), true).await;
    let assign = TaskEdit {
        assignee: Some("persona:shopper".into()),
        ..TaskEdit::default()
    };
    assert!(matches!(
        edit(&engine, &assigned, 0, assign).await,
        Edit::Edited(_)
    ));
    assert_eq!(wake_of(&engine, "assigned").state, "stale");
    assert!(matches!(
        finish(&engine, &assigned, 1).await,
        Finish::Done(_)
    ));
    // Its text edited.
    let edited = owner_task(&engine, &clock).await;
    propose(&engine, &done_workflow("edited", &edited, 0), true).await;
    let retitle = TaskEdit {
        title: Some("Another title".into()),
        ..TaskEdit::default()
    };
    assert!(matches!(
        edit(&engine, &edited, 0, retitle).await,
        Edit::Edited(_)
    ));
    assert!(matches!(finish(&engine, &edited, 1).await, Finish::Done(_)));
    // Finished from a manual wait: not to do when finished.
    let waited = owner_task(&engine, &clock).await;
    propose(&engine, &done_workflow("waited", &waited, 0), true).await;
    let wait = TaskEdit {
        waiting_for: Some("A reply".into()),
        ..to("waiting")
    };
    assert!(matches!(
        edit(&engine, &waited, 0, wait).await,
        Edit::Edited(_)
    ));
    assert!(matches!(finish(&engine, &waited, 1).await, Finish::Done(_)));
    // Finished from blocked by the owner, after an assigned persona's run blocked it.
    let blocked = owner_task(&engine, &clock).await;
    propose(&engine, &done_workflow("blocked", &blocked, 0), true).await;
    engine
        .store
        .execute_batch_for_test(format!(
            "UPDATE task SET state='blocked', block_reason='Owner approval' WHERE id='{blocked}'"
        ))
        .await;
    assert!(matches!(
        finish(&engine, &blocked, 0).await,
        Finish::Done(_)
    ));
    // Finished by its assigned persona's delegated turn: not the owner.
    let delegated = engine
        .create_owner_task(
            NewTask {
                title: "Delegated".into(),
                description: String::new(),
                category: "delegation".into(),
                due_at: None,
                assignee: "persona:shopper".into(),
                result_request: false,
            },
            crate::ports::clock::Clock::now(&clock),
        )
        .await
        .unwrap()
        .item
        .id;
    propose(&engine, &done_workflow("delegated", &delegated, 0), true).await;
    let (lock, claimed) = engine
        .claim_owner_task(&delegated, 0, "shopper", "turn", Duration::from_secs(60))
        .await
        .unwrap()
        .unwrap();
    let closed = engine
        .close_delegated_task(
            &delegated,
            &lock,
            claimed.generation,
            crate::engine::DelegationEnd::Done {
                answer: "done".into(),
                evidence: vec![],
            },
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(closed.item.state, "done");

    assert_eq!(engine.drive_owner_done().await.unwrap(), 0);
    assert_eq!(kanban_events(&engine), 0);
    for workflow in ["assigned", "edited", "waited", "blocked", "delegated"] {
        assert!(runs_of(&engine, workflow).is_empty(), "{workflow} ran");
        assert_eq!(wake_of(&engine, workflow).state, "stale", "{workflow}");
    }
}

// Given a task to do at revision 0 and, approved, two workflows bound to it at 0, one bound to
//   another task, one disabled, one whose persona is paused, and
//   one subscribed to the owner's notes
// When the owner finishes the task
// Then one event starts exactly the two eligible workflows, each once; no other workflow gets
//   a run, held or queued
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_completion_wakes_every_eligible_workflow_and_no_other() {
    let (_dir, clock, engine) = fresh();
    let task = owner_task(&engine, &clock).await;
    let other = owner_task(&engine, &clock).await;
    for (id, bound, revision) in [
        ("first", &task, 0),
        ("second", &task, 0),
        ("elsewhere", &other, 0),
        ("disabled", &task, 0),
    ] {
        propose(&engine, &done_workflow(id, bound, revision), true).await;
    }
    let mut paused = done_workflow("paused", &task, 0);
    paused["persona"] = json!("ops");
    propose(&engine, &paused, true).await;
    let note = json!({
        "lang": 1, "kind": "workflow", "id": "note", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {"seen": {"type": "boolean"}},
        "steps": [{"id": "seen", "output": {"seen": "True"}}]
    });
    propose(&engine, &note, true).await;
    engine
        .store
        .execute_batch_for_test(
            "UPDATE workflow SET state='disabled' WHERE id='disabled';
             UPDATE persona SET state='paused' WHERE id='ops';"
                .into(),
        )
        .await;
    assert!(matches!(finish(&engine, &task, 0).await, Finish::Done(_)));
    assert_eq!(kanban_events(&engine), 1);
    assert_eq!(engine.drive_owner_done().await.unwrap(), 2);
    for id in ["first", "second"] {
        let runs = runs_of(&engine, id);
        assert_eq!(runs.len(), 1, "{id}");
        assert_eq!(runs[0].1, "succeeded", "{id}");
    }
    for id in ["elsewhere", "disabled", "paused", "note"] {
        assert!(runs_of(&engine, id).is_empty(), "{id} got a run");
    }
    assert_eq!(count(&engine, "SELECT COUNT(*) FROM run"), 2);
    // Re-enabled afterwards, the missed transition is not replayed.
    engine
        .store
        .execute_batch_for_test(
            "UPDATE workflow SET state='enabled' WHERE id='disabled';
             UPDATE persona SET state='enabled' WHERE id='ops';"
                .into(),
        )
        .await;
    assert_eq!(engine.drive_owner_done().await.unwrap(), 0);
    assert_eq!(wake_of(&engine, "disabled").state, "stale");
    assert_eq!(wake_of(&engine, "elsewhere").state, "pending");
}

// Given a task to do at revision 0 and two workflows approved to wake when it is done, one at
//   its cap of one run per day from an earlier run received today
// When the owner finishes the task and the owner-done worker drives
// Then the task is done, the other workflow runs once, and the capped workflow gets no run for
//   the closure
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workflow_at_its_daily_cap_misses_a_task_closure() {
    let (_dir, clock, engine) = fresh();
    let task = owner_task(&engine, &clock).await;
    let mut capped = done_workflow("capped", &task, 0);
    capped["limits"]["runs_per_day"] = json!(1);
    propose(&engine, &capped, true).await;
    propose(&engine, &done_workflow("other", &task, 0), true).await;
    let now = crate::run::clock_ms(&clock).unwrap();
    engine
        .store
        .execute_batch_for_test(format!(
            "INSERT OR IGNORE INTO source(id,kind) VALUES ('owner','owner');
             INSERT INTO event(admission_id,source_id,event_id,kind,kind_version,trust,occurred,received,admission_sequence,content_hash,payload)
               VALUES (9050,'owner','prior-cap','owner.note@1',1,'external','2026-12-09T09:00:00Z',{now},9050,'h','{{}}');
             INSERT INTO run(id,event_admission_id,workflow_id,definition_version,state,admission_sequence,remaining_allowance_ms)
               VALUES ('prior-cap',9050,'capped',1,'succeeded',9050,60000);"
        ))
        .await;
    assert!(matches!(finish(&engine, &task, 0).await, Finish::Done(_)));
    assert_eq!(engine.drive_owner_done().await.unwrap(), 1);
    let other = runs_of(&engine, "other");
    assert_eq!(other.len(), 1);
    assert_eq!(other[0].1, "succeeded");
    let capped_runs = runs_of(&engine, "capped");
    assert_eq!(
        capped_runs
            .iter()
            .map(|(id, _)| id.as_str())
            .collect::<Vec<_>>(),
        ["prior-cap"]
    );
    assert_eq!(kanban_events(&engine), 1);
}

// Given a task to do at revision 0 and two workflows approved to wake when it is done, one of
//   them paused
// When the owner finishes the task, the owner-done worker drives, then the paused workflow is
//   resumed and the worker drives again
// Then the task is done, the active workflow runs once, the paused one has no run and never
//   wakes for the closure even after resume
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paused_workflow_misses_a_task_closure_and_never_replays_it() {
    let (_dir, clock, engine) = fresh();
    let task = owner_task(&engine, &clock).await;
    for id in ["active", "paused"] {
        propose(&engine, &done_workflow(id, &task, 0), true).await;
    }
    engine.pause_workflow("paused").await.unwrap();
    let Finish::Done(done) = finish(&engine, &task, 0).await else {
        panic!("the owner could not finish the task");
    };
    assert_eq!((done.item.state.as_str(), done.item.revision), ("done", 1));
    assert_eq!(kanban_events(&engine), 1);
    assert_eq!(engine.drive_owner_done().await.unwrap(), 1);
    let active = runs_of(&engine, "active");
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].1, "succeeded");
    assert!(runs_of(&engine, "paused").is_empty());
    engine.resume_workflow("paused").await.unwrap();
    assert_eq!(engine.drive_owner_done().await.unwrap(), 0);
    assert!(runs_of(&engine, "paused").is_empty());
    assert_eq!(kanban_events(&engine), 1);
}

// Given a run of a workflow claimed by the worker, not yet finished
// When the owner pauses the workflow, Bosco stops, the claim expires and Bosco starts again
// Then the run is queued again but not restarted while paused; the resume lets it finish
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_cut_off_after_a_pause_waits_for_the_resume() {
    let (dir, clock, engine) = fresh();
    let task = owner_task(&engine, &clock).await;
    propose(&engine, &done_workflow("suite", &task, 0), true).await;
    finish(&engine, &task, 0).await;
    // Refusing the first step leaves the run claimed, as a process that dies there does.
    drive::drain(
        &engine.store,
        Arc::new(clock.clone()),
        engine.ports(),
        &[crate::owner_done::SOURCE],
        None,
        Some(&|_, _| false),
    )
    .await
    .unwrap();
    let paused = engine.pause_workflow("suite").await.unwrap().unwrap();
    assert!(
        paused
            .sentences
            .contains(&"1 exécution(s) sont encore en cours.".to_owned()),
        "{paused:?}"
    );

    engine.close();
    clock.advance(Duration::from_millis(drive::LEASE_MS as u64 * 2));
    let engine = reopen(&dir.path().join("engine.db"), &clock).await;
    assert_eq!(engine.drain_at_startup().await.unwrap(), 0);
    assert_eq!(runs_of(&engine, "suite")[0].1, "queued");

    engine.resume_workflow("suite").await.unwrap();
    assert_eq!(engine.drive_owner_done().await.unwrap(), 1);
    assert_eq!(runs_of(&engine, "suite")[0].1, "succeeded");
}

// Given a task with two approved workflows bound to it, and a store that refuses the second run
//   of any one event, so the event and the first run are already written when it fails
// When the owner finishes the task, by either path
// Then the request fails and nothing of it is kept: the task is still to do at revision 0, no
//   event, no run of either workflow; once the failure is gone, the same request finishes it
//   and wakes both once. A task no workflow is bound to finishes as before, whatever the failure
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_wake_rolls_the_whole_task_write_back() {
    let (_dir, clock, engine) = fresh();
    let task = owner_task(&engine, &clock).await;
    let plain = owner_task(&engine, &clock).await;
    propose(&engine, &done_workflow("first", &task, 0), true).await;
    propose(&engine, &done_workflow("second", &task, 0), true).await;
    engine
        .store
        .execute_batch_for_test(
            "CREATE TRIGGER refuse_second_run BEFORE INSERT ON run
             WHEN EXISTS (SELECT 1 FROM run WHERE event_admission_id=NEW.event_admission_id)
             BEGIN SELECT RAISE(ABORT, 'refused'); END;"
                .into(),
        )
        .await;
    assert!(engine.finish_task_as_owner(&task, 0).await.is_err());
    assert!(
        engine
            .edit_task_as_owner(&task, 0, to("done"), SystemTime::now())
            .await
            .is_err()
    );
    let kept = engine.task(&task).unwrap().unwrap();
    assert_eq!((kept.item.state.as_str(), kept.item.revision), ("todo", 0));
    assert_eq!(kanban_events(&engine), 0);
    assert_eq!(count(&engine, "SELECT COUNT(*) FROM run"), 0);
    for id in ["first", "second"] {
        assert_eq!(wake_of(&engine, id).state, "pending", "{id}");
    }
    assert!(matches!(finish(&engine, &plain, 0).await, Finish::Done(_)));

    engine
        .store
        .execute_batch_for_test("DROP TRIGGER refuse_second_run;".into())
        .await;
    assert!(matches!(
        edit(&engine, &task, 0, to("done")).await,
        Edit::Edited(_)
    ));
    assert_eq!(kanban_events(&engine), 1);
    assert_eq!(engine.drive_owner_done().await.unwrap(), 2);
    for id in ["first", "second"] {
        let runs = runs_of(&engine, id);
        assert_eq!(runs.len(), 1, "{id}");
        assert_eq!(runs[0].1, "succeeded", "{id}");
    }
}

// Given a legacy workflow whose stored definition is not JSON, subscribed to owner completions,
//   beside an approved workflow bound to a task
// When the owner lists and reads workflows, then finishes the task
// Then the list and the legacy workflow read as before (no binding shown), and the valid
//   workflow is woken once: the legacy row neither fails the read nor the task write
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_legacy_definition_that_is_not_json_breaks_neither_reads_nor_wakes() {
    let (_dir, clock, engine) = fresh();
    let task = owner_task(&engine, &clock).await;
    propose(&engine, &done_workflow("suite", &task, 0), true).await;
    engine
        .store
        .execute_batch_for_test(
            "INSERT INTO definition_version(target_kind,target_id,version,content_hash,definition)
               VALUES ('workflow','legacy',1,'fixture','{\"subscribe\": [');
             INSERT INTO workflow(id,mode,state,active_version) VALUES ('legacy','parallel','enabled',1);
             INSERT INTO subscription(workflow_id,kind,kind_version) VALUES ('legacy','kanban.owner_done',1);"
                .into(),
        )
        .await;
    let page = engine
        .workflows(&bosco_core::api::web::WorkflowQuery::default())
        .unwrap();
    let legacy = page.items.iter().find(|w| w.id == "legacy").unwrap();
    assert!(legacy.owner_done.is_none() && legacy.sentence.is_none());
    assert_eq!(
        page.items
            .iter()
            .find(|w| w.id == "suite")
            .unwrap()
            .owner_done
            .as_ref()
            .unwrap()
            .state,
        "pending"
    );
    assert!(
        engine
            .workflow("legacy")
            .unwrap()
            .unwrap()
            .item
            .owner_done
            .is_none()
    );
    assert!(matches!(finish(&engine, &task, 0).await, Finish::Done(_)));
    assert_eq!(engine.drive_owner_done().await.unwrap(), 1);
    assert_eq!(runs_of(&engine, "suite").len(), 1);
    assert!(runs_of(&engine, "legacy").is_empty());
}

// Given a task a workflow step created, whose id (named after its run, workflow and step) is far
//   longer than an owner's task id
// When a workflow bound to it is proposed and approved, and the owner finishes the task
// Then the binding is accepted and the workflow is woken once
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_created_by_a_workflow_with_a_long_id_can_be_bound() {
    let (_dir, _clock, engine) = fresh();
    let creator = "c".repeat(150);
    let step = format!("s{}", "t".repeat(60));
    let mut notes = note_workflow(&creator);
    notes["steps"][0]["id"] = json!(step);
    propose(&engine, &notes, true).await;
    assert!(matches!(
        engine
            .run_owner_note(&creator, "R-1", "Relancer", None)
            .await
            .unwrap(),
        crate::engine::NoteSubmitted::Started(_)
    ));
    let task = engine
        .store
        .text_for_test("SELECT id FROM task WHERE creator_kind='workflow'")
        .unwrap();
    assert!(task.len() > 200, "{task}");
    propose(&engine, &done_workflow("suite", &task, 0), true).await;
    assert_eq!(wake_of(&engine, "suite").task_id, task);
    assert!(matches!(finish(&engine, &task, 0).await, Finish::Done(_)));
    assert_eq!(engine.drive_owner_done().await.unwrap(), 1);
    assert_eq!(runs_of(&engine, "suite")[0].1, "succeeded");
}

// Given a task with an approved workflow bound to it
// When the finish request and a board move to done race at the same revision, many times over
// Then exactly one of them applies, and one run exists
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn racing_completions_wake_once() {
    let (_dir, clock, engine) = fresh();
    let task = owner_task(&engine, &clock).await;
    propose(&engine, &done_workflow("suite", &task, 0), true).await;
    let (a, b, c) = tokio::join!(
        engine.finish_task_as_owner(&task, 0),
        engine.edit_task_as_owner(&task, 0, to("done"), SystemTime::now()),
        engine.finish_task_as_owner(&task, 0),
    );
    let applied = [
        matches!(a.unwrap(), Finish::Done(_)),
        matches!(b.unwrap(), Edit::Edited(_)),
        matches!(c.unwrap(), Finish::Done(_)),
    ];
    assert_eq!(applied.iter().filter(|done| **done).count(), 1);
    assert_eq!(kanban_events(&engine), 1);
    let (first, second) = tokio::join!(engine.drive_owner_done(), engine.drive_owner_done());
    assert_eq!(first.unwrap() + second.unwrap(), 1);
    assert_eq!(runs_of(&engine, "suite").len(), 1);
}

// Given a workflow bound to a task, and a process stopped after the task write committed and
// before its run was driven
// When the engine reopens and its worker starts, then reopens again
// Then the run is driven once at the first start; the second adds nothing. A run left claimed
//   at its step is resumed once its lease expired, never run twice
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_completion_committed_before_a_stop_runs_once_after_restarts() {
    let (dir, clock, engine) = fresh();
    let path = dir.path().join("engine.db");
    let task = owner_task(&engine, &clock).await;
    let claimed = owner_task(&engine, &clock).await;
    propose(&engine, &done_workflow("suite", &task, 0), true).await;
    propose(&engine, &done_workflow("claimed", &claimed, 0), true).await;
    assert!(matches!(
        finish(&engine, &claimed, 0).await,
        Finish::Done(_)
    ));
    // Its run stops at its step, as a process dying there would.
    let stop = |_: &str, _: &str| false;
    engine.drain_stopping(&stop).await.unwrap();
    assert_eq!(runs_of(&engine, "claimed")[0].1, "running");
    // This one's write commits, then the process stops before any drive.
    assert!(matches!(finish(&engine, &task, 0).await, Finish::Done(_)));
    assert_eq!(runs_of(&engine, "suite")[0].1, "queued");
    engine.close();

    let engine = reopen(&path, &clock).await;
    let worker = tokio::spawn(engine.clone().run_event_runs());
    for _ in 0..100 {
        if runs_of(&engine, "suite")
            .first()
            .is_some_and(|(_, s)| s == "succeeded")
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    worker.abort();
    assert_eq!(runs_of(&engine, "suite")[0].1, "succeeded");
    assert_eq!(runs_of(&engine, "claimed")[0].1, "running", "lease held");
    engine.close();

    clock.advance(Duration::from_secs(120));
    let engine = reopen(&path, &clock).await;
    assert_eq!(engine.drive_owner_done().await.unwrap(), 1);
    engine.close();
    let engine = reopen(&path, &clock).await;
    assert_eq!(engine.drive_owner_done().await.unwrap(), 0);
    for id in ["suite", "claimed"] {
        let runs = runs_of(&engine, id);
        assert_eq!(runs.len(), 1, "{id}");
        assert_eq!(runs[0].1, "succeeded", "{id}");
        let detail = engine.run(&runs[0].0).unwrap().unwrap();
        assert_eq!(detail.outputs.len(), 1, "{id} wrote once");
    }
    assert_eq!(kanban_events(&engine), 2);
}

// Given a task to do at revision 0
// When the proposal of a workflow bound to it is accepted after the task was edited, and other
//   workflows name a task that is missing, an incident, already done, a stale revision, a
//   malformed binding, a task step, or a binding beside another subscription
// Then accepting activates nothing and says why; each other definition is refused before any
//   proposal
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_binding_is_checked_at_proposal_and_again_at_approval() {
    let (_dir, clock, engine) = fresh();
    let task = owner_task(&engine, &clock).await;
    let Proposal::Proposed { proposal, .. } = engine
        .propose_workflow(serde_json::to_vec(&done_workflow("late", &task, 0)).unwrap())
        .await
        .unwrap()
    else {
        panic!("refused");
    };
    let retitle = TaskEdit {
        title: Some("Changed before approval".into()),
        ..TaskEdit::default()
    };
    assert!(matches!(
        edit(&engine, &task, 0, retitle).await,
        Edit::Edited(_)
    ));
    let why = engine
        .accept_definition(&proposal, Vec::new())
        .await
        .unwrap()
        .unwrap_err();
    assert_eq!(why[0].code, "task_revision_changed", "{why:?}");
    assert!(engine.workflow("late").unwrap().is_none());

    let done = owner_task(&engine, &clock).await;
    assert!(matches!(finish(&engine, &done, 0).await, Finish::Done(_)));
    engine
        .store
        .execute_batch_for_test(
            "INSERT INTO task(id,title,description,kind,category,state,assignee_kind,assignee_id,creator_kind,evidence)
             VALUES ('incident-1','t','d','incident','workflow_failure','todo','persona','bosco','workflow_failure','[]')"
                .into(),
        )
        .await;
    let codes = |proposal: Proposal| match proposal {
        Proposal::Invalid(errors) => errors.into_iter().map(|e| e.code).collect::<Vec<_>>(),
        other => panic!("accepted: {other:?}"),
    };
    let mut creates = done_workflow("creates", &task, 1);
    creates["outputs"] = json!({});
    creates["steps"] = json!([{"id": "again", "task": {"create": {
        "assignee": "owner", "title": "'loop'", "category": "loop",
        "data": {"reference": "'r'"}}}}]);
    let mut creates_reading = creates.clone();
    creates_reading["steps"][0]["task"]["create"]["title"] = json!("event.payload.title");
    let mut beside = done_workflow("beside", &task, 1);
    beside["subscribe"] = json!([
        {"event": "kanban.owner_done@1", "task_id": task, "revision": 1},
        {"event": "owner.note@1"}
    ]);
    let mut on_note = done_workflow("on-note", &task, 1);
    on_note["subscribe"] = json!([{"event": "owner.note@1", "task_id": task, "revision": 1}]);
    let mut bare = done_workflow("bare", &task, 1);
    bare["subscribe"] = json!([{"event": "kanban.owner_done@1"}]);
    let mut reads = done_workflow("reads", &task, 1);
    reads["outputs"] = json!({"what": {"type": "string"}});
    reads["steps"] = json!([{"id": "what", "output": {"what": "event.payload.title"}}]);
    for (workflow, code) in [
        (done_workflow("missing", "task-none", 0), "unknown_task"),
        (
            done_workflow("incident", "incident-1", 0),
            "unsupported_task",
        ),
        (done_workflow("finished", &done, 1), "task_not_todo"),
        (done_workflow("stale", &task, 0), "task_revision_changed"),
        // No length cap (a workflow's task ids are long), but no control character either.
        (
            done_workflow("control", "task\u{7}", 0),
            "invalid_task_binding",
        ),
        (creates_reading, "event_schema_unavailable"),
        (beside, "task_binding_not_alone"),
        (on_note, "unexpected_task"),
        (bare, "invalid_task_binding"),
        (reads, "event_schema_unavailable"),
    ] {
        let found = codes(
            engine
                .propose_workflow(serde_json::to_vec(&workflow).unwrap())
                .await
                .unwrap(),
        );
        assert!(found.contains(&code.to_owned()), "{code}: {found:?}");
    }
    let mut negative = done_workflow("negative", &task, 1);
    negative["subscribe"][0]["revision"] = json!(-1);
    assert!(matches!(
        engine
            .propose_workflow(serde_json::to_vec(&negative).unwrap())
            .await
            .unwrap(),
        Proposal::Invalid(_)
    ));
    assert_eq!(
        count(
            &engine,
            "SELECT COUNT(*) FROM run_question WHERE state='pending'"
        ),
        0
    );
    assert_eq!(kanban_events(&engine), 0);
    // A literal task step on a payload-less trigger is accepted: no expression reads the event.
    assert!(matches!(
        engine
            .propose_workflow(serde_json::to_vec(&creates).unwrap())
            .await
            .unwrap(),
        Proposal::Proposed { .. }
    ));
}
