//! The workflow pause barrier on the real webhook admission and claim paths. No product path
//! writes a pause control row yet: each test writes it directly, as a future owner action would.

use super::*;

mod transitions;
use crate::store::claim::Limits;
use crate::workers::drive::{LEASE_MS, WEBHOOK_SOURCES};

const CONTROL: &str = "SELECT paused || ' ' || revision || ' ' || admission_watermark FROM workflow_pause_control WHERE workflow_id='relance'";
const PINNED_QUEUED: &str = "SELECT CAST(COUNT(*) AS TEXT) FROM run r JOIN workflow w ON w.id=r.workflow_id WHERE r.workflow_id='relance' AND r.state='queued' AND r.claim_owner IS NULL AND r.definition_version=w.active_version";
const EVENTS: &str = "SELECT CAST(COUNT(*) AS TEXT) FROM event";
const NONTERMINAL: &str = "SELECT CAST(COUNT(*) AS TEXT) FROM run WHERE workflow_id='relance' AND state IN ('held','queued','running','waiting')";

async fn set_control(engine: &Engine, paused: bool) {
    let paused = i64::from(paused);
    engine
        .store
        .execute_batch_for_test(format!(
            "INSERT INTO workflow_pause_control(workflow_id,paused) VALUES ('relance',{paused})
             ON CONFLICT(workflow_id) DO UPDATE SET paused=excluded.paused, revision=revision+1;"
        ))
        .await;
}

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
        &engine.rules(),
        None,
        None,
    )
    .await
    .unwrap()
}

struct WebhookOnly;

impl Limits for WebhookOnly {
    fn parallel_limit(&self, _: &str) -> Option<u32> {
        Some(1)
    }
    fn claims_source(&self, source: Option<&str>) -> bool {
        source == Some(crate::webhook::SOURCE)
    }
}

// Given an approved webhook workflow without a pause control row, then with an open one
// When events arrive and the webhook worker drains
// Then admission and claim are as before the barrier existed: a queued pinned run each time,
//   driven to its end, a paused persona still holds its run without a version, and the open row's
//   watermark never moves
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_pause_admission_and_claim_keep_their_earlier_behavior() {
    let (_dir, clock, engine) = approved_home(&wake_workflow("relance", 1)).await;
    admitted(send(&engine, VERIFIER, &event("e-1", "2026-12-09T09:00:00Z")).await);
    assert_eq!(text(&engine, PINNED_QUEUED), "1");
    assert_eq!(drain(&engine, &clock).await, 1);

    set_control(&engine, false).await;
    admitted(send(&engine, VERIFIER, &event("e-2", "2026-12-09T09:00:00Z")).await);
    assert_eq!(text(&engine, PINNED_QUEUED), "1");
    assert_eq!(drain(&engine, &clock).await, 1);
    assert_eq!(text(&engine, CONTROL), "0 0 0");

    set_persona(&engine, "paused").await;
    admitted(send(&engine, VERIFIER, &event("e-3", "2026-12-09T09:00:00Z")).await);
    assert_eq!(
        text(
            &engine,
            "SELECT CAST(COUNT(*) AS TEXT) FROM run WHERE workflow_id='relance' AND state='held' AND definition_version IS NULL"
        ),
        "1"
    );
    assert_eq!(text(&engine, CONTROL), "0 0 0");
}

// Given an approved webhook workflow paused through its control row
// When a new event arrives, is sent again, the worker drains, the engine restarts, and the pause
//   is lifted
// Then the event is stored as one queued run pinned to the active version and the watermark
//   counts it; the duplicate changes nothing; no drain claims it, before or after the restart;
//   once the row is open the next drain drives it
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paused_workflow_keeps_new_events_pinned_and_unclaimed_across_a_restart() {
    let (dir, clock, engine) = approved_home(&wake_workflow("relance", 1)).await;
    set_control(&engine, true).await;
    let body = event("e-1", "2026-12-09T09:00:00Z");
    let id = admitted(send(&engine, VERIFIER, &body).await);
    assert_eq!(text(&engine, PINNED_QUEUED), "1");
    assert_eq!(text(&engine, CONTROL), "1 0 1");
    assert_eq!(
        text(
            &engine,
            "SELECT CAST(remaining_allowance_ms AS TEXT) FROM run WHERE workflow_id='relance'"
        ),
        "60000",
        "the workflow's allowance_s of 60"
    );
    assert_eq!(
        send(&engine, VERIFIER, &body).await,
        WebhookEvent::Duplicate { admission_id: id }
    );
    assert_eq!(text(&engine, CONTROL), "1 0 1");
    assert_eq!(drain(&engine, &clock).await, 0);
    assert_eq!(text(&engine, PINNED_QUEUED), "1");

    engine.close();
    let engine = reopen(&dir.path().join("engine.db"), &clock).await;
    assert_eq!(engine.drain_at_startup().await.unwrap(), 0);
    assert_eq!(drain(&engine, &clock).await, 0);
    assert_eq!(text(&engine, PINNED_QUEUED), "1");
    assert_eq!(text(&engine, CONTROL), "1 0 1");

    set_control(&engine, false).await;
    assert_eq!(drain(&engine, &clock).await, 1);
    assert_eq!(runs_of(&engine, "relance")[0].1, "succeeded");
}

// Given a paused workflow whose persona is paused too
// When an event arrives, then the workflow's pause is lifted while the persona stays paused,
//   then the persona resumes
// Then the event is a queued pinned run, never a held one; it is not claimed while either is
//   paused, and is driven once both are active
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paused_persona_under_a_pause_keeps_the_run_pinned_and_blocks_its_claim() {
    let (_dir, clock, engine) = approved_home(&wake_workflow("relance", 1)).await;
    set_control(&engine, true).await;
    set_persona(&engine, "paused").await;
    admitted(send(&engine, VERIFIER, &event("e-1", "2026-12-09T09:00:00Z")).await);
    assert_eq!(text(&engine, PINNED_QUEUED), "1");
    assert_eq!(
        text(
            &engine,
            "SELECT CAST(COUNT(*) AS TEXT) FROM run WHERE state='held'"
        ),
        "0"
    );
    assert_eq!(drain(&engine, &clock).await, 0);
    set_control(&engine, false).await;
    assert_eq!(drain(&engine, &clock).await, 0);
    assert_eq!(text(&engine, PINNED_QUEUED), "1");
    set_persona(&engine, "enabled").await;
    assert_eq!(drain(&engine, &clock).await, 1);
}

// Given a webhook run claimed before the pause
// When the workflow is paused, the claim renewed, then left to expire and the worker drains
// Then the current claim keeps its token and renews; expiry recovery requeues the run as before,
//   keeping its generation, and the barrier keeps it from being claimed again while paused
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claim_taken_before_the_pause_keeps_its_token_and_its_requeue_waits() {
    let (_dir, clock, engine) = approved_home(&wake_workflow("relance", 1)).await;
    admitted(send(&engine, VERIFIER, &event("e-1", "2026-12-09T09:00:00Z")).await);
    let claimed = engine
        .store
        .claim_next(
            "worker".into(),
            LEASE_MS,
            Arc::new(clock.clone()),
            Arc::new(WebhookOnly),
        )
        .await
        .unwrap()
        .expect("claimed before the pause");
    set_control(&engine, true).await;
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
    set_control(&engine, false).await;
    assert_eq!(drain(&engine, &clock).await, 1);
}

// Given a webhook run claimed before the pause with a non-idempotent effect left dispatching
// When the workflow is paused and the claim expires
// Then expiry recovery still records the effect as unknown and stops the run, as it does
//   without a pause
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_uncertain_effect_is_still_settled_while_paused() {
    let (_dir, clock, engine) = approved_home(&wake_workflow("relance", 1)).await;
    admitted(send(&engine, VERIFIER, &event("e-1", "2026-12-09T09:00:00Z")).await);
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
        .expect("claimed");
    engine
        .store
        .execute_batch_for_test(
            "INSERT INTO effect(id,run_id,node_id,iteration,attempt,effect_class,state)
             SELECT 'effect', id, 'stamp', 0, 0, 'non_idempotent', 'dispatching' FROM run WHERE workflow_id='relance';"
                .into(),
        )
        .await;
    set_control(&engine, true).await;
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

// Given a paused workflow with 99 legacy held runs without a version (any origin counts)
// When two new events race behind a busy writer, then the admitted one is resent, resent with
//   other content, and a third new event arrives
// Then exactly one race winner is admitted (100 not finished), the other is refused for now
//   with nothing stored; the duplicate and the conflict keep their answers, the conflict is
//   recorded, and the watermark counts only the admission; the third event is refused for now;
//   the legacy held runs are untouched
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_paused_backlog_admits_at_most_one_hundred_runs() {
    let (_dir, _clock, engine) = approved_home(&wake_workflow("relance", 1)).await;
    set_control(&engine, true).await;
    engine
        .store
        .execute_batch_for_test(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<99)
             INSERT INTO run(id,workflow_id,state,admission_sequence) SELECT 'old-'||i,'relance','held',i FROM n;"
                .into(),
        )
        .await;
    assert_eq!(text(&engine, NONTERMINAL), "99");

    let (started, held) = tokio::sync::oneshot::channel();
    let (release, gate) = std::sync::mpsc::channel();
    let store = engine.store.clone();
    let hold = tokio::spawn(async move { store.hold_writer_for_test(started, gate).await });
    held.await.unwrap();
    let seen = engine.store.enqueued_for_test();
    let (a, b) = (engine.clone(), engine.clone());
    let first =
        tokio::spawn(
            async move { send(&a, VERIFIER, &event("e-a", "2026-12-09T09:00:00Z")).await },
        );
    let second =
        tokio::spawn(
            async move { send(&b, VERIFIER, &event("e-b", "2026-12-09T09:00:00Z")).await },
        );
    // Both admissions wait in the writer's queue behind the held job.
    engine.store.wait_enqueued_for_test(seen + 1).await;
    release.send(()).unwrap();
    hold.await.unwrap();
    let outcomes = [first.await.unwrap(), second.await.unwrap()];
    let admitted_ids: Vec<i64> = outcomes
        .iter()
        .filter_map(|o| match o {
            WebhookEvent::Admitted { admission_id } => Some(*admission_id),
            _ => None,
        })
        .collect();
    assert_eq!(admitted_ids.len(), 1, "{outcomes:?}");
    assert!(
        outcomes.contains(&WebhookEvent::Unavailable),
        "{outcomes:?}"
    );
    assert_eq!(text(&engine, NONTERMINAL), "100");
    assert_eq!(text(&engine, EVENTS), "1");
    assert_eq!(text(&engine, CONTROL), "1 0 1");

    let winner = text(&engine, "SELECT event_id FROM event");
    assert_eq!(
        send(&engine, VERIFIER, &event(&winner, "2026-12-09T09:00:00Z")).await,
        WebhookEvent::Duplicate {
            admission_id: admitted_ids[0]
        }
    );
    assert_eq!(
        send(&engine, VERIFIER, &event(&winner, "2026-12-09T09:00:01Z")).await,
        WebhookEvent::Conflict
    );
    assert_eq!(
        text(&engine, "SELECT CAST(COUNT(*) AS TEXT) FROM event_conflict"),
        "1"
    );
    assert_eq!(
        send(&engine, VERIFIER, &event("e-c", "2026-12-09T09:00:00Z")).await,
        WebhookEvent::Unavailable
    );
    assert_eq!(text(&engine, EVENTS), "1");
    assert_eq!(text(&engine, NONTERMINAL), "100");
    assert_eq!(text(&engine, CONTROL), "1 0 1");
    assert_eq!(
        text(
            &engine,
            "SELECT CAST(COUNT(*) AS TEXT) FROM run WHERE id LIKE 'old-%' AND state='held' AND definition_version IS NULL AND event_admission_id IS NULL"
        ),
        "99"
    );
}

// Given a paused workflow
// When the run insert fails, is silently dropped (RAISE(IGNORE)), the watermark update fails,
//   the COMMIT itself fails on a deferred foreign key, and then the watermark is at its maximum
// Then each attempt is an error, never an acknowledgement, with no event, no run and the
//   watermark unchanged; after the failure is removed the same event is admitted once
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failure_after_a_paused_write_rolls_back_event_run_and_watermark() {
    let (_dir, _clock, engine) = approved_home(&wake_workflow("relance", 1)).await;
    set_control(&engine, true).await;
    let body = event("e-1", "2026-12-09T09:00:00Z");
    for trigger in [
        "CREATE TRIGGER fail_admission BEFORE INSERT ON run BEGIN SELECT RAISE(ABORT, 'injected failure'); END;",
        "CREATE TRIGGER fail_admission BEFORE INSERT ON run BEGIN SELECT RAISE(IGNORE); END;",
        "CREATE TRIGGER fail_admission BEFORE UPDATE ON workflow_pause_control BEGIN SELECT RAISE(ABORT, 'injected failure'); END;",
        // Every statement succeeds; the orphan row fails the deferred check at COMMIT.
        "CREATE TABLE IF NOT EXISTS commit_parent(id INTEGER PRIMARY KEY);
         CREATE TABLE IF NOT EXISTS commit_child(parent INTEGER REFERENCES commit_parent(id) DEFERRABLE INITIALLY DEFERRED);
         CREATE TRIGGER fail_admission AFTER UPDATE ON workflow_pause_control BEGIN INSERT INTO commit_child VALUES (1); END;",
    ] {
        engine.store.execute_batch_for_test(trigger.into()).await;
        assert!(engine.admit_webhook(VERIFIER, &body).await.is_err());
        assert_eq!(text(&engine, EVENTS), "0");
        assert!(runs_of(&engine, "relance").is_empty());
        assert_eq!(text(&engine, CONTROL), "1 0 0");
        engine
            .store
            .execute_batch_for_test("DROP TRIGGER fail_admission;".into())
            .await;
    }
    assert_eq!(
        text(&engine, "SELECT CAST(COUNT(*) AS TEXT) FROM commit_child"),
        "0"
    );
    engine
        .store
        .execute_batch_for_test(format!(
            "UPDATE workflow_pause_control SET admission_watermark={};",
            i64::MAX
        ))
        .await;
    assert!(engine.admit_webhook(VERIFIER, &body).await.is_err());
    assert_eq!(text(&engine, EVENTS), "0");
    assert!(runs_of(&engine, "relance").is_empty());
    assert_eq!(text(&engine, CONTROL), format!("1 0 {}", i64::MAX));
    engine
        .store
        .execute_batch_for_test("UPDATE workflow_pause_control SET admission_watermark=0;".into())
        .await;
    admitted(send(&engine, VERIFIER, &body).await);
    assert_eq!(text(&engine, CONTROL), "1 0 1");
    assert_eq!(text(&engine, PINNED_QUEUED), "1");
}

// Given a paused workflow
// When the workflow is invalidated, then the source is stopped, then replaced
// Then a new event is refused for now while the workflow cannot pin a run, and unauthorized
//   once the source is stopped or replaced: nothing is stored and the watermark never moves
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pause_never_bypasses_the_workflow_source_or_generation_checks() {
    let (_dir, _clock, engine) = approved_home(&wake_workflow("relance", 1)).await;
    set_control(&engine, true).await;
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
    assert_eq!(text(&engine, CONTROL), "1 0 0");
}
