//! Workflows compose `task` steps with any trigger: a clock, a schedule or a webhook carries no
//! payload, yet a literal task or a task built from an earlier step runs there. A `find` exposes
//! the revision it read so an `update` never overwrites a concurrent change, and a created task
//! carries a controlled literal assignee.

use super::branch::fresh;
use super::*;
use crate::ports::transform::TransformReply;
use crate::test_support::ports::ScriptedTransforms;
use bosco_core::api::web::TaskDetail;

fn clock_at(hour: u8) -> String {
    format!("2026-12-09T{hour:02}:00:00+01:00")
}

fn clock_workflow(id: &str, steps: Value, outputs: Value) -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "clock.once@1", "at": clock_at(11)}],
        "limits": {"allowance_s": 60}, "outputs": outputs, "steps": steps
    })
}

async fn wake(engine: &Engine, clock: &ControlledClock) -> Vec<(String, String)> {
    clock.advance(Duration::from_secs(2 * 3600));
    engine.wake_due_clocks().await.unwrap();
    engine
        .runs(&RunQuery::default())
        .unwrap()
        .items
        .into_iter()
        .map(|r| (r.id, r.state))
        .collect()
}

// Given a clock workflow with a literal task assigned to a served persona
// When the instant comes and its run completes
// Then one todo task exists with that assignee, a fixed title and data, provenance `workflow`
//   (nothing came from an event), and the create step exposes task_id and revision 0
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_literal_task_on_the_clock_is_assigned_to_a_known_persona_and_is_not_outside_text() {
    let (_dir, clock, engine) = fresh();
    let flow = clock_workflow(
        "clock-task",
        json!([
            {"id": "make", "task": {"create": {
                "assignee": "persona:shopper", "title": "'Rappel'", "category": "ops",
                "data": {"note": "'fixe'"}}}},
            {"id": "remember", "output": {"created": "make.task_id", "revision": "make.revision"}}
        ]),
        json!({"created": {"type": "string"}, "revision": {"type": "integer"}}),
    );
    propose(&engine, &flow, true).await;
    let runs = wake(&engine, &clock).await;
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].1, "succeeded");
    let detail = engine.run(&runs[0].0).unwrap().unwrap();
    let created = detail.outputs.iter().find(|o| o.name == "created").unwrap();
    let TaskDetail { item, data, .. } = engine
        .task(created.value.as_str().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(item.title, "Rappel");
    assert_eq!(item.state, "todo");
    assert_eq!(
        (item.assignee.kind.as_str(), item.assignee.id.as_deref()),
        ("persona", Some("shopper"))
    );
    assert_eq!(item.provenance, Provenance::Workflow);
    assert_eq!(data, Some(json!({"note": "fixe"})));
    assert_eq!(
        detail
            .outputs
            .iter()
            .find(|o| o.name == "revision")
            .unwrap()
            .value,
        json!(0)
    );
}

// Given a clock workflow whose first step creates task A and whose second creates B after A
// When the run completes
// Then both tasks exist and B exposes A's id, title and state as its predecessor
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_step_creates_a_task_after_an_earlier_step_task() {
    let (_dir, clock, engine) = fresh();
    let flow = clock_workflow(
        "chained-tasks",
        json!([
            {"id": "first", "task": {"create": {
                "assignee": "persona:shopper", "title": "'Première'", "category": "ops", "data": {}}}},
            {"id": "second", "task": {"create": {
                "assignee": "persona:shopper", "title": "'Seconde'", "category": "ops", "data": {},
                "after": ["first.task_id"]}}},
            {"id": "remember", "output": {"first": "first.task_id", "second": "second.task_id"}}
        ]),
        json!({"first": {"type": "string"}, "second": {"type": "string"}}),
    );
    propose(&engine, &flow, true).await;
    let runs = wake(&engine, &clock).await;
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].1, "succeeded");
    let detail = engine.run(&runs[0].0).unwrap().unwrap();
    let output = |name: &str| {
        detail
            .outputs
            .iter()
            .find(|o| o.name == name)
            .unwrap()
            .value
            .as_str()
            .unwrap()
            .to_owned()
    };
    let first = output("first");
    let second = output("second");
    let dependent = engine.task(&second).unwrap().unwrap();
    assert_eq!(dependent.item.after.len(), 1);
    assert_eq!(
        (
            dependent.item.after[0].id.as_str(),
            dependent.item.after[0].title.as_str(),
            dependent.item.after[0].state.as_str(),
        ),
        (first.as_str(), "Première", "todo")
    );
}

// Given a waiting task and a clock workflow that finds it, then closes it with the revision it
//   read; and a second workflow that quotes a revision that no longer matches
// When both run
// Then the first closes the task at its next revision; the second fails `task_revision_changed`
//   on the update node and leaves the task untouched
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn find_exposes_its_revision_and_a_stale_update_is_refused_without_overwriting() {
    let (_dir, clock, engine) = fresh();
    engine
        .store
        .execute_batch_for_test(
            "INSERT INTO task(id,title,description,kind,category,state,assignee_kind,creator_kind,required_rights,evidence)
             VALUES ('t-a','Facture A','','task','rapport-a','waiting','owner','owner','[]','[]'),
                    ('t-b','Facture B','','task','rapport-b','waiting','owner','owner','[]','[]');"
                .into(),
        )
        .await;
    let close = |id: &str, category: &str, revision: &str| {
        clock_workflow(
            id,
            json!([
                {"id": "found", "task": {"find": {"category": category, "state": "'waiting'"}}},
                {"id": "close", "task": {"update": "found.task_id", "state": "'done'", "revision": revision}},
                {"id": "mark", "output": {"closed": "True"}}
            ]),
            json!({"closed": {"type": "boolean"}}),
        )
    };
    for (id, category, revision) in [
        ("close-ok", "'rapport-a'", "found.revision"),
        ("close-stale", "'rapport-b'", "9"),
    ] {
        let flow = close(id, category, revision);
        let proposal = engine
            .propose_workflow(serde_json::to_vec(&flow).unwrap())
            .await
            .unwrap();
        let Proposal::Proposed { proposal, .. } = &proposal else {
            panic!("{id}: {proposal:?}");
        };
        engine
            .accept_definition(proposal, Vec::new())
            .await
            .unwrap()
            .unwrap();
    }

    clock.advance(Duration::from_secs(2 * 3600));
    engine.wake_due_clocks().await.unwrap();
    let runs = engine
        .runs(&RunQuery::default())
        .unwrap()
        .items
        .into_iter()
        .map(|r| (r.workflow_id, r.state))
        .collect::<Vec<_>>();
    assert!(
        runs.iter()
            .any(|(w, state)| w == "close-ok" && state == "succeeded"),
        "{runs:?}"
    );
    let mut stale_runs = engine
        .runs(&RunQuery {
            workflow: Some("close-stale".into()),
            ..RunQuery::default()
        })
        .unwrap()
        .items;
    let stale = stale_runs.remove(0);
    assert_eq!(stale.state, "failed");
    let detail = engine.run(&stale.id).unwrap().unwrap();
    assert_eq!(
        detail.path.last().unwrap().failure.as_deref(),
        Some("task_revision_changed")
    );
    let task = engine.task("t-a").unwrap().unwrap();
    assert_eq!(task.item.state, "done");
    assert_eq!(task.item.revision, 1);
    let untouched = engine.task("t-b").unwrap().unwrap();
    assert_eq!(untouched.item.state, "waiting");
    assert_eq!(untouched.item.revision, 0);
}

// Given a clock workflow that creates a task then closes it with the creation revision
// When it runs
// Then the closing succeeds at revision 0, proving the created task's revision circulates
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_created_task_exposes_revision_zero_for_its_close() {
    let (_dir, clock, engine) = fresh();
    let flow = clock_workflow(
        "create-then-close",
        json!([
            {"id": "make", "task": {"create": {
                "assignee": "owner", "title": "'Titre'", "category": "ops", "data": {}}}},
            {"id": "close", "task": {"update": "make.task_id", "state": "'done'", "revision": "make.revision"}},
            {"id": "mark", "output": {"closed": "True"}}
        ]),
        json!({"closed": {"type": "boolean"}}),
    );
    propose(&engine, &flow, true).await;
    let runs = wake(&engine, &clock).await;
    assert_eq!(runs[0].1, "succeeded");
    let tasks = engine.tasks(&TaskQuery::default()).unwrap().items;
    assert_eq!(tasks.len(), 1);
    assert_eq!((tasks[0].state.as_str(), tasks[0].revision), ("done", 1));
}

// Given a clock workflow whose transform produces the title and count of a task it creates
// When the scripted worker returns the shaped fields and the run completes
// Then the created task holds the transformed title and data, assigned to the persona
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_transform_result_feeds_a_task_on_the_clock() {
    let (_dir, clock, engine) = fresh();
    let transforms = Arc::new(ScriptedTransforms::default());
    transforms.push_reply(TransformReply::Result(
        json!({"label": "Titre calculé", "count": 2}),
    ));
    engine.set_transform_runner(transforms.clone());
    let flow = clock_workflow(
        "shape-then-task",
        json!([
            {"id": "shape", "transform": {
                "program": "{'label': 'Titre calculé', 'count': 2}",
                "arguments": {},
                "result": {"label": {"type": "string"}, "count": {"type": "integer"}}
            }},
            {"id": "make", "task": {"create": {
                "assignee": "persona:shopper", "title": "shape.label", "category": "ops",
                "data": {"count": "shape.count"}}}}
        ]),
        json!({}),
    );
    propose(&engine, &flow, true).await;
    let runs = wake(&engine, &clock).await;
    assert_eq!(runs[0].1, "succeeded");
    let tasks = engine.tasks(&TaskQuery::default()).unwrap().items;
    assert_eq!(tasks.len(), 1);
    let TaskDetail { item, data, .. } = engine.task(&tasks[0].id).unwrap().unwrap();
    assert_eq!(item.title, "Titre calculé");
    assert_eq!(item.assignee.id.as_deref(), Some("shopper"));
    assert_eq!(data, Some(json!({"count": 2})));
    assert_eq!(transforms.calls(), 1);
}

// Given a task step whose literal assignee is not the owner nor a persona this host serves
// When a workflow is proposed
// Then it is refused with `unknown_assignee` and nothing is stored
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unknown_assignee_is_refused_before_any_proposal() {
    let (_dir, _clock, engine) = fresh();
    for assignee in ["persona:mails", "shopper"] {
        let mut flow = clock_workflow(
            "bad-assignee",
            json!([{"id": "make", "task": {"create": {
                "assignee": assignee, "title": "'Titre'", "category": "ops", "data": {}}}}]),
            json!({}),
        );
        flow["id"] = json!(format!("bad-{}", assignee.replace(':', "-")));
        let Proposal::Invalid(errors) = engine
            .propose_workflow(serde_json::to_vec(&flow).unwrap())
            .await
            .unwrap()
        else {
            panic!("{assignee}: accepted");
        };
        assert!(
            errors.iter().any(|e| e.code == "unknown_assignee"),
            "{assignee}: {errors:?}"
        );
    }
}

// Given a recurring schedule and a webhook source, each with a literal task step
// When their workflows are proposed
// Then both are accepted: neither trigger carries a payload and neither step reads one
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn literal_task_steps_are_accepted_on_a_cron_and_a_webhook_trigger() {
    let (_dir, _clock, engine) = fresh();
    let mut cron = clock_workflow(
        "cron-task",
        json!([{"id": "make", "task": {"create": {
            "assignee": "owner", "title": "'Récurrent'", "category": "ops", "data": {}}}}]),
        json!({}),
    );
    cron["subscribe"] =
        json!([{"event": "clock.cron@1", "expression": "0 14 * * *", "timezone": "Europe/Paris"}]);
    assert!(matches!(
        engine
            .propose_workflow(serde_json::to_vec(&cron).unwrap())
            .await
            .unwrap(),
        Proposal::Proposed { .. }
    ));

    const VERIFIER: &str = "1111111111111111111111111111111111111111111111111111111111111111";
    engine
        .provision_webhook("hook-task", VERIFIER, false)
        .await
        .unwrap();
    let mut hook = clock_workflow(
        "hook-task",
        json!([{"id": "make", "task": {"create": {
            "assignee": "owner", "title": "'Signal'", "category": "ops", "data": {}}}}]),
        json!({}),
    );
    hook["subscribe"] = json!([{"event": "webhook.wake@1", "source": "webhook", "generation": 1}]);
    assert!(matches!(
        engine
            .propose_workflow(serde_json::to_vec(&hook).unwrap())
            .await
            .unwrap(),
        Proposal::Proposed { .. }
    ));
}
