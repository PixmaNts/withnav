use super::*;
use crate::CardAnswered;
use assistant_api::web::{CardQuery, RunQuery};
use serde_json::Value;
use std::time::Duration;

/// One hour, in seconds.
const HOUR: Duration = Duration::from_secs(3600);

/// A workflow that asks the owner between `keep` and `drop`, writing `chosen` on every route.
fn ask_workflow() -> Value {
    json!({"lang":1,"kind":"workflow","id":"choix","persona":"budget","mode":"parallel",
        "sensitivity":"private","inputs":[],"subscribe":[{"event":"owner.note@1"}],
        "limits":{"allowance_s":60},"outputs":{"chosen":{"type":"boolean"}},"steps":[
        {"id":"which","ask":{
            "context":"event.payload.text",
            "options":["keep","drop"],
            "on_answer":{
                "keep":[{"id":"kept","output":{"chosen":"True"}}],
                "drop":[{"id":"dropped","output":{"chosen":"False"}}]},
            "on_refused":[{"id":"refused","output":{"chosen":"False"}}]}}]})
}

/// Proposes and approves `workflow` in `engine`; returns the workflow id it names.
pub(super) async fn approved(engine: &Engine, workflow: &Value) -> String {
    let id = workflow["id"].as_str().unwrap().to_owned();
    let Proposal::Proposed { card, .. } = engine
        .propose_workflow(serde_json::to_vec(workflow).unwrap())
        .await
        .unwrap()
    else {
        panic!("the ask workflow was refused");
    };
    engine
        .answer_card(&card.id, &card.binding, "approve", Surface::Web)
        .await
        .unwrap();
    id
}

pub(super) async fn pending_card(engine: &Engine, run_id: &str) -> assistant_api::web::CardItem {
    let cards = engine
        .cards(&CardQuery {
            state: Some("pending".into()),
            ..Default::default()
        })
        .unwrap();
    let mut matching: Vec<_> = cards
        .items
        .into_iter()
        .filter(|c| match &c.subject {
            assistant_api::web::CardSubject::Step { run_id: r, .. } => r == run_id,
            _ => false,
        })
        .collect();
    assert_eq!(matching.len(), 1, "one pending ask card for the run");
    matching.remove(0)
}

pub(super) fn run_state(engine: &Engine, run_id: &str) -> String {
    engine
        .runs(&RunQuery::default())
        .unwrap()
        .items
        .into_iter()
        .find(|r| r.id == run_id)
        .unwrap()
        .state
}

/// The number of step cards (ask cards), excluding the change card a proposal left behind.
pub(super) fn step_cards(engine: &Engine) -> usize {
    engine
        .cards(&CardQuery::default())
        .unwrap()
        .items
        .into_iter()
        .filter(|c| matches!(c.subject, assistant_api::web::CardSubject::Step { .. }))
        .count()
}

/// Given an approved ask workflow on the owner's notes
/// When a note runs, the owner answers one option, and the engine drains
/// Then the run first waits behind one pending card bound to its step, then resumes through the
///   chosen branch and succeeds, writing the branch's output, with exactly one card throughout
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ask_step_waits_then_answers_and_finishes() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ControlledClock::new(morning());
    let engine = open(&dir.path().join("engine.db"), &clock);
    approved(&engine, &ask_workflow()).await;

    let NoteSubmitted::Started(first) = engine
        .run_owner_note("choix", "R-1", "Garder cette facture ?", None)
        .await
        .unwrap()
    else {
        panic!("the note was not started");
    };
    assert_eq!(
        first.state.as_deref(),
        Some("waiting"),
        "the run waits at its ask"
    );

    let card = pending_card(&engine, &first.run_id).await;
    assert_eq!(card.options, ["keep", "drop"]);
    assert_eq!(card.request["context"], "Garder cette facture ?");
    // Read again from the store, as the page and Telegram do.
    let read = engine.card(&card.id).unwrap().unwrap();
    assert_eq!(
        serde_json::to_value(read.display.expect("a question carries its context")).unwrap(),
        json!({"blocks": [{"type": "text", "text": "Garder cette facture ?"}]})
    );
    assert_eq!(
        card.subject,
        assistant_api::web::CardSubject::Step {
            run_id: first.run_id.clone(),
            node_id: "which".into(),
            iteration: 0,
        }
    );

    let CardAnswered::Answered(answered) = engine
        .answer_card(&card.id, &card.binding, "keep", Surface::Web)
        .await
        .unwrap()
    else {
        panic!("the answer was not accepted");
    };
    assert_eq!(answered.state, "approved");

    assert_eq!(
        engine.drain_runs().await.unwrap(),
        1,
        "the run resumes and finishes"
    );
    assert_eq!(run_state(&engine, &first.run_id), "succeeded");
    let detail = engine.run(&first.run_id).unwrap().unwrap();
    assert_eq!(detail.outputs[0].name, "chosen");
    assert_eq!(detail.outputs[0].value, serde_json::json!(true));
    assert_eq!(
        detail
            .path
            .iter()
            .map(|s| s.node_id.as_str())
            .collect::<Vec<_>>(),
        ["which", "kept"]
    );
    // The ask's answer is its node result, never a readable value.
    let results = engine
        .store
        .text_for_test("SELECT result FROM node_result WHERE node_id='which'")
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&results).unwrap()["answer"],
        "keep"
    );
    // One card, answered: no second card was created on the resume.
    assert_eq!(step_cards(&engine), 1);
}

// Given an engine built with quiet hours ending at 07:00 and a non-urgent ask workflow
// When a note parks the run behind its card at 23:00 Paris
// Then the card expires at 08:00 Paris, one hour after the configured quiet hours end
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_card_deadline_uses_the_configured_quiet_hours() {
    use assistant_core::time::quiet::QuietHours;
    use assistant_core::time::zone::PARIS;
    use time::format_description::well_known::Rfc3339;

    let dir = tempfile::tempdir().unwrap();
    let night = time::OffsetDateTime::parse("2026-12-09T23:00:00+01:00", &Rfc3339).unwrap();
    let clock = ControlledClock::new(SystemTime::from(night));
    let quiet = QuietHours::parse("22:00", "07:00").unwrap();
    let engine = Engine::open_with_clock_and_quiet(
        dir.path().join("engine.db"),
        Arc::new(clock.clone()),
        quiet,
    )
    .unwrap();
    engine.set_personas(["coordinator", "budget", "ops", "shopper"]);
    approved(&engine, &ask_workflow()).await;
    let NoteSubmitted::Started(started) = engine
        .run_owner_note("choix", "R-1", "que faire ?", None)
        .await
        .unwrap()
    else {
        panic!("the note was not started");
    };
    let card = pending_card(&engine, &started.run_id).await;
    let expires = time::OffsetDateTime::parse(&card.expires_at, &Rfc3339).unwrap();
    let local = assistant_core::time::zone::to_local(expires, &PARIS).unwrap();
    assert_eq!(
        (local.hour(), local.minute()),
        (8, 0),
        "configured quiet hours end at 07:00, so the deadline is 08:00: {}",
        card.expires_at
    );
}

/// Given the same workflow
/// When the owner refuses the card, and separately when an answer comes as `drop`
/// Then the run succeeds through `on_refused` or the `drop` branch accordingly, with no new card
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_or_dropped_ask_takes_its_branch() {
    for (option, expected) in [("refuse", false), ("drop", false), ("keep", true)] {
        let dir = tempfile::tempdir().unwrap();
        let clock = ControlledClock::new(morning());
        let engine = open(&dir.path().join("engine.db"), &clock);
        approved(&engine, &ask_workflow()).await;
        let NoteSubmitted::Started(first) = engine
            .run_owner_note("choix", "R-1", "que faire ?", None)
            .await
            .unwrap()
        else {
            panic!("the note was not started");
        };
        let card = pending_card(&engine, &first.run_id).await;
        engine
            .answer_card(&card.id, &card.binding, option, Surface::Web)
            .await
            .unwrap();
        assert_eq!(engine.drain_runs().await.unwrap(), 1);
        let detail = engine.run(&first.run_id).unwrap().unwrap();
        assert_eq!(detail.item.state, "succeeded");
        assert_eq!(detail.outputs[0].value, serde_json::json!(expected));
    }
}

/// Given an ask card past its deadline
/// When the engine drains
/// Then the card expires and counts as a refusal: the run resumes into `on_refused` alone, with no
///   owner answering
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ask_expires_into_on_refused_without_the_owner() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ControlledClock::new(morning());
    let engine = open(&dir.path().join("engine.db"), &clock);
    approved(&engine, &ask_workflow()).await;
    let NoteSubmitted::Started(first) = engine
        .run_owner_note("choix", "R-1", "que faire ?", None)
        .await
        .unwrap()
    else {
        panic!("the note was not started");
    };
    let card = pending_card(&engine, &first.run_id).await;
    clock.advance(HOUR + Duration::from_secs(1));
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    assert_eq!(run_state(&engine, &first.run_id), "succeeded");
    let detail = engine.run(&first.run_id).unwrap().unwrap();
    assert_eq!(detail.outputs[0].value, serde_json::json!(false));
    assert_eq!(detail.path.last().unwrap().node_id, "refused");
    let expired = engine.card(&card.id).unwrap().unwrap();
    assert_eq!(expired.state, "expired");
}

/// Given a run parked at its ask whose card is already past its deadline but not yet swept
/// When an answer arrives for it anyway
/// Then the card is marked expired, the answer is not taken, the waiting run is requeued and
///   takes `on_refused` on the next drain instead of staying stuck
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_after_expiry_requeues_the_waiting_run_for_on_refused() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ControlledClock::new(morning());
    let engine = open(&dir.path().join("engine.db"), &clock);
    approved(&engine, &ask_workflow()).await;
    let NoteSubmitted::Started(first) = engine
        .run_owner_note("choix", "R-1", "que faire ?", None)
        .await
        .unwrap()
    else {
        panic!("the note was not started");
    };
    let card = pending_card(&engine, &first.run_id).await;
    clock.advance(HOUR + Duration::from_secs(1));
    let answered = engine
        .answer_card(&card.id, &card.binding, "keep", Surface::Web)
        .await
        .unwrap();
    assert!(
        matches!(answered, CardAnswered::NotPending(_)),
        "{answered:?}"
    );
    let run = engine
        .runs(&RunQuery::default())
        .unwrap()
        .items
        .into_iter()
        .find(|run| run.id == first.run_id)
        .unwrap();
    assert_eq!(run.state, "queued");
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    assert_eq!(run_state(&engine, &first.run_id), "succeeded");
    let detail = engine.run(&first.run_id).unwrap().unwrap();
    assert_eq!(detail.outputs[0].value, serde_json::json!(false));
    assert_eq!(detail.path.last().unwrap().node_id, "refused");
    assert_eq!(engine.card(&card.id).unwrap().unwrap().state, "expired");
}

/// Given a run parked at its ask, the engine closed and reopened
/// When the owner answers after the reopen and the engine drains
/// Then the run resumes and finishes without a second card
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answered_ask_survives_a_reopen_without_a_second_card() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let clock = ControlledClock::new(morning());
    let engine = open(&path, &clock);
    approved(&engine, &ask_workflow()).await;
    let NoteSubmitted::Started(first) = engine
        .run_owner_note("choix", "R-1", "que faire ?", None)
        .await
        .unwrap()
    else {
        panic!("the note was not started");
    };
    let card = pending_card(&engine, &first.run_id).await;
    let card_id = card.id.clone();
    let binding = card.binding.clone();
    engine.close();

    let reopened = open(&path, &clock);
    let CardAnswered::Answered(answered) = reopened
        .answer_card(&card_id, &binding, "keep", Surface::Web)
        .await
        .unwrap()
    else {
        panic!("the answer was not accepted after reopen");
    };
    assert_eq!(answered.state, "approved");
    assert_eq!(reopened.drain_runs().await.unwrap(), 1);
    assert_eq!(run_state(&reopened, &first.run_id), "succeeded");
    assert_eq!(step_cards(&reopened), 1);
}

/// Given a proposal approved and a question answered, each just before the engine stops
/// When the engine is reopened, the same answers are given again, and the engine drains
/// Then both cards stay answered, and the run goes on through the chosen branch, once
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_given_just_before_a_restart_stays_answered() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let clock = ControlledClock::new(morning());
    let engine = open(&path, &clock);
    let Proposal::Proposed { card: change, .. } = engine
        .propose_workflow(serde_json::to_vec(&ask_workflow()).unwrap())
        .await
        .unwrap()
    else {
        panic!("the ask workflow was refused");
    };
    engine
        .answer_card(&change.id, &change.binding, "approve", Surface::Web)
        .await
        .unwrap();
    engine.close();

    let engine = open(&path, &clock);
    let again = engine
        .answer_card(&change.id, &change.binding, "approve", Surface::Web)
        .await
        .unwrap();
    assert!(matches!(again, CardAnswered::NotPending(_)), "{again:?}");
    let NoteSubmitted::Started(first) = engine
        .run_owner_note("choix", "R-1", "que faire ?", None)
        .await
        .unwrap()
    else {
        panic!("the note was not started");
    };
    let card = pending_card(&engine, &first.run_id).await;
    engine
        .answer_card(&card.id, &card.binding, "keep", Surface::Web)
        .await
        .unwrap();
    engine.close();

    let engine = open(&path, &clock);
    let again = engine
        .answer_card(&card.id, &card.binding, "drop", Surface::Telegram)
        .await
        .unwrap();
    assert!(matches!(again, CardAnswered::NotPending(_)), "{again:?}");
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    assert_eq!(engine.drain_runs().await.unwrap(), 0);
    assert_eq!(run_state(&engine, &first.run_id), "succeeded");
    let detail = engine.run(&first.run_id).unwrap().unwrap();
    assert_eq!(detail.path.last().unwrap().node_id, "kept");
    assert_eq!(step_cards(&engine), 1);
}

/// Given an ask step nested in an `if` branch
/// When the condition routes into it and the owner answers
/// Then the run waits then succeeds through the answer's branch, like a top-level ask
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ask_nested_in_a_branch_is_answered_normally() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ControlledClock::new(morning());
    let engine = open(&dir.path().join("engine.db"), &clock);
    let mut workflow = ask_workflow();
    let ask = workflow["steps"][0].clone();
    workflow["steps"] = json!([
        {"id": "gate", "if": "event.payload.text.startswith('G')",
         "then": [ask],
         "else": [{"id": "else_out", "output": {"chosen": "False"}}]}
    ]);
    approved(&engine, &workflow).await;
    let NoteSubmitted::Started(first) = engine
        .run_owner_note("choix", "R-1", "Garder ?", None)
        .await
        .unwrap()
    else {
        panic!("the note was not started");
    };
    assert_eq!(first.state.as_deref(), Some("waiting"));
    let card = pending_card(&engine, &first.run_id).await;
    engine
        .answer_card(&card.id, &card.binding, "keep", Surface::Web)
        .await
        .unwrap();
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    let detail = engine.run(&first.run_id).unwrap().unwrap();
    assert_eq!(detail.item.state, "succeeded");
    assert_eq!(detail.outputs[0].value, serde_json::json!(true));
}
