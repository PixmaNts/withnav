use super::*;
use crate::demo;
use crate::run::ClaimToken;
use crate::store::runs::FinishOutcome;
use crate::test_support::clock::ControlledClock;
use assistant_api::web::{
    FinishedRun, Graph, GraphEdge, GraphNode, KindRef, OutputDeclaration, RunItem, RunOutput,
    RunQuery, WorkflowItem, WorkflowQuery,
};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// 2026-12-09 10:00 in Paris (UTC+1), outside quiet hours.
fn morning() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_796_806_800)
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

/// A demo home seeded once, then opened for reading.
fn seeded() -> (tempfile::TempDir, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    std::fs::write(demo::marker(&path), "demo\n").unwrap();
    let report = runtime().block_on(demo::seed(&path, morning())).unwrap();
    assert_eq!(report.tasks_created, 3);
    assert_eq!(
        (
            report.workflows_created,
            report.events_admitted,
            report.runs_finished
        ),
        (2, 1, 2)
    );
    (dir, Engine::open(&path).unwrap())
}

fn counts(engine: &Engine) -> (usize, usize) {
    (
        engine.tasks(&TaskQuery::default()).unwrap().items.len(),
        engine.cards(&CardQuery::default()).unwrap().items.len(),
    )
}

fn ids(page: &Page<TaskItem>) -> Vec<&str> {
    page.items.iter().map(|t| t.id.as_str()).collect()
}

fn query(f: impl FnOnce(&mut TaskQuery)) -> TaskQuery {
    let mut query = TaskQuery::default();
    f(&mut query);
    query
}

#[test]
fn a_fresh_engine_lists_nothing_at_watermark_zero() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::open(dir.path().join("engine.db")).unwrap();
    let tasks = engine.tasks(&TaskQuery::default()).unwrap();
    assert!(tasks.items.is_empty());
    assert_eq!(tasks.next_cursor, None);
    assert_eq!(tasks.watermark, 0);
    let cards = engine.cards(&CardQuery::default()).unwrap();
    assert!(cards.items.is_empty());
    assert_eq!(engine.task("missing").unwrap(), None);
    assert_eq!(engine.card("missing").unwrap(), None);
}

#[test]
fn demo_seed_lists_its_tasks_newest_first_once_and_no_card() {
    let (dir, engine) = seeded();
    engine.close();
    let path = dir.path().join("engine.db");
    let again = runtime().block_on(demo::seed(&path, morning())).unwrap();
    assert_eq!(again, demo::DemoReport::default());
    let engine = Engine::open(&path).unwrap();
    let tasks = engine.tasks(&TaskQuery::default()).unwrap();
    assert_eq!(
        ids(&tasks),
        ["demo-task-parcel", "demo-task-insurance", "demo-task-edf"]
    );
    let edf = &tasks.items[2];
    assert_eq!(edf.state, "todo");
    assert_eq!(edf.revision, 0);
    assert_eq!(edf.source_label.as_deref(), Some(demo::DEMO_LABEL));
    assert_eq!(edf.provenance, assistant_api::web::Provenance::Workflow);
    assert_eq!(edf.due_at.as_deref(), Some("2026-12-12T09:00:00Z"));
    assert_eq!(
        tasks.items[1].provenance,
        assistant_api::web::Provenance::Owner
    );
    assert_eq!(
        tasks.items[0].assignee,
        assistant_api::web::Party {
            kind: "persona".into(),
            id: Some("shopper".into())
        }
    );
    // A demo home holds no card: a card only comes from a proposal.
    assert!(
        engine
            .cards(&CardQuery::default())
            .unwrap()
            .items
            .is_empty()
    );
    let detail = engine.task("demo-task-edf").unwrap().unwrap();
    assert_eq!(&detail.item, edf);
    assert_eq!(detail.data, Some(serde_json::json!({"demo": true})));
    assert!(detail.required_rights.is_empty() && detail.evidence.is_empty());
}

#[test]
fn filters_are_equality_on_list_fields() {
    let (_dir, engine) = seeded();
    let list = |q: TaskQuery| engine.tasks(&q).unwrap();
    assert_eq!(
        list(query(|q| q.state = Some("todo".into()))).items.len(),
        3
    );
    assert!(
        list(query(|q| q.state = Some("done".into())))
            .items
            .is_empty()
    );
    assert_eq!(
        ids(&list(query(|q| q.assignee = Some("owner".into())))),
        ["demo-task-insurance", "demo-task-edf"]
    );
    assert_eq!(
        ids(&list(
            query(|q| q.assignee = Some("persona:shopper".into()))
        )),
        ["demo-task-parcel"]
    );
    assert!(
        list(query(|q| q.assignee = Some("unassigned".into())))
            .items
            .is_empty()
    );
    assert_eq!(
        ids(&list(query(|q| q.category = Some("maison".into())))),
        ["demo-task-insurance"]
    );
    let pending = CardQuery {
        state: Some("pending".into()),
        ..CardQuery::default()
    };
    assert!(engine.cards(&pending).unwrap().items.is_empty());
    let expired = CardQuery {
        state: Some("expired".into()),
        ..CardQuery::default()
    };
    assert!(engine.cards(&expired).unwrap().items.is_empty());
}

#[test]
fn invalid_queries_name_every_bad_parameter() {
    let (_dir, engine) = seeded();
    let bad = query(|q| {
        q.state = Some("open".into());
        q.assignee = Some("persona:".into());
        q.category = Some(String::new());
        q.cursor = Some("01".into());
        q.limit = Some(201);
    });
    let Err(EngineError::Invalid(errors)) = engine.tasks(&bad) else {
        panic!("expected invalid");
    };
    let paths: Vec<_> = errors.iter().map(|e| e.path.as_str()).collect();
    assert_eq!(paths, ["state", "assignee", "category", "cursor", "limit"]);
    assert!(errors.iter().all(|e| e.code == "invalid_query"));
    for cursor in ["0", "-3", "x"] {
        let bad = CardQuery {
            cursor: Some(cursor.into()),
            limit: Some(0),
            ..CardQuery::default()
        };
        let Err(EngineError::Invalid(errors)) = engine.cards(&bad) else {
            panic!("expected invalid");
        };
        assert_eq!(errors.len(), 2);
    }
}

#[test]
fn keyset_pages_follow_the_creation_order_without_gaps() {
    let (_dir, engine) = seeded();
    let first = engine.tasks(&query(|q| q.limit = Some(2))).unwrap();
    assert_eq!(ids(&first), ["demo-task-parcel", "demo-task-insurance"]);
    let cursor = first.next_cursor.clone().expect("a second page");
    let second = engine
        .tasks(&query(|q| {
            q.limit = Some(2);
            q.cursor = Some(cursor);
        }))
        .unwrap();
    assert_eq!(ids(&second), ["demo-task-edf"]);
    assert_eq!(second.next_cursor, None);
    let exact = engine.tasks(&query(|q| q.limit = Some(3))).unwrap();
    assert_eq!(exact.next_cursor, None);
}

#[test]
fn reopening_shows_the_same_ids_and_revisions() {
    let (dir, engine) = seeded();
    let before = engine.tasks(&TaskQuery::default()).unwrap();
    let cards = engine.cards(&CardQuery::default()).unwrap();
    engine.close();
    let reopened = Engine::open(dir.path().join("engine.db")).unwrap();
    assert_eq!(reopened.tasks(&TaskQuery::default()).unwrap(), before);
    assert_eq!(reopened.cards(&CardQuery::default()).unwrap(), cards);
}

#[test]
fn seeding_an_unmarked_engine_is_refused_before_anything_is_opened_or_written() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let refused = runtime().block_on(demo::seed(&path, morning()));
    assert!(
        matches!(refused, Err(EngineError::NotDemo(_))),
        "{refused:?}"
    );
    assert!(!path.exists());
    // An existing engine without the marker keeps exactly its rows.
    Engine::open(&path).unwrap().close();
    let refused = runtime().block_on(demo::seed(&path, morning()));
    assert!(
        matches!(refused, Err(EngineError::NotDemo(_))),
        "{refused:?}"
    );
    let engine = Engine::open(&path).unwrap();
    assert_eq!(counts(&engine), (0, 0));
}

#[test]
fn an_open_engine_holds_its_file_against_seeding_and_a_second_open() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    std::fs::write(demo::marker(&path), "demo\n").unwrap();
    let engine = Engine::open(&path).unwrap();
    let refused = runtime().block_on(demo::seed(&path, morning()));
    assert!(matches!(refused, Err(EngineError::InUse(_))), "{refused:?}");
    assert!(
        refused
            .unwrap_err()
            .to_string()
            .contains("stop `assistant serve`")
    );
    assert!(matches!(Engine::open(&path), Err(EngineError::InUse(_))));
    assert_eq!(counts(&engine), (0, 0));
    // A clone keeps the file held; closing the last handle releases it at once.
    let clone = engine.clone();
    engine.close();
    assert!(matches!(Engine::open(&path), Err(EngineError::InUse(_))));
    clone.close();
    let report = runtime().block_on(demo::seed(&path, morning())).unwrap();
    assert_eq!(report.tasks_created, 3);
}

const MATIN: &str = "demo-releve-matin";
const WEEKEND: &str = "demo-releve-weekend";

fn workflow_ids(page: &Page<WorkflowItem>) -> Vec<&str> {
    page.items.iter().map(|w| w.id.as_str()).collect()
}

fn run_ids(page: &Page<RunItem>) -> Vec<&str> {
    page.items.iter().map(|r| r.id.as_str()).collect()
}

// Given the seeded demo workflows, then a legacy workflow whose stored definition is not the
//   canonical JSON its hash names, and one without an active version
// When the owner reads each one's stored definition
// Then a seeded one is its stored JSON object, its persona and version 1; the unknown, the
//   malformed and the inactive ones read as absent, never as a partial definition
#[test]
fn a_workflow_definition_reads_back_as_stored_or_not_at_all() {
    let (_dir, engine) = seeded();
    let read = engine.workflow_definition(MATIN).unwrap().unwrap();
    assert_eq!((read.persona.as_str(), read.version), ("budget", 1));
    assert_eq!(read.definition["id"], MATIN);
    assert_eq!(read.definition["steps"][0]["id"], "morning_check");
    let detail = engine.workflow(MATIN).unwrap().unwrap();
    let canonical = crate::store::demo::StoredDefinition::of(MATIN, &read.definition).unwrap();
    assert_eq!(detail.definition_hash, Some(canonical.hash));
    assert!(engine.workflow_definition("absent").unwrap().is_none());
    runtime().block_on(
        engine.store.execute_batch_for_test(
            "INSERT INTO definition_version(target_kind,target_id,version,content_hash,definition)
           VALUES ('workflow','legacy',1,'fixture','{\"id\": \"legacy\"}'),
                  ('workflow','listy',1,'fixture','[1]');
         INSERT INTO workflow(id,mode,state,active_version) VALUES
           ('legacy','parallel','enabled',1),('listy','parallel','enabled',1),
           ('inactive','parallel','disabled',NULL);"
                .into(),
        ),
    );
    for id in ["legacy", "listy", "inactive"] {
        assert!(engine.workflow_definition(id).unwrap().is_none(), "{id}");
    }
    assert!(
        engine
            .workflow("legacy")
            .unwrap()
            .unwrap()
            .item
            .persona
            .is_none()
    );
}

fn runs(f: impl FnOnce(&mut RunQuery)) -> RunQuery {
    let mut query = RunQuery::default();
    f(&mut query);
    query
}

#[test]
fn workflows_read_with_a_sentence_and_a_graph_from_their_pinned_definition() {
    let (_dir, engine) = seeded();
    let page = engine.workflows(&WorkflowQuery::default()).unwrap();
    assert_eq!(workflow_ids(&page), [WEEKEND, MATIN]);
    assert_eq!(page.next_cursor, None);
    assert_eq!(page.watermark, 0);
    let matin = &page.items[1];
    assert_eq!(
        matin,
        &WorkflowItem {
            id: MATIN.into(),
            state: "enabled".into(),
            mode: "parallel".into(),
            active_version: Some(1),
            persona: Some("budget".into()),
            subscriptions: vec![KindRef {
                kind: "demo.reading".into(),
                version: 1
            }],
            sentence: Some(
                "Quand un événement demo.reading@1 arrive : écrit morning = dates.hour(now) < 12."
                    .into()
            ),
            failure_streak: 0,
            clock: None,
            cron: None,
            owner_done: None,
        }
    );
    assert_eq!(
        page.items[0].sentence.as_deref(),
        Some("Quand un événement demo.reading@1 arrive : écrit weekend = dates.weekday(now) >= 5.")
    );
    let detail = engine.workflow(MATIN).unwrap().unwrap();
    assert_eq!(&detail.item, matin);
    assert_eq!(detail.definition_hash.as_ref().unwrap().len(), 64);
    assert_eq!(
        detail.graph,
        Some(Graph {
            nodes: vec![
                GraphNode {
                    id: "event".into(),
                    kind: "trigger".into(),
                    label: "demo.reading@1".into()
                },
                GraphNode {
                    id: "morning_check".into(),
                    kind: "output".into(),
                    label: "morning = dates.hour(now) < 12".into()
                },
            ],
            edges: vec![GraphEdge {
                from: "event".into(),
                to: "morning_check".into(),
                label: None
            }],
        })
    );
    assert_eq!(
        detail.outputs,
        [OutputDeclaration {
            name: "morning".into(),
            kind: "boolean".into()
        }]
    );
    assert_eq!(engine.workflow("missing").unwrap(), None);
}

#[test]
fn runs_list_by_workflow_and_state_and_each_shows_its_path_and_outputs() {
    let (_dir, engine) = seeded();
    let all = engine.runs(&RunQuery::default()).unwrap();
    let matin_run = format!("event:1:{MATIN}");
    let weekend_run = format!("event:1:{WEEKEND}");
    assert_eq!(run_ids(&all), [weekend_run.as_str(), matin_run.as_str()]);
    assert_eq!(all.watermark, 0);
    let only = engine
        .runs(&runs(|q| q.workflow = Some(MATIN.into())))
        .unwrap();
    assert_eq!(run_ids(&only), [matin_run.as_str()]);
    let succeeded = engine
        .runs(&runs(|q| q.state = Some("succeeded".into())))
        .unwrap();
    assert_eq!(succeeded.items.len(), 2);
    let failed = engine
        .runs(&runs(|q| q.state = Some("failed".into())))
        .unwrap();
    assert!(failed.items.is_empty());
    let item = RunItem {
        id: matin_run.clone(),
        workflow_id: MATIN.into(),
        definition_version: Some(1),
        state: "succeeded".into(),
        event_kind: Some("demo.reading@1".into()),
        occurred_at: Some("2026-12-07T08:30:00Z".into()),
        finished_at: Some("2026-12-09T09:00:00Z".into()),
        failure_cause: None,
        cancel_requested: false,
        stalled: false,
        detail_erased_at: None,
    };
    assert_eq!(all.items[1], item);
    let detail = engine.run(&matin_run).unwrap().unwrap();
    assert_eq!(detail.item, item);
    let path: Vec<_> = detail
        .path
        .iter()
        .map(|s| (s.node_id.as_str(), s.iteration, s.duration_ms.is_some()))
        .collect();
    assert_eq!(path, [("morning_check", 0, true)]);
    assert!(!detail.truncated);
    assert_eq!(
        detail.outputs,
        [RunOutput {
            name: "morning".into(),
            value: serde_json::json!(true),
            triggering_time: "2026-12-07T08:30:00Z".into(),
            provenance: assistant_api::web::Provenance::External,
        }]
    );
    assert!(detail.effects.is_empty());
    let weekend = engine.run(&weekend_run).unwrap().unwrap();
    assert_eq!(weekend.outputs[0].name, "weekend");
    assert_eq!(weekend.outputs[0].value, serde_json::json!(false));
    assert_eq!(engine.run("missing").unwrap(), None);
}

#[test]
fn workflow_and_run_pages_follow_the_creation_order_and_refuse_bad_parameters() {
    let (_dir, engine) = seeded();
    let first = engine
        .workflows(&WorkflowQuery {
            limit: Some(1),
            cursor: None,
        })
        .unwrap();
    assert_eq!(workflow_ids(&first), [WEEKEND]);
    let rest = engine
        .workflows(&WorkflowQuery {
            limit: Some(1),
            cursor: first.next_cursor.clone(),
        })
        .unwrap();
    assert_eq!(workflow_ids(&rest), [MATIN]);
    assert_eq!(rest.next_cursor, None);
    let first = engine.runs(&runs(|q| q.limit = Some(1))).unwrap();
    let rest = engine
        .runs(&runs(|q| {
            q.limit = Some(1);
            q.cursor = first.next_cursor.clone();
        }))
        .unwrap();
    assert_eq!(run_ids(&rest), [format!("event:1:{MATIN}").as_str()]);
    let paths = |error: EngineError| match error {
        EngineError::Invalid(errors) => errors.into_iter().map(|e| e.path).collect::<Vec<_>>(),
        other => panic!("{other:?}"),
    };
    let bad = engine
        .runs(&RunQuery {
            workflow: Some(String::new()),
            state: Some("open".into()),
            cursor: Some("x".into()),
            limit: Some(0),
        })
        .unwrap_err();
    assert_eq!(paths(bad), ["workflow", "state", "cursor", "limit"]);
    let bad = engine
        .workflows(&WorkflowQuery {
            cursor: Some("-1".into()),
            limit: Some(201),
        })
        .unwrap_err();
    assert_eq!(paths(bad), ["cursor", "limit"]);
}

#[test]
fn reopening_shows_the_same_workflows_runs_and_outputs() {
    let (dir, engine) = seeded();
    let workflows = engine.workflows(&WorkflowQuery::default()).unwrap();
    let detail = engine.workflow(MATIN).unwrap();
    let all = engine.runs(&RunQuery::default()).unwrap();
    let run = engine.run(&format!("event:1:{MATIN}")).unwrap();
    engine.close();
    let reopened = Engine::open(dir.path().join("engine.db")).unwrap();
    assert_eq!(
        reopened.workflows(&WorkflowQuery::default()).unwrap(),
        workflows
    );
    assert_eq!(reopened.workflow(MATIN).unwrap(), detail);
    assert_eq!(reopened.runs(&RunQuery::default()).unwrap(), all);
    assert_eq!(reopened.run(&format!("event:1:{MATIN}")).unwrap(), run);
}

#[test]
fn an_empty_store_has_no_finished_run_and_no_finished_sequence() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::open(dir.path().join("engine.db")).unwrap();
    assert_eq!(engine.latest_finished_sequence().unwrap(), None);
    assert!(engine.finished_runs_after(None, 10).unwrap().is_empty());
    assert!(engine.finished_runs_after(Some(0), 10).unwrap().is_empty());
}

#[test]
fn finished_runs_come_back_in_finishing_order_past_the_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let clock = ControlledClock::new(morning());
    let engine = Engine::open_with_clock(&path, Arc::new(clock.clone())).unwrap();
    runtime().block_on(async {
        engine
            .store
            .execute_batch_for_test(
                "INSERT INTO definition_version VALUES ('workflow','wf',1,'fixture','{}');
                 INSERT INTO workflow(id,mode,state,active_version) VALUES ('wf','parallel','enabled',1);
                 INSERT INTO run(id,workflow_id,definition_version,state,admission_sequence,claim_owner,claim_generation,claim_expiry,next_node,remaining_allowance_ms)
                   VALUES
                     ('admitted-first','wf',1,'running',1,'w',1,9999999999999,'done',50),
                     ('admitted-second','wf',1,'running',2,'w',1,9999999999999,'done',50),
                     ('admitted-third','wf',1,'running',3,'w',1,9999999999999,'done',50),
                     ('still-running','wf',1,'running',4,'w',1,9999999999999,'done',50);"
                    .into(),
            )
            .await;
        let finish = |id: &str, outcome| {
            engine.store.finish_run(
                ClaimToken::new(id.into(), "w".into(), 1).unwrap(),
                outcome,
                "done".into(),
                0,
                "coordinator".into(),
                engine.clock.clone(),
            )
        };
        finish("admitted-second", FinishOutcome::Succeeded)
            .await
            .unwrap();
        clock.advance(Duration::from_secs(60));
        finish("admitted-first", FinishOutcome::Failed)
            .await
            .unwrap();
        clock.advance(Duration::from_secs(60));
        finish("admitted-third", FinishOutcome::TimedOut)
            .await
            .unwrap();
    });

    let ids =
        |runs: &[FinishedRun]| -> Vec<String> { runs.iter().map(|run| run.id.clone()).collect() };
    let all = engine.finished_runs_after(None, 10).unwrap();
    assert_eq!(
        ids(&all),
        ["admitted-second", "admitted-first", "admitted-third"]
    );
    assert_eq!(
        all,
        [
            FinishedRun {
                id: "admitted-second".into(),
                workflow_id: "wf".into(),
                state: "succeeded".into(),
                failure_cause: None,
                finished_at: Some("2026-12-09T09:00:00Z".into()),
                finished_sequence: 1,
            },
            FinishedRun {
                id: "admitted-first".into(),
                workflow_id: "wf".into(),
                state: "failed".into(),
                failure_cause: Some("failure".into()),
                finished_at: Some("2026-12-09T09:01:00Z".into()),
                finished_sequence: 2,
            },
            FinishedRun {
                id: "admitted-third".into(),
                workflow_id: "wf".into(),
                state: "timed_out".into(),
                failure_cause: Some("timeout".into()),
                finished_at: Some("2026-12-09T09:02:00Z".into()),
                finished_sequence: 3,
            },
        ]
    );
    assert!(all.iter().all(|run| run.id != "still-running"));
    assert_eq!(engine.latest_finished_sequence().unwrap(), Some(3));

    let after_one = engine.finished_runs_after(Some(1), 10).unwrap();
    assert_eq!(ids(&after_one), ["admitted-first", "admitted-third"]);
    assert!(engine.finished_runs_after(Some(3), 10).unwrap().is_empty());
    assert_eq!(
        ids(&engine.finished_runs_after(None, 2).unwrap()),
        ["admitted-second", "admitted-first"]
    );
    assert_eq!(
        ids(&engine.finished_runs_after(Some(1), 1).unwrap()),
        ["admitted-first"]
    );
    for limit in [0, 501] {
        assert!(matches!(
            engine.finished_runs_after(None, limit),
            Err(EngineError::Invalid(_))
        ));
    }
}

#[test]
fn stalled_runs_lists_only_running_runs_past_the_claim_grace() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let clock = ControlledClock::new(morning());
    let engine = Engine::open_with_clock(&path, Arc::new(clock)).unwrap();
    let now = 1_796_806_800_000_i64;
    runtime().block_on(engine.store.execute_batch_for_test(format!(
        "INSERT INTO definition_version VALUES ('workflow','wf',1,'fixture','{{}}');
         INSERT INTO workflow(id,mode,state,active_version) VALUES ('wf','parallel','enabled',1);
         INSERT INTO run(id,workflow_id,definition_version,state,admission_sequence,claim_owner,claim_generation,claim_expiry,remaining_allowance_ms)
           VALUES
             ('six','wf',1,'running',1,'w',1,{six},60000),
             ('four','wf',1,'running',2,'w',1,{four},60000),
             ('waiting','wf',1,'waiting',3,'w',1,{waiting},60000),
             ('reclaimed','wf',1,'running',4,'w',1,{reclaimed},60000),
             ('unclaimed','wf',1,'running',5,NULL,1,NULL,60000);",
        six = now - 6 * 60 * 1000,
        four = now - 4 * 60 * 1000,
        waiting = now - 10 * 60 * 1000,
        reclaimed = now + 60 * 1000,
    )));
    let stalled = engine.stalled_runs().unwrap();
    assert_eq!(
        stalled
            .iter()
            .map(|run| (run.id.as_str(), run.workflow_id.as_str(), run.claim_expiry))
            .collect::<Vec<_>>(),
        [
            ("six", "wf", Some(now - 6 * 60 * 1000)),
            ("unclaimed", "wf", None),
        ]
    );
}

#[test]
fn run_items_and_details_mark_only_stalled_runs() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let clock = ControlledClock::new(morning());
    let engine = Engine::open_with_clock(&path, Arc::new(clock)).unwrap();
    let now = 1_796_806_800_000_i64;
    runtime().block_on(engine.store.execute_batch_for_test(format!(
        "INSERT INTO definition_version VALUES ('workflow','wf',1,'fixture','{{}}');
         INSERT INTO workflow(id,mode,state,active_version) VALUES ('wf','parallel','enabled',1);
         INSERT INTO run(id,workflow_id,definition_version,state,admission_sequence,claim_owner,claim_generation,claim_expiry,remaining_allowance_ms)
           VALUES
             ('six','wf',1,'running',1,'w',1,{six},60000),
             ('four','wf',1,'running',2,'w',1,{four},60000),
             ('waiting','wf',1,'waiting',3,'w',1,{waiting},60000),
             ('reclaimed','wf',1,'running',4,'w',1,{reclaimed},60000),
             ('unclaimed','wf',1,'running',5,NULL,1,NULL,60000);",
        six = now - 6 * 60 * 1000,
        four = now - 4 * 60 * 1000,
        waiting = now - 10 * 60 * 1000,
        reclaimed = now + 60 * 1000,
    )));
    let running = engine
        .runs(&RunQuery {
            state: Some("running".into()),
            ..RunQuery::default()
        })
        .unwrap();
    let flag = |id: &str| {
        running
            .items
            .iter()
            .find(|run| run.id == id)
            .unwrap()
            .stalled
    };
    assert!(flag("six"));
    assert!(!flag("four"));
    assert!(!flag("reclaimed"));
    assert!(flag("unclaimed"));
    assert!(engine.run("six").unwrap().unwrap().item.stalled);
    assert!(!engine.run("four").unwrap().unwrap().item.stalled);
    assert!(!engine.run("waiting").unwrap().unwrap().item.stalled);
}

#[test]
fn a_long_path_is_bounded_and_marked_truncated() {
    let (_dir, engine) = seeded();
    let run = format!("event:1:{MATIN}");
    runtime().block_on(engine.store.execute_batch_for_test(format!(
        "INSERT INTO node_result(run_id,node_id,iteration)
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<205)
         SELECT '{run}','more',i FROM n"
    )));
    let detail = engine.run(&run).unwrap().unwrap();
    assert_eq!(detail.path.len(), 200);
    assert!(detail.truncated);
    assert_eq!(detail.path[0].node_id, "morning_check");
    assert_eq!(detail.path[199].iteration, 199);
}
