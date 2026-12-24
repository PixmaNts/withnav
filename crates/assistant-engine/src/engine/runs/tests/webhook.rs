//! Workflows woken by the home's webhook source: provisioned offline for one new workflow,
//! admitting only after the owner approves that workflow at the source's generation, with no
//! data, and never after the owner stops the source.

use std::sync::Mutex;

use super::branch::{fresh, reopen};
use super::*;
use crate::Permit;
use crate::engine::{WebhookEvent, WebhookProvisioned, WebhookStop};
use crate::ports::actuator::{Actuator, ActuatorFuture, EffectClass, EffectOutcome};
use crate::ports::tools::{PersonaTools, ToolAnswer, ToolDescription, ToolFailure, ToolRequest};

mod pause;

/// The verifier of the token the tests' source is provisioned with; the engine never sees a
/// token, only this digest.
const VERIFIER: &str = "1111111111111111111111111111111111111111111111111111111111111111";
const OTHER: &str = "2222222222222222222222222222222222222222222222222222222222222222";

/// A workflow `id` of Budget's, woken by the webhook source at `generation`, that writes the
/// hour it runs at.
fn wake_workflow(id: &str, generation: i64) -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "webhook.wake@1", "source": "webhook", "generation": generation}],
        "limits": {"allowance_s": 60},
        "outputs": {"hour": {"type": "integer"}},
        "steps": [{"id": "stamp", "output": {"hour": "dates.hour(now)"}}]
    })
}

fn event(id: &str, occurred: &str) -> Vec<u8> {
    json!({"id": id, "kind": "webhook.wake@1", "occurred": occurred, "payload": {}})
        .to_string()
        .into_bytes()
}

async fn provision(engine: &Engine, workflow: &str, verifier: &str, replace: bool) -> i64 {
    match engine
        .provision_webhook(workflow, verifier, replace)
        .await
        .unwrap()
    {
        WebhookProvisioned::Provisioned { generation } => generation,
        other => panic!("not provisioned: {other:?}"),
    }
}

async fn propose(engine: &Engine, definition: &Value) -> Box<assistant_api::web::CardItem> {
    match engine
        .propose_workflow(serde_json::to_vec(definition).unwrap())
        .await
        .unwrap()
    {
        Proposal::Proposed { card, .. } => card,
        Proposal::Invalid(errors) => panic!("refused: {errors:?}"),
    }
}

async fn refused(engine: &Engine, definition: &Value) -> Vec<String> {
    match engine
        .propose_workflow(serde_json::to_vec(definition).unwrap())
        .await
        .unwrap()
    {
        Proposal::Invalid(errors) => errors.into_iter().map(|e| e.code).collect(),
        Proposal::Proposed { .. } => panic!("proposed"),
    }
}

async fn approve(engine: &Engine, card: &assistant_api::web::CardItem) -> crate::CardAnswered {
    engine
        .answer_card(&card.id, &card.binding, "approve", Surface::Web)
        .await
        .unwrap()
}

/// A home whose webhook source is provisioned for `id` and whose owner approved it.
async fn approved_home(definition: &Value) -> (tempfile::TempDir, ControlledClock, Engine) {
    let (dir, clock, engine) = fresh();
    let id = definition["id"].as_str().unwrap();
    assert_eq!(provision(&engine, id, VERIFIER, false).await, 1);
    let card = propose(&engine, definition).await;
    assert!(matches!(
        approve(&engine, &card).await,
        crate::CardAnswered::Answered(_)
    ));
    (dir, clock, engine)
}

async fn send(engine: &Engine, verifier: &str, body: &[u8]) -> WebhookEvent {
    engine.admit_webhook(verifier, body).await.unwrap()
}

fn text(engine: &Engine, sql: &'static str) -> String {
    engine.store.text_for_test(sql).unwrap_or_default()
}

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

fn admitted(outcome: WebhookEvent) -> i64 {
    match outcome {
        WebhookEvent::Admitted { admission_id } => admission_id,
        other => panic!("not admitted: {other:?}"),
    }
}

// This exercises the current admission transaction, not a workflow pause barrier.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn webhook_insert_failure_rolls_back_event_and_run_before_retry() {
    for table in ["event", "run"] {
        let (_dir, _clock, engine) = approved_home(&wake_workflow("relance", 1)).await;
        engine
            .store
            .execute_batch_for_test(format!(
                "CREATE TRIGGER fail_admission BEFORE INSERT ON {table} \
                 BEGIN SELECT RAISE(ABORT, 'injected failure'); END;"
            ))
            .await;
        let body = event("e-1", "2026-12-09T09:00:00Z");
        assert!(engine.admit_webhook(VERIFIER, &body).await.is_err());
        assert_eq!(
            text(&engine, "SELECT CAST(COUNT(*) AS TEXT) FROM event"),
            "0"
        );
        assert!(runs_of(&engine, "relance").is_empty());

        engine
            .store
            .execute_batch_for_test("DROP TRIGGER fail_admission;".into())
            .await;
        let id = admitted(send(&engine, VERIFIER, &body).await);
        assert_eq!(
            send(&engine, VERIFIER, &body).await,
            WebhookEvent::Duplicate { admission_id: id }
        );
        assert_eq!(
            text(&engine, "SELECT CAST(COUNT(*) AS TEXT) FROM event"),
            "1"
        );
        assert_eq!(runs_of(&engine, "relance").len(), 1);
    }
}

// A table that is not the registered pause control is ignored by admission and the real webhook
// worker's claim: only `workflow_pause_control` is a barrier (see the `pause` module).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn synthetic_pause_control_is_ignored_by_webhook_admission_and_claim() {
    let (_dir, clock, engine) = approved_home(&wake_workflow("relance", 1)).await;
    engine.store.execute_batch_for_test(
        "CREATE TABLE candidate_pause (workflow_id TEXT PRIMARY KEY, paused INTEGER NOT NULL CHECK(paused IN (0,1))) STRICT;
         INSERT INTO candidate_pause VALUES ('relance', 1);".into(),
    ).await;
    let body = event("e-1", "2026-12-09T09:00:00Z");
    let id = admitted(send(&engine, VERIFIER, &body).await);
    assert_eq!(
        text(&engine, "SELECT CAST(COUNT(*) AS TEXT) FROM event"),
        "1"
    );
    let runs = runs_of(&engine, "relance");
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].1, "queued");
    assert_eq!(
        text(
            &engine,
            "SELECT CAST(COUNT(*) AS TEXT) FROM run r JOIN workflow w ON w.id=r.workflow_id WHERE r.workflow_id='relance' AND r.definition_version IS NOT NULL AND r.definition_version=w.active_version"
        ),
        "1"
    );
    assert_eq!(
        send(&engine, VERIFIER, &body).await,
        WebhookEvent::Duplicate { admission_id: id }
    );
    assert_eq!(
        text(&engine, "SELECT CAST(COUNT(*) AS TEXT) FROM event"),
        "1"
    );
    assert_eq!(runs_of(&engine, "relance"), runs);

    let run_id = runs[0].0.clone();
    let stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let observed = stopped.clone();
    let hook = move |id: &str, step: &str| {
        assert_eq!(id, run_id);
        assert_eq!(step, "stamp");
        observed.store(true, std::sync::atomic::Ordering::SeqCst);
        false
    };
    assert_eq!(
        crate::workers::drive::drain(
            &engine.store,
            Arc::new(clock),
            engine.ports(),
            &crate::workers::drive::WEBHOOK_SOURCES,
            &engine.rules(),
            None,
            Some(&hook),
        )
        .await
        .unwrap(),
        0
    );
    assert!(stopped.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(
        text(
            &engine,
            "SELECT CAST(paused AS TEXT) FROM candidate_pause WHERE workflow_id='relance'"
        ),
        "1"
    );
    assert_eq!(
        text(
            &engine,
            "SELECT CAST(COUNT(*) AS TEXT) FROM run WHERE workflow_id='relance' AND state='running' AND claim_owner='engine-driver' AND claim_generation>0 AND claim_expiry IS NOT NULL AND next_node='stamp'"
        ),
        "1"
    );
}

// A persona paused in a separate temporary home has an existing, distinct admission behavior.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn paused_persona_webhook_admission_remains_held_without_version() {
    let (_dir, clock, engine) = approved_home(&wake_workflow("relance", 1)).await;
    engine
        .store
        .execute_batch_for_test("UPDATE persona SET state='paused' WHERE id='budget';".into())
        .await;
    assert_eq!(
        text(&engine, "SELECT state FROM persona WHERE id='budget'"),
        "paused"
    );
    admitted(send(&engine, VERIFIER, &event("e-1", "2026-12-09T09:00:00Z")).await);
    assert_eq!(
        text(&engine, "SELECT CAST(COUNT(*) AS TEXT) FROM event"),
        "1"
    );
    let runs = runs_of(&engine, "relance");
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].1, "held");
    assert_eq!(
        text(
            &engine,
            "SELECT CAST(COUNT(*) AS TEXT) FROM run WHERE workflow_id='relance' AND state='held' AND definition_version IS NULL AND claim_owner IS NULL"
        ),
        "1"
    );
    assert_eq!(
        crate::workers::drive::drain(
            &engine.store,
            Arc::new(clock),
            engine.ports(),
            &crate::workers::drive::WEBHOOK_SOURCES,
            &engine.rules(),
            None,
            None,
        )
        .await
        .unwrap(),
        0
    );
    assert_eq!(runs_of(&engine, "relance"), runs);
    assert_eq!(
        text(
            &engine,
            "SELECT CAST(COUNT(*) AS TEXT) FROM run WHERE workflow_id='relance' AND state='held' AND definition_version IS NULL AND claim_owner IS NULL"
        ),
        "1"
    );
}

// Given a home where no webhook source was ever provisioned
// When a workflow subscribing to webhook.wake@1 is proposed and an event is sent
// Then the proposal is refused (the kind is not approved) and the event is unauthorized, with
//   nothing stored
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_provisioning_nothing_can_bind_or_wake() {
    let (_dir, _clock, engine) = fresh();
    let codes = refused(&engine, &wake_workflow("relance", 1)).await;
    assert!(
        codes.iter().any(|c| c == "unapproved_subscription"),
        "{codes:?}"
    );
    assert_eq!(
        send(&engine, VERIFIER, &event("e-1", "2026-12-09T09:00:00Z")).await,
        WebhookEvent::Unauthorized
    );
    assert_eq!(engine.webhook_source().unwrap(), None);
    assert_eq!(
        text(&engine, "SELECT CAST(COUNT(*) AS TEXT) FROM event"),
        "0"
    );
}

// Given a source provisioned for « relance »
// When events are sent before the proposal, before approval, then after it
// Then only after approval is an event admitted, with one queued run of « relance » that the
//   webhook worker drives, `now` the sender's time; the card says it may start many times and
//   carries no data; the same event again is the same admission and nothing new; other content
//   under the same id is a recorded conflict; a new id starts a second run
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_approved_source_wakes_its_one_workflow_each_time_without_data() {
    let (_dir, _clock, engine) = fresh();
    assert_eq!(provision(&engine, "relance", VERIFIER, false).await, 1);
    let first = event("e-1", "2026-12-09T09:00:00Z");
    assert_eq!(
        send(&engine, VERIFIER, &first).await,
        WebhookEvent::Unauthorized
    );
    let card = propose(&engine, &wake_workflow("relance", 1)).await;
    let sentence = &card.change.as_ref().unwrap().sentence;
    assert!(
        sentence.starts_with(
            "À chaque signal de la source webhook (génération 1), sans données ; peut démarrer plusieurs fois :"
        ),
        "{sentence}"
    );
    let status = engine.webhook_source().unwrap().unwrap();
    assert_eq!(
        (status.state.as_str(), status.approved, status.generation),
        ("active", false, 1)
    );
    assert_eq!(
        send(&engine, VERIFIER, &first).await,
        WebhookEvent::Unauthorized
    );
    assert!(matches!(
        approve(&engine, &card).await,
        crate::CardAnswered::Answered(_)
    ));
    assert!(engine.webhook_source().unwrap().unwrap().approved);

    let id = admitted(send(&engine, VERIFIER, &first).await);
    let runs = runs_of(&engine, "relance");
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].1, "queued", "never driven inside the admission");
    assert_eq!(
        text(
            &engine,
            "SELECT event_id || ' ' || kind || '@' || kind_version || ' ' || payload || ' ' || COALESCE(evidence,'-') || ' ' || trust FROM event"
        ),
        "e-1 webhook.wake@1 {} - external"
    );
    assert_eq!(engine.drive_webhook().await.unwrap(), 1);
    let detail = engine.run(&runs[0].0).unwrap().unwrap();
    assert_eq!(detail.item.state, "succeeded");
    assert_eq!(
        detail.outputs[0].value,
        json!(10),
        "now is the sender's time"
    );

    assert_eq!(
        send(&engine, VERIFIER, &first).await,
        WebhookEvent::Duplicate { admission_id: id }
    );
    assert_eq!(
        send(&engine, VERIFIER, &event("e-1", "2026-12-09T09:00:01Z")).await,
        WebhookEvent::Conflict
    );
    assert_eq!(
        text(&engine, "SELECT CAST(COUNT(*) AS TEXT) FROM event_conflict"),
        "1"
    );
    assert_eq!(runs_of(&engine, "relance").len(), 1);
    admitted(send(&engine, VERIFIER, &event("e-2", "2026-12-09T09:05:00Z")).await);
    assert_eq!(engine.drive_webhook().await.unwrap(), 1);
    assert_eq!(runs_of(&engine, "relance").len(), 2);
    assert_eq!(engine.webhook_source().unwrap().unwrap().events, 2);
}

// Given an approved source
// When requests carry another token, a body that is not a data-free wake, or bounds exceeded
// Then another token is unauthorized before its body is read; a new id of another kind, with a
//   payload or with evidence is refused with its reasons; a malformed envelope, an id too long
//   or not visible ASCII is malformed; nothing is stored for any of them
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_token_and_a_data_free_envelope_are_admitted() {
    let (_dir, _clock, engine) = approved_home(&wake_workflow("relance", 1)).await;
    let good = event("e-1", "2026-12-09T09:00:00Z");
    assert_eq!(
        send(&engine, OTHER, &good).await,
        WebhookEvent::Unauthorized
    );
    assert_eq!(
        send(&engine, OTHER, b"not json").await,
        WebhookEvent::Unauthorized,
        "an unknown token learns nothing about the body"
    );
    for body in [
        json!({"id": "x", "kind": "owner.note@1", "occurred": "2026-12-09T09:00:00Z", "payload": {}}),
        json!({"id": "x", "kind": "webhook.wake@1", "occurred": "2026-12-09T09:00:00Z", "payload": {"amount": 1}}),
        json!({"id": "x", "kind": "webhook.wake@1", "occurred": "2026-12-09T09:00:00Z", "payload": {}, "evidence": null}),
    ] {
        assert!(
            matches!(
                send(&engine, VERIFIER, body.to_string().as_bytes()).await,
                WebhookEvent::Invalid(_)
            ),
            "{body}"
        );
    }
    let long = "x".repeat(129);
    for body in [
        b"not json".to_vec(),
        br#"{"id":"x","kind":"webhook.wake@1","occurred":"2026-12-09T09:00:00Z","payload":{},"extra":1}"#.to_vec(),
        br#"{"id":"x","id":"y","kind":"webhook.wake@1","occurred":"2026-12-09T09:00:00Z","payload":{}}"#.to_vec(),
        event(&long, "2026-12-09T09:00:00Z"),
        event("with space", "2026-12-09T09:00:00Z"),
        event("x", "yesterday"),
    ] {
        assert_eq!(
            send(&engine, VERIFIER, &body).await,
            WebhookEvent::Malformed,
            "{}",
            String::from_utf8_lossy(&body)
        );
    }
    assert!(matches!(
        send(
            &engine,
            VERIFIER,
            &event(&"x".repeat(128), "2026-12-09T09:00:00Z")
        )
        .await,
        WebhookEvent::Admitted { .. }
    ));
    assert_eq!(
        text(&engine, "SELECT CAST(COUNT(*) AS TEXT) FROM event"),
        "1"
    );
    assert_eq!(
        text(
            &engine,
            "SELECT configuration FROM source WHERE id='webhook'"
        ),
        format!(
            r#"{{"generation":1,"kind":"webhook.wake@1","state":"active","verifier":"{VERIFIER}","workflow":"relance"}}"#
        ),
        "the verifier, generation, target and state only"
    );
}

// Given a source provisioned for « relance » at generation 1
// When workflows bound otherwise are proposed, and provisioning is repeated
// Then another workflow id, another generation, a second subscription and a missing generation
//   are refused; provisioning again without replacement, or for an existing workflow, changes
//   nothing
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_exact_target_at_its_generation_can_bind() {
    let (_dir, _clock, engine) = fresh();
    provision(&engine, "relance", VERIFIER, false).await;
    let codes = refused(&engine, &wake_workflow("autre", 1)).await;
    assert_eq!(codes, ["source_target_mismatch"]);
    let codes = refused(&engine, &wake_workflow("relance", 2)).await;
    assert_eq!(codes, ["source_generation_changed"]);
    let mut two = wake_workflow("relance", 1);
    two["subscribe"]
        .as_array_mut()
        .unwrap()
        .push(json!({"event": "owner.note@1"}));
    assert!(
        refused(&engine, &two)
            .await
            .contains(&"source_binding_not_alone".to_owned())
    );
    let mut bare = wake_workflow("relance", 1);
    bare["subscribe"][0]
        .as_object_mut()
        .unwrap()
        .remove("generation");
    assert!(
        refused(&engine, &bare)
            .await
            .contains(&"invalid_source_binding".to_owned())
    );
    assert_eq!(
        engine
            .provision_webhook("relance", OTHER, false)
            .await
            .unwrap(),
        WebhookProvisioned::Exists
    );
    let card = propose(&engine, &wake_workflow("relance", 1)).await;
    approve(&engine, &card).await;
    assert_eq!(
        engine
            .provision_webhook("relance", OTHER, true)
            .await
            .unwrap(),
        WebhookProvisioned::WorkflowExists
    );
    assert_eq!(engine.webhook_source().unwrap().unwrap().generation, 1);
}

// Given a pending card for « relance » at generation 1
// When the source is stopped, or replaced, before the owner approves
// Then the approval is invalidated and the card withdrawn: nothing is activated, and no event
//   is admitted
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stale_card_never_approves_a_stopped_or_replaced_source() {
    for replaced in [false, true] {
        let (_dir, _clock, engine) = fresh();
        provision(&engine, "relance", VERIFIER, false).await;
        let card = propose(&engine, &wake_workflow("relance", 1)).await;
        if replaced {
            assert_eq!(provision(&engine, "relance", OTHER, true).await, 2);
        } else {
            assert!(matches!(
                engine.stop_webhook(1).await.unwrap(),
                WebhookStop::Stopped(_)
            ));
        }
        assert!(
            matches!(
                approve(&engine, &card).await,
                crate::CardAnswered::Invalidated(_)
            ),
            "replaced: {replaced}"
        );
        assert!(engine.workflow("relance").unwrap().is_none());
        for verifier in [VERIFIER, OTHER] {
            assert_eq!(
                send(&engine, verifier, &event("e-1", "2026-12-09T09:00:00Z")).await,
                WebhookEvent::Unauthorized
            );
        }
    }
}

// Given an approved source with one event admitted and not yet driven
// When the owner stops it, then the host restarts, then the source is replaced offline
// Then the queued run still finishes; no new event and no duplicate acknowledgement is given
//   after the stop, nor after the restart; a stop naming another generation changes nothing;
//   the replacement's token admits nothing because the approval named generation 1
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_is_persisted_and_ends_every_acknowledgement() {
    let (dir, clock, engine) = approved_home(&wake_workflow("relance", 1)).await;
    let first = event("e-1", "2026-12-09T09:00:00Z");
    admitted(send(&engine, VERIFIER, &first).await);
    assert!(matches!(
        engine.stop_webhook(2).await.unwrap(),
        WebhookStop::GenerationChanged(source) if source.state == "active"
    ));
    let WebhookStop::Stopped(stopped) = engine.stop_webhook(1).await.unwrap() else {
        panic!("not stopped");
    };
    assert_eq!(
        (stopped.state.as_str(), stopped.approved),
        ("stopped", true)
    );
    assert!(matches!(
        engine.stop_webhook(1).await.unwrap(),
        WebhookStop::Stopped(_)
    ));
    assert_eq!(
        send(&engine, VERIFIER, &first).await,
        WebhookEvent::Unauthorized
    );
    assert_eq!(
        send(&engine, VERIFIER, &event("e-2", "2026-12-09T09:01:00Z")).await,
        WebhookEvent::Unauthorized
    );
    assert_eq!(
        engine.drive_webhook().await.unwrap(),
        1,
        "the admitted run ends"
    );

    engine.close();
    let engine = reopen(&dir.path().join("engine.db"), &clock).await;
    assert_eq!(engine.webhook_source().unwrap().unwrap().state, "stopped");
    assert_eq!(
        send(&engine, VERIFIER, &first).await,
        WebhookEvent::Unauthorized
    );

    assert_eq!(provision(&engine, "relance-2", OTHER, true).await, 2);
    for verifier in [VERIFIER, OTHER] {
        assert_eq!(
            send(&engine, verifier, &event("e-3", "2026-12-09T09:02:00Z")).await,
            WebhookEvent::Unauthorized
        );
    }
    let status = engine.webhook_source().unwrap().unwrap();
    assert_eq!(
        (
            status.state.as_str(),
            status.approved,
            status.workflow.as_str()
        ),
        ("active", false, "relance-2")
    );
    assert_eq!(runs_of(&engine, "relance").len(), 1);
}

// Given an approved source
// When the owner's stop and a new event race, many times over
// Then each event is either admitted before the stop (and then has its run) or refused; after
//   the stop, the same event is never acknowledged
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_racing_an_admission_never_lets_one_through_after_it() {
    for round in 0..8 {
        let (_dir, _clock, engine) = approved_home(&wake_workflow("relance", 1)).await;
        let body = event(&format!("e-{round}"), "2026-12-09T09:00:00Z");
        let (sent, stopped) = tokio::join!(send(&engine, VERIFIER, &body), engine.stop_webhook(1));
        assert!(matches!(stopped.unwrap(), WebhookStop::Stopped(_)));
        let events: i64 = text(&engine, "SELECT CAST(COUNT(*) AS TEXT) FROM event")
            .parse()
            .unwrap();
        match sent {
            WebhookEvent::Admitted { .. } => assert_eq!(events, 1),
            WebhookEvent::Unauthorized => assert_eq!(events, 0),
            other => panic!("{other:?}"),
        }
        assert_eq!(runs_of(&engine, "relance").len() as i64, events);
        assert_eq!(
            send(&engine, VERIFIER, &body).await,
            WebhookEvent::Unauthorized
        );
    }
}

// Given an approved source
// When the same event is sent concurrently, the engine restarts, and it is sent again
// Then exactly one event and one run exist, every answer names that admission, and the run left
//   queued at the restart is driven by the startup drain
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_and_restarted_duplicates_are_one_event() {
    let (dir, clock, engine) = approved_home(&wake_workflow("relance", 1)).await;
    let body = event("e-1", "2026-12-09T09:00:00Z");
    let (a, b, c) = tokio::join!(
        send(&engine, VERIFIER, &body),
        send(&engine, VERIFIER, &body),
        send(&engine, VERIFIER, &body)
    );
    let mut ids: Vec<i64> = [a, b, c]
        .into_iter()
        .map(|outcome| match outcome {
            WebhookEvent::Admitted { admission_id } | WebhookEvent::Duplicate { admission_id } => {
                admission_id
            }
            other => panic!("{other:?}"),
        })
        .collect();
    ids.dedup();
    assert_eq!(ids.len(), 1);
    engine.close();
    let engine = reopen(&dir.path().join("engine.db"), &clock).await;
    assert_eq!(
        send(&engine, VERIFIER, &body).await,
        WebhookEvent::Duplicate {
            admission_id: ids[0]
        }
    );
    assert_eq!(engine.drain_at_startup().await.unwrap(), 1);
    let runs = runs_of(&engine, "relance");
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].1, "succeeded");
}

/// A host offering Budget `catalogue/stock`, counting the calls it receives.
#[derive(Default)]
struct Stock {
    calls: Mutex<usize>,
}

impl Actuator for Stock {
    type Request = ToolRequest;
    type Response = ToolAnswer;
    type Error = ToolFailure;

    fn effect_class(&self, _: &ToolRequest) -> EffectClass {
        EffectClass::NonIdempotent
    }

    fn perform(&self, _: Permit, _: ToolRequest) -> ActuatorFuture<'_, ToolAnswer, ToolFailure> {
        Box::pin(async move {
            *self.calls.lock().unwrap() += 1;
            EffectOutcome::Succeeded(ToolAnswer {
                structured: Some(json!({"in_stock": true})),
                is_error: false,
            })
        })
    }
}

impl PersonaTools for Stock {
    fn describe(&self, persona: &str, server: &str, name: &str) -> Option<ToolDescription> {
        (persona == "budget" && server == "catalogue" && name == "stock").then(|| ToolDescription {
            input_schema: Some(
                json!({"type": "object", "properties": {"item": {"type": "string"}}}),
            ),
        })
    }
}

// Given an approved webhook workflow that reads its data with the catalogue tool
// When two events are admitted and the same one sent again, and the worker drives
// Then the tool is called exactly once per admitted event, with the workflow's own constant
//   argument, never with anything from the request
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_woken_workflow_reads_with_its_own_tool_once_per_event() {
    let (_dir, _clock, engine) = fresh();
    let tools = Arc::new(Stock::default());
    engine.set_tools(tools.clone());
    let mut definition = wake_workflow("stock", 1);
    definition["outputs"] = json!({"available": {"type": "boolean"}});
    definition["steps"] = json!([
        {"id": "stock", "tool": {"server": "catalogue", "name": "stock",
            "arguments": {"item": "'lampe'"}, "result": {"in_stock": {"type": "boolean"}}}},
        {"id": "say", "output": {"available": "stock.in_stock"}}
    ]);
    provision(&engine, "stock", VERIFIER, false).await;
    let card = propose(&engine, &definition).await;
    approve(&engine, &card).await;
    admitted(send(&engine, VERIFIER, &event("e-1", "2026-12-09T09:00:00Z")).await);
    admitted(send(&engine, VERIFIER, &event("e-2", "2026-12-09T09:00:00Z")).await);
    assert!(matches!(
        send(&engine, VERIFIER, &event("e-1", "2026-12-09T09:00:00Z")).await,
        WebhookEvent::Duplicate { .. }
    ));
    assert_eq!(engine.drive_webhook().await.unwrap(), 2);
    assert_eq!(engine.drive_webhook().await.unwrap(), 0);
    assert_eq!(*tools.calls.lock().unwrap(), 2);
    assert!(
        runs_of(&engine, "stock")
            .iter()
            .all(|(_, state)| state == "succeeded")
    );
}

// Given a source provisioned for « relance » and its card pending at generation 1
// When the source is replaced offline for the same, still uncreated, target before approval
// Then the stale card is refused at approval; a fresh proposal at generation 2 is approved and
//   only the new token admits. Once « relance » exists, a replacement targeting it is refused
//   before anything changes: the read check and the write agree, and the generation, the
//   verifier and the binding still admit as before
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_replacement_before_approval_needs_a_fresh_card_and_never_targets_a_created_workflow() {
    let (_dir, _clock, engine) = fresh();
    provision(&engine, "relance", VERIFIER, false).await;
    let stale = propose(&engine, &wake_workflow("relance", 1)).await;
    assert_eq!(
        engine.webhook_provision_refusal("relance", true).unwrap(),
        None
    );
    assert_eq!(provision(&engine, "relance", OTHER, true).await, 2);
    assert!(matches!(
        approve(&engine, &stale).await,
        crate::CardAnswered::Invalidated(_)
    ));
    assert!(engine.workflow("relance").unwrap().is_none());
    let fresh_card = propose(&engine, &wake_workflow("relance", 2)).await;
    assert!(matches!(
        approve(&engine, &fresh_card).await,
        crate::CardAnswered::Answered(_)
    ));
    assert_eq!(
        send(&engine, VERIFIER, &event("e-1", "2026-12-09T09:00:00Z")).await,
        WebhookEvent::Unauthorized
    );
    admitted(send(&engine, OTHER, &event("e-1", "2026-12-09T09:00:00Z")).await);

    assert_eq!(
        engine.webhook_provision_refusal("relance", true).unwrap(),
        Some(WebhookProvisioned::WorkflowExists)
    );
    assert_eq!(
        engine
            .provision_webhook("relance", VERIFIER, true)
            .await
            .unwrap(),
        WebhookProvisioned::WorkflowExists
    );
    let status = engine.webhook_source().unwrap().unwrap();
    assert_eq!(
        (
            status.generation,
            status.workflow.as_str(),
            status.state.as_str(),
            status.approved
        ),
        (2, "relance", "active", true)
    );
    assert!(matches!(
        send(&engine, OTHER, &event("e-1", "2026-12-09T09:00:00Z")).await,
        WebhookEvent::Duplicate { .. }
    ));
    admitted(send(&engine, OTHER, &event("e-2", "2026-12-09T09:00:00Z")).await);
    assert_eq!(
        send(&engine, VERIFIER, &event("e-3", "2026-12-09T09:00:00Z")).await,
        WebhookEvent::Unauthorized
    );
}

// Given a webhook workflow with a cap of one run per day
// When a first event is admitted, the same event is sent again, a new event arrives, and the
//   first event is sent again
// Then the first event's run reaches the cap; the new event is refused for now as unavailable
//   with nothing stored; both resends are still acknowledged as duplicates
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_webhook_workflow_at_its_daily_cap_refuses_new_events_but_keeps_duplicates() {
    let mut workflow = wake_workflow("relance", 1);
    workflow["limits"]["runs_per_day"] = json!(1);
    let (_dir, _clock, engine) = approved_home(&workflow).await;
    let body = event("e-1", "2026-12-09T09:00:00Z");
    let id = admitted(send(&engine, VERIFIER, &body).await);
    assert_eq!(
        send(&engine, VERIFIER, &body).await,
        WebhookEvent::Duplicate { admission_id: id }
    );
    assert_eq!(
        send(&engine, VERIFIER, &event("e-2", "2026-12-09T09:00:00Z")).await,
        WebhookEvent::Unavailable
    );
    assert_eq!(
        text(&engine, "SELECT CAST(COUNT(*) AS TEXT) FROM event"),
        "1"
    );
    assert_eq!(
        send(&engine, VERIFIER, &body).await,
        WebhookEvent::Duplicate { admission_id: id }
    );
}
