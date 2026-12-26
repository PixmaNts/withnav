//! The owner's pause and resume of a webhook-only workflow through the engine's crate-internal
//! preview and confirmation, on real disposable homes: what a preview shows, which writes make
//! its token stale, and that neither transition drops, releases or restarts anything it should
//! not.

use super::*;
use crate::engine::webhook::pause::PauseConfirmed;
use crate::store::notes::NoteAdmission;
use crate::store::webhook::pause::{
    Blocker, PauseAction, PausePreview, RunClass, TRANSITION_LIMIT, Warning,
};

const WORKFLOW: &str = "relance";
const CONTROL_ROWS: &str = "SELECT CAST(COUNT(*) AS TEXT) FROM workflow_pause_control";
const HELD: &str = "SELECT CAST(COUNT(*) AS TEXT) FROM run WHERE workflow_id='relance' AND state='held' AND definition_version IS NULL";

fn preview(engine: &Engine, action: PauseAction) -> PausePreview {
    engine.workflow_pause_preview(WORKFLOW, action).unwrap()
}

fn token(preview: &PausePreview) -> String {
    preview
        .token
        .clone()
        .unwrap_or_else(|| panic!("refused: {:?}", preview.snapshot.blockers))
}

async fn confirm(engine: &Engine, action: PauseAction, token: &str) -> PauseConfirmed {
    engine
        .confirm_workflow_pause(WORKFLOW, action, token)
        .await
        .unwrap()
}

async fn transition(engine: &Engine, action: PauseAction) -> i64 {
    let token = token(&preview(engine, action));
    match confirm(engine, action, &token).await {
        PauseConfirmed::Applied { revision } => revision,
        other => panic!("not applied: {other:?}"),
    }
}

fn stale(confirmed: PauseConfirmed) -> PausePreview {
    match confirmed {
        PauseConfirmed::Stale(preview) => *preview,
        other => panic!("not stale: {other:?}"),
    }
}

async fn legacy_held(engine: &Engine, count: i64) {
    engine
        .store
        .execute_batch_for_test(format!(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<{count})
             INSERT INTO run(id,workflow_id,state,admission_sequence)
             SELECT 'old-'||i,'relance','held',1000000+i FROM n;"
        ))
        .await;
}

fn run_ids(preview: &PausePreview) -> Vec<String> {
    preview.snapshot.runs.iter().map(|r| r.id.clone()).collect()
}

// Given an approved webhook-only workflow with no pause control
// When the owner previews and confirms a pause, an event arrives, then previews and confirms a
//   resume while the webhook worker waits
// Then the pause writes revision 1 and keeps the event queued and pinned; the resume preview
//   lists exactly that run by its engine id, writes revision 2, keeps the watermark, and wakes
//   the worker, which drives the run without the clock moving
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_previewed_pause_then_resume_holds_then_starts_the_backlog() {
    let (_dir, _clock, engine) = approved_home(&wake_workflow(WORKFLOW, 1)).await;
    let paused = preview(&engine, PauseAction::Pause);
    assert!(!paused.snapshot.control.present);
    assert_eq!(paused.snapshot.counts.total, 0);
    assert_eq!(paused.snapshot.workflow.as_ref().unwrap().mode, "parallel");
    assert_eq!(paused.snapshot.binding, Some(("webhook".into(), 1)));
    assert!(
        paused
            .snapshot
            .warnings
            .contains(&Warning::RuntimeChecksApply)
    );
    assert_eq!(
        confirm(&engine, PauseAction::Pause, &token(&paused)).await,
        PauseConfirmed::Applied { revision: 1 }
    );
    assert_eq!(text(&engine, CONTROL), "1 1 0");

    let id = admitted(send(&engine, VERIFIER, &event("e-1", "2026-12-09T09:00:00Z")).await);
    let worker = tokio::spawn(engine.clone().run_webhook());
    let resume = preview(&engine, PauseAction::Resume);
    assert_eq!(run_ids(&resume), [format!("event:{id}:relance")]);
    let run = &resume.snapshot.runs[0];
    assert_eq!(
        (run.class, run.version, run.webhook, run.cancel_requested),
        (RunClass::Queued, Some(1), true, false)
    );
    assert_eq!(resume.snapshot.counts.queued, 1);
    assert!(
        resume
            .snapshot
            .warnings
            .contains(&Warning::QueuedRuns { runs: 1 })
    );
    assert_eq!(text(&engine, PINNED_QUEUED), "1");
    assert_eq!(
        confirm(&engine, PauseAction::Resume, &token(&resume)).await,
        PauseConfirmed::Applied { revision: 2 }
    );
    assert_eq!(text(&engine, CONTROL), "0 2 1");
    for _ in 0..200 {
        if runs_of(&engine, WORKFLOW)
            .first()
            .is_some_and(|(_, state)| state == "succeeded")
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    worker.abort();
    assert_eq!(runs_of(&engine, WORKFLOW)[0].1, "succeeded");
}

// Given one pause preview
// When two confirmations with its token race
// Then exactly one commits; the other is stale, writes nothing and offers a resume instead
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_confirmations_of_one_preview_commit_once() {
    let (_dir, _clock, engine) = approved_home(&wake_workflow(WORKFLOW, 1)).await;
    let token = token(&preview(&engine, PauseAction::Pause));
    let (a, b) = (engine.clone(), engine.clone());
    let (ta, tb) = (token.clone(), token.clone());
    let first = tokio::spawn(async move { confirm(&a, PauseAction::Pause, &ta).await });
    let second = tokio::spawn(async move { confirm(&b, PauseAction::Pause, &tb).await });
    let outcomes = [first.await.unwrap(), second.await.unwrap()];
    let applied = outcomes
        .iter()
        .filter(|o| matches!(o, PauseConfirmed::Applied { revision: 1 }))
        .count();
    assert_eq!(applied, 1, "{outcomes:?}");
    let refused = outcomes
        .into_iter()
        .find(|o| !matches!(o, PauseConfirmed::Applied { .. }))
        .unwrap();
    assert_eq!(
        stale(refused).snapshot.blockers,
        [Blocker::AlreadyPaused],
        "the second confirmation sees the first one's pause"
    );
    assert_eq!(text(&engine, CONTROL), "1 1 0");
}

// Given a pause token, then a pause, a resume and a pause
// When the first pause token and the resume token are presented again
// Then both are stale: a token confirms one revision once; the row is never reset
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_token_is_spent_by_its_transition_and_never_revived() {
    let (_dir, _clock, engine) = approved_home(&wake_workflow(WORKFLOW, 1)).await;
    let first = token(&preview(&engine, PauseAction::Pause));
    assert_eq!(
        confirm(&engine, PauseAction::Pause, &first).await,
        PauseConfirmed::Applied { revision: 1 }
    );
    let resume = token(&preview(&engine, PauseAction::Resume));
    assert_eq!(
        confirm(&engine, PauseAction::Resume, &resume).await,
        PauseConfirmed::Applied { revision: 2 }
    );
    assert_eq!(text(&engine, CONTROL), "0 2 0");
    stale(confirm(&engine, PauseAction::Pause, &first).await);
    assert_eq!(transition(&engine, PauseAction::Pause).await, 3);
    stale(confirm(&engine, PauseAction::Resume, &resume).await);
    stale(confirm(&engine, PauseAction::Pause, &first).await);
    assert_eq!(text(&engine, CONTROL), "1 3 0");
}

// Given a paused workflow with one admitted event and a resume preview
// When the same event is sent again, then a new event is admitted before the confirmation
// Then the duplicate leaves the token valid in substance (a fresh preview equals it), the new
//   event makes it stale: the fresh preview lists both runs by their ids with exact counts and
//   the watermark at 2; nothing was resumed or started; its own token then resumes
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_admission_stales_a_resume_preview_and_a_duplicate_does_not() {
    let (_dir, clock, engine) = approved_home(&wake_workflow(WORKFLOW, 1)).await;
    transition(&engine, PauseAction::Pause).await;
    let body = event("e-1", "2026-12-09T09:00:00Z");
    let first = admitted(send(&engine, VERIFIER, &body).await);
    let before = preview(&engine, PauseAction::Resume);
    assert_eq!(
        send(&engine, VERIFIER, &body).await,
        WebhookEvent::Duplicate {
            admission_id: first
        }
    );
    assert_eq!(preview(&engine, PauseAction::Resume), before);

    let second = admitted(send(&engine, VERIFIER, &event("e-2", "2026-12-09T09:00:00Z")).await);
    let fresh = stale(confirm(&engine, PauseAction::Resume, &token(&before)).await);
    assert_eq!(
        run_ids(&fresh),
        [
            format!("event:{first}:relance"),
            format!("event:{second}:relance")
        ]
    );
    assert_eq!(
        (fresh.snapshot.counts.total, fresh.snapshot.counts.queued),
        (2, 2)
    );
    assert_eq!(fresh.snapshot.control.watermark, 2);
    assert_eq!(text(&engine, CONTROL), "1 1 2");
    assert_eq!(drain(&engine, &clock).await, 0);
    assert_eq!(text(&engine, PINNED_QUEUED), "2");

    assert_eq!(
        confirm(&engine, PauseAction::Resume, &token(&fresh)).await,
        PauseConfirmed::Applied { revision: 2 }
    );
    assert_eq!(drain(&engine, &clock).await, 2);
}

// Given a pause preview of a workflow with nothing pending
// When an event is admitted and its run finishes before the confirmation
// Then the token is stale although no run is pending again: every admission counts
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_admission_finished_before_the_confirmation_still_stales_a_pause_preview() {
    let (_dir, clock, engine) = approved_home(&wake_workflow(WORKFLOW, 1)).await;
    let before = preview(&engine, PauseAction::Pause);
    admitted(send(&engine, VERIFIER, &event("e-1", "2026-12-09T09:00:00Z")).await);
    assert_eq!(drain(&engine, &clock).await, 1);
    let fresh = stale(confirm(&engine, PauseAction::Pause, &token(&before)).await);
    assert_eq!(fresh.snapshot.counts, before.snapshot.counts);
    assert_ne!(
        fresh.snapshot.last_admission,
        before.snapshot.last_admission
    );
    assert_eq!(text(&engine, CONTROL_ROWS), "0");
    assert_eq!(
        confirm(&engine, PauseAction::Pause, &token(&fresh)).await,
        PauseConfirmed::Applied { revision: 1 }
    );
}

// Given a paused workflow with a queued event and a resume preview
// When the source is stopped before the confirmation, then (another home) replaced
// Then the token is stale; the fresh preview warns that no new event arrives and still allows
//   resuming the backlog, which then runs; the source stays stopped, or bound elsewhere
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_source_stopped_or_replaced_after_the_preview_stales_it_and_stays_so() {
    for replace in [false, true] {
        let (_dir, clock, engine) = approved_home(&wake_workflow(WORKFLOW, 1)).await;
        transition(&engine, PauseAction::Pause).await;
        admitted(send(&engine, VERIFIER, &event("e-1", "2026-12-09T09:00:00Z")).await);
        let before = preview(&engine, PauseAction::Resume);
        assert!(before.snapshot.source.as_ref().unwrap().approved);
        if replace {
            assert_eq!(provision(&engine, "relance-2", OTHER, true).await, 2);
        } else {
            assert!(matches!(
                engine.stop_webhook(1).await.unwrap(),
                WebhookStop::Stopped(_)
            ));
        }
        let fresh = stale(confirm(&engine, PauseAction::Resume, &token(&before)).await);
        let expected = if replace {
            Warning::SourceNotBound
        } else {
            Warning::SourceStopped
        };
        assert!(
            fresh.snapshot.warnings.contains(&expected),
            "{:?}",
            fresh.snapshot.warnings
        );
        assert_eq!(text(&engine, CONTROL), "1 1 1");
        assert_eq!(transition(&engine, PauseAction::Resume).await, 2);
        assert_eq!(drain(&engine, &clock).await, 1);
        let source = engine.webhook_source().unwrap().unwrap();
        if replace {
            assert_eq!(
                (source.generation, source.workflow.as_str()),
                (2, "relance-2")
            );
        } else {
            assert_eq!(source.state, "stopped");
        }
        assert_eq!(
            send(&engine, VERIFIER, &event("e-2", "2026-12-09T09:00:00Z")).await,
            WebhookEvent::Unauthorized
        );
    }
}

// Given a paused workflow with a queued event and a resume preview
// When its persona is paused before the confirmation, and the owner previews again
// Then the token is stale, the fresh preview refuses the resume for the persona with no token;
//   the pause, the pinned run and its version are unchanged; once the persona is back, a new
//   preview resumes and the run is driven
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paused_persona_refuses_the_resume_and_keeps_the_pinned_event() {
    let (_dir, clock, engine) = approved_home(&wake_workflow(WORKFLOW, 1)).await;
    transition(&engine, PauseAction::Pause).await;
    admitted(send(&engine, VERIFIER, &event("e-1", "2026-12-09T09:00:00Z")).await);
    let before = preview(&engine, PauseAction::Resume);
    set_persona(&engine, "paused").await;
    let fresh = stale(confirm(&engine, PauseAction::Resume, &token(&before)).await);
    assert_eq!(fresh.snapshot.blockers, [Blocker::PersonaUnavailable]);
    assert_eq!(fresh.token, None);
    let persona = fresh.snapshot.persona.as_ref().unwrap();
    assert_eq!(
        (
            persona.id.as_str(),
            persona.exists,
            persona.state.as_deref()
        ),
        ("budget", true, Some("paused"))
    );
    assert_eq!(
        preview(&engine, PauseAction::Resume).snapshot.blockers,
        [Blocker::PersonaUnavailable]
    );
    assert_eq!(text(&engine, CONTROL), "1 1 1");
    assert_eq!(text(&engine, PINNED_QUEUED), "1");
    // A pause is still allowed with the persona paused, with a warning.
    set_persona(&engine, "enabled").await;
    assert_eq!(transition(&engine, PauseAction::Resume).await, 2);
    assert_eq!(drain(&engine, &clock).await, 1);
    set_persona(&engine, "paused").await;
    let pause = preview(&engine, PauseAction::Pause);
    assert!(pause.token.is_some());
    assert!(
        pause
            .snapshot
            .warnings
            .contains(&Warning::PersonaUnavailable)
    );
}

// Given a workflow with 101 legacy held runs, unpaused, then paused through its row
// When the owner previews either transition and confirms with a token of a smaller backlog
// Then both are refused over the limit with the exact total, nothing listed rather than a
//   partial list; nothing is written, and every held run stays held without a version
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_backlog_over_the_limit_refuses_both_transitions_and_drops_nothing() {
    let (_dir, _clock, engine) = approved_home(&wake_workflow(WORKFLOW, 1)).await;
    legacy_held(&engine, TRANSITION_LIMIT).await;
    let at_limit = preview(&engine, PauseAction::Pause);
    assert_eq!(at_limit.snapshot.runs.len(), 100);
    assert!(
        at_limit
            .snapshot
            .runs
            .iter()
            .all(|r| r.class == RunClass::LegacyHeld && r.version.is_none())
    );
    engine
        .store
        .execute_batch_for_test(
            "INSERT INTO run(id,workflow_id,state,admission_sequence) VALUES ('old-101','relance','held',2000000);"
                .into(),
        )
        .await;
    let over = preview(&engine, PauseAction::Pause);
    assert_eq!(
        over.snapshot.blockers,
        [Blocker::BacklogOverLimit {
            total: 101,
            limit: 100
        }]
    );
    assert_eq!(
        (over.snapshot.counts.total, over.snapshot.counts.legacy_held),
        (101, 101)
    );
    assert!(over.snapshot.runs.is_empty());
    assert_eq!(over.token, None);
    stale(confirm(&engine, PauseAction::Pause, &token(&at_limit)).await);
    assert_eq!(text(&engine, CONTROL_ROWS), "0");

    set_control(&engine, true).await;
    let resume = preview(&engine, PauseAction::Resume);
    assert_eq!(resume.token, None);
    assert!(matches!(
        resume.snapshot.blockers.as_slice(),
        [Blocker::BacklogOverLimit { total: 101, .. }]
    ));
    assert_eq!(text(&engine, CONTROL), "1 0 0");
    assert_eq!(text(&engine, HELD), "101");
}

// Given three legacy held runs of the workflow
// When it is paused and resumed
// Then both previews count and warn about them as not delivered; afterwards they are exactly as
//   before: held, without a version or an event
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn legacy_held_runs_are_shown_never_released() {
    let (_dir, clock, engine) = approved_home(&wake_workflow(WORKFLOW, 1)).await;
    legacy_held(&engine, 3).await;
    let pause = preview(&engine, PauseAction::Pause);
    assert!(
        pause
            .snapshot
            .warnings
            .contains(&Warning::LegacyHeldNotDelivered { runs: 3 })
    );
    transition(&engine, PauseAction::Pause).await;
    transition(&engine, PauseAction::Resume).await;
    assert_eq!(drain(&engine, &clock).await, 0);
    assert_eq!(text(&engine, HELD), "3");
    assert_eq!(
        text(
            &engine,
            "SELECT CAST(COUNT(*) AS TEXT) FROM run WHERE id LIKE 'old-%' AND event_admission_id IS NULL AND state='held'"
        ),
        "3"
    );
}

// Given a pause preview taken before the engine restarts
// When the reopened engine is given its token
// Then it is stale, the home is unchanged, and a preview of the new engine confirms
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_voids_earlier_tokens_and_keeps_the_state() {
    let (dir, clock, engine) = approved_home(&wake_workflow(WORKFLOW, 1)).await;
    transition(&engine, PauseAction::Pause).await;
    admitted(send(&engine, VERIFIER, &event("e-1", "2026-12-09T09:00:00Z")).await);
    let before = preview(&engine, PauseAction::Resume);
    engine.close();
    let engine = reopen(&dir.path().join("engine.db"), &clock).await;
    let fresh = stale(confirm(&engine, PauseAction::Resume, &token(&before)).await);
    assert_eq!(fresh.snapshot, before.snapshot, "same facts, another key");
    assert_ne!(fresh.token, before.token);
    assert_eq!(text(&engine, CONTROL), "1 1 1");
    assert_eq!(text(&engine, PINNED_QUEUED), "1");
    assert_eq!(transition(&engine, PauseAction::Resume).await, 2);
}

// Given a pause preview's token
// When it is presented for a resume, for another workflow, altered, or not as 64 lowercase hex
// Then the first two are stale with nothing written, the others are rejected before any read
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_token_confirms_only_its_own_action_and_workflow() {
    let (_dir, _clock, engine) = approved_home(&wake_workflow(WORKFLOW, 1)).await;
    let pause = token(&preview(&engine, PauseAction::Pause));
    stale(confirm(&engine, PauseAction::Resume, &pause).await);
    let other = engine
        .confirm_workflow_pause("autre", PauseAction::Pause, &pause)
        .await
        .unwrap();
    assert_eq!(stale(other).snapshot.blockers, [Blocker::WorkflowMissing]);
    let mut flipped = pause.clone().into_bytes();
    flipped[0] = if flipped[0] == b'0' { b'1' } else { b'0' };
    stale(
        confirm(
            &engine,
            PauseAction::Pause,
            &String::from_utf8(flipped).unwrap(),
        )
        .await,
    );
    for malformed in [
        pause.to_uppercase(),
        pause[1..].to_owned(),
        format!("{pause}0"),
        format!("{}g", &pause[1..]),
        String::new(),
        format!(" {}", &pause[1..]),
    ] {
        assert_eq!(
            confirm(&engine, PauseAction::Pause, &malformed).await,
            PauseConfirmed::Rejected,
            "{malformed:?}"
        );
    }
    assert_eq!(
        engine
            .confirm_workflow_pause("", PauseAction::Pause, &pause)
            .await
            .unwrap(),
        PauseConfirmed::Rejected
    );
    assert_eq!(text(&engine, CONTROL_ROWS), "0");
    assert_eq!(transition(&engine, PauseAction::Pause).await, 1);
}

// Given a missing workflow, an approved owner-note workflow in a home with a webhook source, and
//   a webhook workflow with a queued run no webhook event started, then pinned to another version
// When a pause is previewed
// Then the missing one is refused; the note workflow is allowed with no source, binding or source
//   warning; the run of another origin does not refuse the pause; version drift and a disabled
//   workflow still refuse it; nothing is repaired or written
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unsupported_workflows_are_refused_without_repair() {
    let (_dir, _clock, engine) = approved_home(&wake_workflow(WORKFLOW, 1)).await;
    let missing = engine
        .workflow_pause_preview("absent", PauseAction::Pause)
        .unwrap();
    assert_eq!(missing.snapshot.blockers, [Blocker::WorkflowMissing]);
    assert_eq!(missing.token, None);
    let note = json!({
        "lang": 1, "kind": "workflow", "id": "notes", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {"hour": {"type": "integer"}},
        "steps": [{"id": "stamp", "output": {"hour": "dates.hour(now)"}}]
    });
    let card = propose(&engine, &note).await;
    approve(&engine, &card).await;
    let notes = engine
        .workflow_pause_preview("notes", PauseAction::Pause)
        .unwrap();
    assert_eq!(notes.snapshot.blockers, []);
    assert!(notes.token.is_some());
    assert_eq!(notes.snapshot.binding, None);
    assert_eq!(notes.snapshot.source, None);
    for warning in &notes.snapshot.warnings {
        assert!(
            !matches!(warning, Warning::SourceStopped | Warning::SourceNotBound),
            "{warning:?}"
        );
    }
    assert!(
        engine
            .workflow_pause_preview("", PauseAction::Pause)
            .is_err()
    );

    engine
        .store
        .execute_batch_for_test(
            "INSERT INTO run(id,workflow_id,definition_version,state,admission_sequence,remaining_allowance_ms)
               VALUES ('child','relance',1,'queued',3000000,60000);"
                .into(),
        )
        .await;
    assert_eq!(preview(&engine, PauseAction::Pause).snapshot.blockers, []);
    engine
        .store
        .execute_batch_for_test(
            "INSERT INTO definition_version(target_kind,target_id,version,content_hash,definition)
               SELECT target_kind,target_id,2,content_hash,definition FROM definition_version
               WHERE target_kind='workflow' AND target_id='relance' AND version=1;
             UPDATE run SET definition_version=2 WHERE id='child';"
                .into(),
        )
        .await;
    assert_eq!(
        preview(&engine, PauseAction::Pause).snapshot.blockers,
        [Blocker::VersionDrift { runs: 1 }]
    );
    engine
        .store
        .execute_batch_for_test(
            "DELETE FROM run WHERE id='child'; UPDATE workflow SET state='disabled' WHERE id='relance';"
                .into(),
        )
        .await;
    let disabled = preview(&engine, PauseAction::Pause);
    assert_eq!(disabled.snapshot.blockers, [Blocker::WorkflowNotEnabled]);
    assert_eq!(disabled.token, None);
    assert_eq!(text(&engine, CONTROL_ROWS), "0");
    assert_eq!(
        text(&engine, "SELECT state FROM workflow WHERE id='relance'"),
        "disabled"
    );
}

fn preview_for(engine: &Engine, workflow: &str, action: PauseAction) -> PausePreview {
    engine.workflow_pause_preview(workflow, action).unwrap()
}

async fn confirm_for(
    engine: &Engine,
    workflow: &str,
    action: PauseAction,
    token: &str,
) -> PauseConfirmed {
    engine
        .confirm_workflow_pause(workflow, action, token)
        .await
        .unwrap()
}

/// Admit an owner's note for `workflow` without driving its run.
async fn admit_note(
    engine: &Engine,
    clock: &ControlledClock,
    workflow: &str,
    reference: &str,
) -> i64 {
    engine.install_owner_note().await.unwrap();
    let bytes = crate::notes::event(
        workflow,
        reference,
        "Rappeler le plombier",
        None,
        "2026-12-09T09:00:00Z",
    )
    .unwrap();
    let event = ParsedEvent::parse(&bytes).unwrap();
    match engine
        .store
        .admit_owner_note(event, workflow.to_owned(), Arc::new(clock.clone()))
        .await
        .unwrap()
    {
        NoteAdmission::Answered(assistant_api::input::Admission::Admitted { admission_id }) => {
            admission_id
        }
        other => panic!("not admitted: {other:?}"),
    }
}

struct AnySource;

impl crate::store::claim::Limits for AnySource {
    fn parallel_limit(&self, _: &str) -> Option<u32> {
        Some(1)
    }
}

// Given an approved owner-note workflow with a queued run admitted before any pause
// When the owner pauses it while the event-run worker waits, then resumes it
// Then the preview carries no webhook source, binding or source warning; while paused the worker
//   claims nothing and the run stays queued; the resume preview lists the run and its wake drives
//   it to success without the clock moving
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_note_workflow_pauses_and_resumes_its_queued_run() {
    let (_dir, clock, engine) = fresh();
    let card = propose(&engine, &note_workflow("notes")).await;
    assert!(matches!(
        approve(&engine, &card).await,
        crate::CardAnswered::Answered(_)
    ));
    let admission = admit_note(&engine, &clock, "notes", "R-1").await;
    let run_id = format!("event:{admission}:notes");
    assert_eq!(
        runs_of(&engine, "notes"),
        [(run_id.clone(), "queued".to_owned())]
    );

    let paused = preview_for(&engine, "notes", PauseAction::Pause);
    assert_eq!(paused.snapshot.blockers, []);
    assert_eq!(paused.snapshot.binding, None);
    assert_eq!(paused.snapshot.source, None);
    assert!(
        !paused
            .snapshot
            .warnings
            .iter()
            .any(|w| matches!(w, Warning::SourceStopped | Warning::SourceNotBound))
    );
    assert!(
        paused
            .snapshot
            .warnings
            .contains(&Warning::QueuedRuns { runs: 1 })
    );
    assert_eq!(run_ids(&paused), vec![run_id.clone()]);
    assert_eq!(paused.snapshot.runs[0].class, RunClass::Queued);
    assert!(!paused.snapshot.runs[0].webhook);
    assert_eq!(
        confirm_for(&engine, "notes", PauseAction::Pause, &token(&paused)).await,
        PauseConfirmed::Applied { revision: 1 }
    );
    assert_eq!(
        text(
            &engine,
            "SELECT paused || ' ' || revision FROM workflow_pause_control WHERE workflow_id='notes'"
        ),
        "1 1"
    );
    assert_eq!(engine.drive_event_runs().await.unwrap(), 0);
    assert_eq!(
        runs_of(&engine, "notes"),
        [(run_id.clone(), "queued".to_owned())]
    );

    let worker = tokio::spawn(engine.clone().run_event_runs());
    let resume = preview_for(&engine, "notes", PauseAction::Resume);
    assert_eq!(resume.snapshot.binding, None);
    assert_eq!(resume.snapshot.source, None);
    assert_eq!(run_ids(&resume), [run_id]);
    assert_eq!(resume.snapshot.runs[0].class, RunClass::Queued);
    assert_eq!(
        confirm_for(&engine, "notes", PauseAction::Resume, &token(&resume)).await,
        PauseConfirmed::Applied { revision: 2 }
    );
    assert_eq!(
        text(
            &engine,
            "SELECT paused || ' ' || revision FROM workflow_pause_control WHERE workflow_id='notes'"
        ),
        "0 2"
    );
    for _ in 0..200 {
        if runs_of(&engine, "notes")
            .first()
            .is_some_and(|(_, state)| state == "succeeded")
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    worker.abort();
    assert_eq!(runs_of(&engine, "notes")[0].1, "succeeded");
}

fn clock_once_workflow(id: &str, at: &str) -> serde_json::Value {
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "clock.once@1", "at": at}], "limits": {"allowance_s": 60},
        "outputs": {"seen": {"type": "boolean"}},
        "steps": [{"id": "seen", "output": {"seen": "True"}}]
    })
}

fn cron_policy_workflow(id: &str, policy: &str) -> serde_json::Value {
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "clock.cron@1", "expression": "*/5 * * * *", "timezone": "UTC", "catch_up": policy}],
        "limits": {"allowance_s": 60},
        "outputs": {"seen": {"type": "boolean"}},
        "steps": [{"id": "seen", "output": {"seen": "True"}}]
    })
}

fn done_workflow(id: &str, task: &str) -> serde_json::Value {
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "kanban.owner_done@1", "task_id": task, "revision": 0}],
        "limits": {"allowance_s": 60},
        "outputs": {"seen": {"type": "boolean"}},
        "steps": [{"id": "seen", "output": {"seen": "True"}}]
    })
}

// Given approved workflows for each trigger: webhook, owner note, one-shot clock, task closure
//   and cron with policies once, all and skip
// When each pause is previewed
// Then each pause preview carries exactly its trigger's French sentence, and a resume preview
//   carries none
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pause_preview_names_one_sentence_per_trigger() {
    let (_dir, clock, engine) = approved_home(&wake_workflow(WORKFLOW, 1)).await;
    let card = propose(&engine, &note_workflow("notes")).await;
    approve(&engine, &card).await;
    let card = propose(
        &engine,
        &clock_once_workflow("ponctuel", "2026-12-09T11:00:00+01:00"),
    )
    .await;
    approve(&engine, &card).await;
    let task = engine
        .create_owner_task(
            crate::engine::NewTask {
                title: "Titre".into(),
                description: "Description".into(),
                category: "divers".into(),
                due_at: None,
                assignee: "owner".into(),
                result_request: false,
            },
            SystemTime::now(),
        )
        .await
        .unwrap()
        .item
        .id;
    let card = propose(&engine, &done_workflow("suite", &task)).await;
    approve(&engine, &card).await;
    for policy in ["once", "all", "skip"] {
        let card = propose(&engine, &cron_policy_workflow(policy, policy)).await;
        approve(&engine, &card).await;
    }
    let sentences = |workflow: &str| {
        preview_for(&engine, workflow, PauseAction::Pause)
            .snapshot
            .sentences
    };
    assert_eq!(
        sentences(WORKFLOW),
        [
            "Les nouveaux webhooks sont gardés en file, au plus 100 exécutions non terminées (en file, retenues, en cours et en attente). Au-delà, l’expéditeur reçoit un refus temporaire."
        ]
    );
    assert_eq!(
        sentences("notes"),
        ["Une note envoyée pendant la pause sera refusée."]
    );
    assert_eq!(
        sentences("ponctuel"),
        ["L'échéance ponctuelle passée pendant la pause s'exécutera une fois à la reprise."]
    );
    assert_eq!(
        sentences("suite"),
        ["Une clôture de tâche pendant la pause sera manquée et ne sera pas rejouée."]
    );
    assert_eq!(
        sentences("once"),
        [
            "Les échéances du cron manquées seront rattrapées à la reprise selon catch_up (once : une seule exécution)."
        ]
    );
    assert_eq!(
        sentences("all"),
        [
            "Les échéances du cron manquées seront rattrapées à la reprise selon catch_up (all : chaque échéance manquée, dans la limite habituelle)."
        ]
    );
    assert_eq!(
        sentences("skip"),
        [
            "Les échéances du cron manquées seront rattrapées à la reprise selon catch_up (skip : aucune)."
        ]
    );
    assert!(
        preview_for(&engine, "notes", PauseAction::Resume)
            .snapshot
            .sentences
            .is_empty()
    );
    let _ = clock;
}

// Given an approved owner-note workflow paused before any note
// When a note is sent through the engine and the shared admission predicate directly, then the
//   workflow is resumed and the same note is sent
// Then both refuse with the stable reason without storing an event or a run; after resume the
//   note is accepted and runs once
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paused_note_workflow_refuses_notes_until_resume() {
    let (_dir, clock, engine) = fresh();
    let card = propose(&engine, &note_workflow("notes")).await;
    assert!(matches!(
        approve(&engine, &card).await,
        crate::CardAnswered::Answered(_)
    ));
    let paused = token(&preview_for(&engine, "notes", PauseAction::Pause));
    assert_eq!(
        confirm_for(&engine, "notes", PauseAction::Pause, &paused).await,
        PauseConfirmed::Applied { revision: 1 }
    );
    assert_eq!(
        engine.store.note_refusal("notes".into()).unwrap(),
        Some(crate::Refusal::WorkflowPaused)
    );
    assert_eq!(
        engine
            .run_owner_note("notes", "R-1", "Rappeler le plombier", None)
            .await
            .unwrap(),
        NoteSubmitted::Refused(crate::Refusal::WorkflowPaused)
    );
    let bytes =
        crate::notes::event("notes", "R-2", "Rappeler", None, "2026-12-09T09:00:00Z").unwrap();
    assert_eq!(
        engine
            .store
            .admit_owner_note(
                ParsedEvent::parse(&bytes).unwrap(),
                "notes".into(),
                Arc::new(clock.clone()),
            )
            .await
            .unwrap(),
        NoteAdmission::Refused(crate::Refusal::WorkflowPaused)
    );
    assert_eq!(
        text(&engine, "SELECT CAST(COUNT(*) AS TEXT) FROM event"),
        "0"
    );
    assert!(runs_of(&engine, "notes").is_empty());

    let resume = token(&preview_for(&engine, "notes", PauseAction::Resume));
    assert_eq!(
        confirm_for(&engine, "notes", PauseAction::Resume, &resume).await,
        PauseConfirmed::Applied { revision: 2 }
    );
    assert!(matches!(
        engine
            .run_owner_note("notes", "R-1", "Rappeler le plombier", None)
            .await
            .unwrap(),
        NoteSubmitted::Started(_)
    ));
    let runs = runs_of(&engine, "notes");
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].1, "succeeded");
}

// Given an approved owner-note workflow whose only run was claimed before the pause
// When the owner pauses it
// Then the preview names the run as started; its claim renews during the pause, it finishes with
//   its own token, and the drain finds nothing more to claim
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_started_note_run_keeps_its_claim_renews_and_finishes_while_paused() {
    let (_dir, clock, engine) = fresh();
    let card = propose(&engine, &note_workflow("notes")).await;
    assert!(matches!(
        approve(&engine, &card).await,
        crate::CardAnswered::Answered(_)
    ));
    let admission = admit_note(&engine, &clock, "notes", "R-1").await;
    let run_id = format!("event:{admission}:notes");
    let claimed = engine
        .store
        .claim_next(
            "worker".into(),
            LEASE_MS,
            Arc::new(clock.clone()),
            Arc::new(AnySource),
        )
        .await
        .unwrap()
        .expect("claimed before the pause");
    assert_eq!(claimed.token.run_id(), run_id);
    let paused = token(&preview_for(&engine, "notes", PauseAction::Pause));
    assert_eq!(
        confirm_for(&engine, "notes", PauseAction::Pause, &paused).await,
        PauseConfirmed::Applied { revision: 1 }
    );
    let resume = preview_for(&engine, "notes", PauseAction::Resume);
    assert_eq!(resume.snapshot.runs[0].class, RunClass::Started);
    assert!(
        resume
            .snapshot
            .warnings
            .contains(&Warning::StartedMayContinue { runs: 1 })
    );
    let expiry = engine
        .store
        .renew_claim(claimed.token.clone(), LEASE_MS, Arc::new(clock.clone()))
        .await
        .unwrap();
    assert!(expiry >= claimed.expires_at);
    engine
        .store
        .finish_run(
            claimed.token,
            crate::store::runs::FinishOutcome::Succeeded,
            "note_task".into(),
            0,
            "coordinator".into(),
            Arc::new(clock.clone()),
        )
        .await
        .unwrap();
    assert_eq!(
        runs_of(&engine, "notes"),
        [(format!("event:{admission}:notes"), "succeeded".to_owned())]
    );
    assert_eq!(engine.drive_event_runs().await.unwrap(), 0);
}

// Given a webhook workflow in queued mode, paused with two events admitted
// When it is resumed
// Then the preview names the mode and both runs in admission order, and the drain runs both
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_mode_workflow_resumes_its_backlog_in_order() {
    let mut definition = wake_workflow(WORKFLOW, 1);
    definition["mode"] = json!("queued");
    let (_dir, clock, engine) = approved_home(&definition).await;
    transition(&engine, PauseAction::Pause).await;
    let a = admitted(send(&engine, VERIFIER, &event("e-1", "2026-12-09T09:00:00Z")).await);
    let b = admitted(send(&engine, VERIFIER, &event("e-2", "2026-12-09T09:00:00Z")).await);
    let resume = preview(&engine, PauseAction::Resume);
    assert_eq!(resume.snapshot.workflow.as_ref().unwrap().mode, "queued");
    let runs = &resume.snapshot.runs;
    assert_eq!(
        run_ids(&resume),
        [format!("event:{a}:relance"), format!("event:{b}:relance")]
    );
    assert!(runs[0].sequence < runs[1].sequence);
    assert_eq!(transition(&engine, PauseAction::Resume).await, 2);
    assert_eq!(drain(&engine, &clock).await, 2);
}

// Given a paused workflow with an event whose sender id is distinctive, and a run started
//   before the pause with a cancellation asked
// When the owner previews a resume
// Then the preview names the started run as such and the cancellation, always warns that
//   existing runtime checks remain in force, and holds neither the source's verifier, the
//   sender's event id nor the key
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_preview_names_started_runs_and_holds_no_private_data() {
    let (_dir, clock, engine) = approved_home(&wake_workflow(WORKFLOW, 1)).await;
    admitted(
        send(
            &engine,
            VERIFIER,
            &event("sender-made-id", "2026-12-09T09:00:00Z"),
        )
        .await,
    );
    engine
        .store
        .claim_next(
            "worker".into(),
            crate::workers::drive::LEASE_MS,
            Arc::new(clock.clone()),
            Arc::new(WebhookOnly),
        )
        .await
        .unwrap()
        .expect("claimed");
    engine
        .store
        .execute_batch_for_test(
            "UPDATE run SET cancel_requested=1 WHERE workflow_id='relance';".into(),
        )
        .await;
    transition(&engine, PauseAction::Pause).await;
    let resume = preview(&engine, PauseAction::Resume);
    let run = &resume.snapshot.runs[0];
    assert_eq!(
        (run.class, run.cancel_requested, run.claim_generation),
        (RunClass::Started, true, 1)
    );
    for warning in [
        Warning::StartedMayContinue { runs: 1 },
        Warning::CancelRequested { runs: 1 },
        Warning::RuntimeChecksApply,
    ] {
        assert!(resume.snapshot.warnings.contains(&warning), "{warning:?}");
    }
    let token = token(&resume);
    let confirmed = confirm(&engine, PauseAction::Resume, &"0".repeat(64)).await;
    for shown in [format!("{resume:?}"), format!("{confirmed:?}")] {
        assert!(shown.contains("<redacted>"), "{shown}");
        for private in [VERIFIER, "sender-made-id", "payload", token.as_str()] {
            assert!(!shown.contains(private), "{private} in {shown}");
        }
    }
    assert_eq!(
        format!("{:?}", engine.pause_key.as_ref().unwrap()),
        "PauseKey(..)"
    );
}

/// Sets the control row's revision directly, as no product path can: the overflow edge.
async fn set_revision(engine: &Engine, paused: bool, revision: i64) {
    let paused = i64::from(paused);
    engine
        .store
        .execute_batch_for_test(format!(
            "INSERT INTO workflow_pause_control(workflow_id,paused,revision) VALUES ('relance',{paused},{revision})
             ON CONFLICT(workflow_id) DO UPDATE SET paused=excluded.paused, revision=excluded.revision;"
        ))
        .await;
}

// Given a control row one revision short of the maximum, then two short
// When a pause is previewed and confirmed, then resumed, then paused again
// Then a pause that would take the last revision is refused with no token and nothing
//   written, a token of the earlier facts is stale; two short, pause and resume both fit and
//   reach the maximum, after which a pause is refused again; a resume at the maximum is refused
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pause_never_takes_the_revision_a_resume_needs() {
    let (_dir, _clock, engine) = approved_home(&wake_workflow(WORKFLOW, 1)).await;
    set_revision(&engine, false, i64::MAX - 3).await;
    let earlier = token(&preview(&engine, PauseAction::Pause));
    set_revision(&engine, false, i64::MAX - 1).await;
    let refused = preview(&engine, PauseAction::Pause);
    assert_eq!(refused.snapshot.blockers, [Blocker::RevisionExhausted]);
    assert_eq!(refused.token, None);
    let fresh = stale(confirm(&engine, PauseAction::Pause, &earlier).await);
    assert_eq!(fresh.snapshot.blockers, [Blocker::RevisionExhausted]);
    assert_eq!(text(&engine, CONTROL), format!("0 {} 0", i64::MAX - 1));

    set_revision(&engine, false, i64::MAX - 2).await;
    assert_eq!(transition(&engine, PauseAction::Pause).await, i64::MAX - 1);
    assert_eq!(transition(&engine, PauseAction::Resume).await, i64::MAX);
    assert_eq!(
        preview(&engine, PauseAction::Pause).snapshot.blockers,
        [Blocker::RevisionExhausted]
    );
    set_revision(&engine, true, i64::MAX).await;
    let resume = preview(&engine, PauseAction::Resume);
    assert_eq!(resume.snapshot.blockers, [Blocker::RevisionExhausted]);
    assert_eq!(resume.token, None);
    assert_eq!(text(&engine, CONTROL), format!("1 {} 0", i64::MAX));
}

fn no_random(_: &mut [u8]) -> Result<(), getrandom::Error> {
    Err(getrandom::Error::UNSUPPORTED)
}

// Given an engine opened while the random source fails
// When the owner approves a webhook workflow, an event arrives and is driven, and a pause is
//   previewed or confirmed
// Then everything but the pause works; preview and confirmation are refused as unavailable,
//   naming no key, and no control row is written
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_random_source_only_pause_is_unavailable() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ControlledClock::new(morning());
    let engine = Engine::open_with_random(
        dir.path().join("engine.db"),
        Arc::new(clock.clone()),
        no_random,
    )
    .unwrap();
    assert!(engine.pause_key.is_none());
    engine.set_personas(["coordinator", "budget", "ops", "shopper"]);
    assert_eq!(provision(&engine, WORKFLOW, VERIFIER, false).await, 1);
    let card = propose(&engine, &wake_workflow(WORKFLOW, 1)).await;
    assert!(matches!(
        approve(&engine, &card).await,
        crate::CardAnswered::Answered(_)
    ));
    admitted(send(&engine, VERIFIER, &event("e-1", "2026-12-09T09:00:00Z")).await);
    assert_eq!(drain(&engine, &clock).await, 1);

    let refused = engine.workflow_pause_preview(WORKFLOW, PauseAction::Pause);
    assert!(
        matches!(&refused, Err(EngineError::Store(m)) if m.contains("unavailable")),
        "{:?}",
        refused.err()
    );
    let confirmed = engine
        .confirm_workflow_pause(WORKFLOW, PauseAction::Pause, &"0".repeat(64))
        .await;
    assert!(matches!(confirmed, Err(EngineError::Store(_))));
    assert_eq!(text(&engine, CONTROL_ROWS), "0");
}

/// Holds the writer, then queues `first`, then `second`, each only once the previous one is
/// counted in the writer's queue, and releases: the writer runs them in that order.
pub(super) async fn in_writer_order<A, B>(
    engine: &Engine,
    first: impl Future<Output = A> + Send + 'static,
    second: impl Future<Output = B> + Send + 'static,
) -> (A, B)
where
    A: Send + 'static,
    B: Send + 'static,
{
    let before = engine.store.enqueued_for_test();
    let (started, held) = tokio::sync::oneshot::channel();
    let (release, gate) = std::sync::mpsc::channel();
    let store = engine.store.clone();
    let hold = tokio::spawn(async move { store.hold_writer_for_test(started, gate).await });
    held.await.unwrap();
    engine.store.wait_enqueued_for_test(before).await;
    let first = tokio::spawn(first);
    engine.store.wait_enqueued_for_test(before + 1).await;
    let second = tokio::spawn(second);
    engine.store.wait_enqueued_for_test(before + 2).await;
    assert_eq!(engine.store.enqueued_for_test(), before + 3);
    release.send(()).unwrap();
    hold.await.unwrap();
    (first.await.unwrap(), second.await.unwrap())
}

// Given a paused workflow with one queued event and a resume preview
// When a new event's admission enters the writer's queue before the resume's confirmation
// Then the admission is stored under the pause (watermark 2) and the confirmation is stale,
//   with a fresh preview listing both runs; nothing resumed and nothing is claimed; the fresh
//   preview's own token then resumes both
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_admission_queued_before_the_confirmation_stales_it() {
    let (_dir, clock, engine) = approved_home(&wake_workflow(WORKFLOW, 1)).await;
    transition(&engine, PauseAction::Pause).await;
    let first = admitted(send(&engine, VERIFIER, &event("e-1", "2026-12-09T09:00:00Z")).await);
    let resume = token(&preview(&engine, PauseAction::Resume));
    let (a, b) = (engine.clone(), engine.clone());
    let (admission, confirmed) = in_writer_order(
        &engine,
        async move { send(&a, VERIFIER, &event("e-2", "2026-12-09T09:00:00Z")).await },
        async move { confirm(&b, PauseAction::Resume, &resume).await },
    )
    .await;
    let second = admitted(admission);
    let fresh = stale(confirmed);
    assert_eq!(
        run_ids(&fresh),
        [
            format!("event:{first}:relance"),
            format!("event:{second}:relance")
        ]
    );
    assert_eq!(text(&engine, CONTROL), "1 1 2");
    assert_eq!(drain(&engine, &clock).await, 0);
    assert_eq!(text(&engine, PINNED_QUEUED), "2");
    assert_eq!(
        confirm(&engine, PauseAction::Resume, &token(&fresh)).await,
        PauseConfirmed::Applied { revision: 2 }
    );
    assert_eq!(drain(&engine, &clock).await, 2);
}

// Given a paused workflow with one queued event and a resume preview
// When the resume's confirmation enters the writer's queue before a new event's admission
// Then the resume commits first and the event is admitted the ordinary way: the watermark
//   stays at 1, its run is queued and pinned like any other, and the drain runs both
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_confirmation_queued_before_an_admission_applies_and_the_event_is_ordinary() {
    let (_dir, clock, engine) = approved_home(&wake_workflow(WORKFLOW, 1)).await;
    transition(&engine, PauseAction::Pause).await;
    admitted(send(&engine, VERIFIER, &event("e-1", "2026-12-09T09:00:00Z")).await);
    assert_eq!(text(&engine, CONTROL), "1 1 1");
    let resume = token(&preview(&engine, PauseAction::Resume));
    let (a, b) = (engine.clone(), engine.clone());
    let (confirmed, admission) = in_writer_order(
        &engine,
        async move { confirm(&a, PauseAction::Resume, &resume).await },
        async move { send(&b, VERIFIER, &event("e-2", "2026-12-09T09:00:00Z")).await },
    )
    .await;
    assert_eq!(confirmed, PauseConfirmed::Applied { revision: 2 });
    admitted(admission);
    assert_eq!(text(&engine, CONTROL), "0 2 1");
    assert_eq!(text(&engine, PINNED_QUEUED), "2");
    assert_eq!(drain(&engine, &clock).await, 2);
}
