//! A paused workflow on the real webhook admission and claim paths, and what the owner is told
//! of it.

use super::*;
use crate::store::claim::Limits;
use crate::workers::drive::{LEASE_MS, WEBHOOK_SOURCES};

const PINNED_QUEUED: &str = "SELECT CAST(COUNT(*) AS TEXT) FROM run r JOIN workflow w ON w.id=r.workflow_id WHERE r.workflow_id='relance' AND r.state='queued' AND r.claim_owner IS NULL AND r.definition_version=w.active_version";
const EVENTS: &str = "SELECT CAST(COUNT(*) AS TEXT) FROM event";

async fn set_persona(engine: &Engine, state: &str) {
    engine
        .store
        .execute_batch_for_test(format!(
            "UPDATE persona SET state='{state}' WHERE id='budget';"
        ))
        .await;
}

async fn drain(engine: &Engine, clock: &ControlledClock) -> u64 {
    crate::workers::drive::drain(
        &engine.store,
        Arc::new(clock.clone()),
        engine.ports(),
        &WEBHOOK_SOURCES,
        None,
        None,
    )
    .await
    .unwrap()
}

async fn claim(engine: &Engine, clock: &ControlledClock) -> crate::store::claim::ClaimedRun {
    struct WebhookOnly;
    impl Limits for WebhookOnly {
        fn parallel_limit(&self, _: &str) -> Option<u32> {
            Some(1)
        }
        fn claims_source(&self, source: Option<&str>) -> bool {
            source == Some(crate::webhook::SOURCE)
        }
    }
    engine
        .store
        .claim_next(
            "worker".into(),
            LEASE_MS,
            Arc::new(clock.clone()),
            Arc::new(WebhookOnly),
        )
        .await
        .unwrap()
        .expect("claimed")
}

async fn pause(engine: &Engine, workflow: &str) -> assistant_api::web::WorkflowPause {
    engine.pause_workflow(workflow).await.unwrap().unwrap()
}

async fn resume(engine: &Engine, workflow: &str) -> assistant_api::web::WorkflowPause {
    engine.resume_workflow(workflow).await.unwrap().unwrap()
}

// Given an approved webhook workflow paused twice
// When a new event arrives, is sent again, the worker drains, the engine restarts, and the
//   workflow is resumed
// Then the event is stored as one queued run pinned to the active version; no drain claims it,
//   before or after the restart; after the resume the next drain drives it
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paused_workflow_keeps_new_events_pinned_and_unclaimed_across_a_restart() {
    let (dir, clock, engine) = approved_home(&wake_workflow("relance", 1)).await;
    let first = pause(&engine, "relance").await;
    assert_eq!(pause(&engine, "relance").await, first);
    let body = event("e-1", "2026-12-09T09:00:00Z");
    let id = admitted(send(&engine, VERIFIER, &body).await);
    assert_eq!(
        send(&engine, VERIFIER, &body).await,
        WebhookEvent::Duplicate { admission_id: id }
    );
    assert_eq!(text(&engine, PINNED_QUEUED), "1");
    assert_eq!(drain(&engine, &clock).await, 0);

    engine.close();
    let engine = reopen(&dir.path().join("engine.db"), &clock).await;
    assert_eq!(engine.drain_at_startup().await.unwrap(), 0);
    assert_eq!(drain(&engine, &clock).await, 0);
    assert!(engine.workflow_pause("relance").unwrap().unwrap().paused);

    assert!(!resume(&engine, "relance").await.paused);
    assert_eq!(drain(&engine, &clock).await, 1);
    assert_eq!(runs_of(&engine, "relance")[0].1, "succeeded");
}

// Given a paused workflow with a queued event and a waiting webhook worker
// When it is resumed
// Then the worker drives the run without the clock moving
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_resume_wakes_the_worker_for_what_waited() {
    let (_dir, _clock, engine) = approved_home(&wake_workflow("relance", 1)).await;
    pause(&engine, "relance").await;
    admitted(send(&engine, VERIFIER, &event("e-1", "2026-12-09T09:00:00Z")).await);
    let worker = tokio::spawn(engine.clone().run_webhook());
    resume(&engine, "relance").await;
    for _ in 0..200 {
        if runs_of(&engine, "relance")[0].1 == "succeeded" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    worker.abort();
    assert_eq!(runs_of(&engine, "relance")[0].1, "succeeded");
}

// Given a paused workflow whose persona is paused too
// When an event arrives, then the workflow is resumed while the persona stays paused, then the
//   persona resumes
// Then the event is a queued pinned run, never a held one; the resume says the persona still
//   holds it, and it is driven once both are active
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paused_persona_still_holds_what_a_resumed_workflow_queued() {
    let (_dir, clock, engine) = approved_home(&wake_workflow("relance", 1)).await;
    pause(&engine, "relance").await;
    set_persona(&engine, "paused").await;
    admitted(send(&engine, VERIFIER, &event("e-1", "2026-12-09T09:00:00Z")).await);
    assert_eq!(text(&engine, PINNED_QUEUED), "1");
    assert!(
        engine
            .workflow_pause("relance")
            .unwrap()
            .unwrap()
            .sentences
            .contains(
                &"Son persona est en pause : rien ne partira avant qu’il reprenne.".to_owned()
            )
    );
    resume(&engine, "relance").await;
    assert_eq!(drain(&engine, &clock).await, 0);
    set_persona(&engine, "enabled").await;
    assert_eq!(drain(&engine, &clock).await, 1);
}

// Given a webhook run claimed before the pause
// When the workflow is paused, the claim renewed, then left to expire and the worker drains
// Then the pause says the run goes on; the claim keeps its token and renews; expiry recovery
//   requeues the run, which is not claimed again while paused
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claim_taken_before_the_pause_keeps_its_token_and_its_requeue_waits() {
    let (_dir, clock, engine) = approved_home(&wake_workflow("relance", 1)).await;
    admitted(send(&engine, VERIFIER, &event("e-1", "2026-12-09T09:00:00Z")).await);
    let claimed = claim(&engine, &clock).await;
    let paused = pause(&engine, "relance").await;
    assert_eq!(
        paused.sentences,
        [
            "Aucune exécution n’attend la reprise.",
            "1 exécution(s) sont encore en cours."
        ]
    );
    engine
        .store
        .renew_claim(claimed.token.clone(), LEASE_MS, Arc::new(clock.clone()))
        .await
        .unwrap();
    clock.advance(Duration::from_millis(u64::try_from(LEASE_MS).unwrap() * 2));
    assert_eq!(drain(&engine, &clock).await, 0);
    assert_eq!(
        text(
            &engine,
            "SELECT state || ' ' || COALESCE(claim_owner,'-') || ' ' || claim_generation FROM run WHERE workflow_id='relance'"
        ),
        "queued - 1"
    );
    resume(&engine, "relance").await;
    assert_eq!(drain(&engine, &clock).await, 1);
}

// Given a webhook run claimed before the pause with a non-idempotent effect left dispatching
// When the workflow is paused and the claim expires
// Then expiry recovery still records the effect as unknown and stops the run
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_uncertain_effect_is_still_settled_while_paused() {
    let (_dir, clock, engine) = approved_home(&wake_workflow("relance", 1)).await;
    admitted(send(&engine, VERIFIER, &event("e-1", "2026-12-09T09:00:00Z")).await);
    claim(&engine, &clock).await;
    engine
        .store
        .execute_batch_for_test(
            "INSERT INTO effect(id,run_id,node_id,iteration,attempt,effect_class,state)
             SELECT 'effect', id, 'stamp', 0, 0, 'non_idempotent', 'dispatching' FROM run WHERE workflow_id='relance';"
                .into(),
        )
        .await;
    pause(&engine, "relance").await;
    clock.advance(Duration::from_millis(u64::try_from(LEASE_MS).unwrap() * 2));
    assert_eq!(drain(&engine, &clock).await, 0);
    assert_eq!(
        text(&engine, "SELECT state FROM effect WHERE id='effect'"),
        "unknown"
    );
    assert_eq!(
        text(&engine, "SELECT state FROM run WHERE workflow_id='relance'"),
        "stopped"
    );
}

// Given a paused workflow with 99 runs not finished
// When two new events arrive, then the first again
// Then the first is admitted, the second is refused for now with nothing stored, and the retry
//   of the first is still a duplicate
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_paused_backlog_admits_at_most_one_hundred_runs() {
    let (_dir, _clock, engine) = approved_home(&wake_workflow("relance", 1)).await;
    pause(&engine, "relance").await;
    engine
        .store
        .execute_batch_for_test(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<99)
             INSERT INTO run(id,workflow_id,state,admission_sequence) SELECT 'old-'||i,'relance','held',i FROM n;"
                .into(),
        )
        .await;
    let body = event("e-a", "2026-12-09T09:00:00Z");
    let id = admitted(send(&engine, VERIFIER, &body).await);
    assert_eq!(
        send(&engine, VERIFIER, &event("e-b", "2026-12-09T09:00:00Z")).await,
        WebhookEvent::Unavailable
    );
    assert_eq!(text(&engine, EVENTS), "1");
    assert_eq!(
        send(&engine, VERIFIER, &body).await,
        WebhookEvent::Duplicate { admission_id: id }
    );
}

// Given a paused workflow
// When the workflow is invalidated, then the source is stopped, then replaced
// Then a new event is refused for now while the workflow cannot pin a run, and unauthorized
//   once the source is stopped or replaced: nothing is stored
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pause_never_bypasses_the_workflow_source_or_generation_checks() {
    let (_dir, _clock, engine) = approved_home(&wake_workflow("relance", 1)).await;
    pause(&engine, "relance").await;
    engine
        .store
        .execute_batch_for_test("UPDATE workflow SET state='invalid' WHERE id='relance';".into())
        .await;
    assert_eq!(
        send(&engine, VERIFIER, &event("e-1", "2026-12-09T09:00:00Z")).await,
        WebhookEvent::Unavailable
    );
    engine
        .store
        .execute_batch_for_test("UPDATE workflow SET state='enabled' WHERE id='relance';".into())
        .await;
    assert!(matches!(
        engine.stop_webhook(1).await.unwrap(),
        WebhookStop::Stopped(_)
    ));
    assert_eq!(
        send(&engine, VERIFIER, &event("e-2", "2026-12-09T09:00:00Z")).await,
        WebhookEvent::Unauthorized
    );
    assert_eq!(provision(&engine, "relance-2", OTHER, true).await, 2);
    for verifier in [VERIFIER, OTHER] {
        assert_eq!(
            send(&engine, verifier, &event("e-3", "2026-12-09T09:00:00Z")).await,
            WebhookEvent::Unauthorized
        );
    }
    assert_eq!(text(&engine, EVENTS), "0");
    assert!(runs_of(&engine, "relance").is_empty());
}

fn workflow(id: &str, subscribe: serde_json::Value) -> serde_json::Value {
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [subscribe], "limits": {"allowance_s": 60},
        "outputs": {"seen": {"type": "boolean"}},
        "steps": [{"id": "seen", "output": {"seen": "True"}}]
    })
}

// Given approved workflows for each trigger: webhook, owner note, one-shot clock and cron with
//   policies once, all and skip
// When each is paused
// Then each says what becomes of its trigger's events, and an unknown workflow says nothing
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_pause_says_what_becomes_of_each_triggers_events() {
    let (_dir, _clock, engine) = approved_home(&wake_workflow("relance", 1)).await;
    let cron = |policy: &str| {
        workflow(
            policy,
            json!({"event": "clock.cron@1", "expression": "*/5 * * * *", "timezone": "UTC", "catch_up": policy}),
        )
    };
    for definition in [
        workflow("notes", json!({"event": "owner.note@1"})),
        workflow(
            "ponctuel",
            json!({"event": "clock.once@1", "at": "2026-12-09T11:00:00+01:00"}),
        ),
        cron("once"),
        cron("all"),
        cron("skip"),
    ] {
        let proposal = propose(&engine, &definition).await;
        approve(&engine, &proposal).await.unwrap();
    }
    for (id, sentence) in [
        (
            "relance",
            "Les nouveaux webhooks sont gardés en file, au plus 100 exécutions non terminées. Au-delà, l’expéditeur reçoit un refus temporaire.",
        ),
        ("notes", "Une note envoyée pendant la pause sera refusée."),
        (
            "ponctuel",
            "L'échéance ponctuelle passée pendant la pause s'exécutera une fois à la reprise.",
        ),
        (
            "once",
            "Les échéances du cron manquées seront rattrapées à la reprise selon catch_up (once : une seule exécution).",
        ),
        (
            "all",
            "Les échéances du cron manquées seront rattrapées à la reprise selon catch_up (all : chaque échéance manquée, dans la limite habituelle).",
        ),
        (
            "skip",
            "Les échéances du cron manquées seront rattrapées à la reprise selon catch_up (skip : aucune).",
        ),
    ] {
        let running = engine.workflow_pause(id).unwrap().unwrap();
        assert_eq!(
            running.sentences,
            ["Aucune exécution n’est en cours.", sentence],
            "{id}"
        );
    }
    assert_eq!(engine.workflow_pause("absent").unwrap(), None);
    assert_eq!(engine.pause_workflow("absent").await.unwrap(), None);
}
