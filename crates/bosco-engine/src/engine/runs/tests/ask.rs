use super::*;
use crate::QuestionAnswered;
use bosco_core::api::web::{RunQuery, RunQuestionQuery};
use serde_json::Value;
use std::time::Duration;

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
    let Proposal::Proposed { proposal, .. } = engine
        .propose_workflow(serde_json::to_vec(workflow).unwrap())
        .await
        .unwrap()
    else {
        panic!("the ask workflow was refused");
    };
    engine
        .accept_definition(&proposal, Vec::new())
        .await
        .unwrap()
        .unwrap();
    id
}

pub(super) async fn pending_question(
    engine: &Engine,
    run_id: &str,
) -> bosco_core::api::web::RunQuestion {
    let questions = engine
        .run_questions(&RunQuestionQuery {
            state: Some("pending".into()),
            ..Default::default()
        })
        .unwrap();
    let mut matching: Vec<_> = questions
        .items
        .into_iter()
        .filter(|c| {
            let bosco_core::api::web::RunQuestionSubject::Step { run_id: r, .. } = &c.subject;
            r == run_id
        })
        .collect();
    assert_eq!(matching.len(), 1, "one pending ask question for the run");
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

/// The number of step questions (ask questions), excluding the change question a proposal left behind.
pub(super) fn step_questions(engine: &Engine) -> usize {
    engine
        .run_questions(&RunQuestionQuery::default())
        .unwrap()
        .items
        .into_iter()
        .filter(|c| {
            matches!(
                c.subject,
                bosco_core::api::web::RunQuestionSubject::Step { .. }
            )
        })
        .count()
}

/// Given an approved ask workflow on the owner's notes
/// When a note runs, the owner answers one option, and the engine drains
/// Then the run first waits behind one pending question bound to its step, then resumes through the
///   chosen branch and succeeds, writing the branch's output, with exactly one question throughout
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

    let question = pending_question(&engine, &first.run_id).await;
    assert_eq!(question.options, ["keep", "drop"]);
    assert_eq!(question.request["context"], "Garder cette facture ?");
    // Read again from the store, as the page and Telegram do.
    let read = engine.run_question(&question.id).unwrap().unwrap();
    assert_eq!(
        serde_json::to_value(read.display.expect("a question carries its context")).unwrap(),
        json!({"blocks": [{"type": "text", "text": "Garder cette facture ?"}]})
    );
    assert_eq!(
        question.subject,
        bosco_core::api::web::RunQuestionSubject::Step {
            run_id: first.run_id.clone(),
            node_id: "which".into(),
            iteration: 0,
        }
    );

    let QuestionAnswered::Answered(answered) = engine
        .answer_run_question(&question.id, &question.binding, "keep", Client::Web)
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
    // One question, answered: no second question was created on the resume.
    assert_eq!(step_questions(&engine), 1);
}

/// Given the same workflow
/// When the owner refuses the question, and separately when an answer comes as `drop`
/// Then the run succeeds through `on_refused` or the `drop` branch accordingly, with no new question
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
        let question = pending_question(&engine, &first.run_id).await;
        engine
            .answer_run_question(&question.id, &question.binding, option, Client::Web)
            .await
            .unwrap();
        assert_eq!(engine.drain_runs().await.unwrap(), 1);
        let detail = engine.run(&first.run_id).unwrap().unwrap();
        assert_eq!(detail.item.state, "succeeded");
        assert_eq!(detail.outputs[0].value, serde_json::json!(expected));
    }
}

/// Given a step's question past its deadline
/// When the engine drains
/// Then the question expires and counts as a refusal: the run resumes into `on_refused` alone, with no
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
    let question = pending_question(&engine, &first.run_id).await;
    clock.advance(crate::run_questions::QUESTION_LIFETIME + Duration::from_secs(1));
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    assert_eq!(run_state(&engine, &first.run_id), "succeeded");
    let detail = engine.run(&first.run_id).unwrap().unwrap();
    assert_eq!(detail.outputs[0].value, serde_json::json!(false));
    assert_eq!(detail.path.last().unwrap().node_id, "refused");
    let expired = engine.run_question(&question.id).unwrap().unwrap();
    assert_eq!(expired.state, "expired");
}

/// Given a run parked at its ask whose question is already past its deadline but not yet swept
/// When an answer arrives for it anyway
/// Then the question is marked expired, the answer is not taken, the waiting run is requeued and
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
    let question = pending_question(&engine, &first.run_id).await;
    clock.advance(crate::run_questions::QUESTION_LIFETIME + Duration::from_secs(1));
    let answered = engine
        .answer_run_question(&question.id, &question.binding, "keep", Client::Web)
        .await
        .unwrap();
    assert!(
        matches!(answered, QuestionAnswered::NotPending(_)),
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
    assert_eq!(
        engine.run_question(&question.id).unwrap().unwrap().state,
        "expired"
    );
}

/// Given a run parked at its ask, the engine closed and reopened
/// When the owner answers after the reopen and the engine drains
/// Then the run resumes and finishes without a second question
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answered_ask_survives_a_reopen_without_a_second_question() {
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
    let question = pending_question(&engine, &first.run_id).await;
    let question_id = question.id.clone();
    let binding = question.binding.clone();
    engine.close();

    let reopened = open(&path, &clock);
    let QuestionAnswered::Answered(answered) = reopened
        .answer_run_question(&question_id, &binding, "keep", Client::Web)
        .await
        .unwrap()
    else {
        panic!("the answer was not accepted after reopen");
    };
    assert_eq!(answered.state, "approved");
    assert_eq!(reopened.drain_runs().await.unwrap(), 1);
    assert_eq!(run_state(&reopened, &first.run_id), "succeeded");
    assert_eq!(step_questions(&reopened), 1);
}

/// Given a proposal approved and a question answered, each just before the engine stops
/// When the engine is reopened, the same answers are given again, and the engine drains
/// Then both questions stay answered, and the run goes on through the chosen branch, once
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_given_just_before_a_restart_stays_answered() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let clock = ControlledClock::new(morning());
    let engine = open(&path, &clock);
    let Proposal::Proposed {
        proposal: change, ..
    } = engine
        .propose_workflow(serde_json::to_vec(&ask_workflow()).unwrap())
        .await
        .unwrap()
    else {
        panic!("the ask workflow was refused");
    };
    engine
        .accept_definition(&change, Vec::new())
        .await
        .unwrap()
        .unwrap();
    engine.close();

    let engine = open(&path, &clock);
    let again = engine
        .accept_definition(&change, Vec::new())
        .await
        .unwrap()
        .unwrap_err();
    assert_eq!(again[0].code, "not_open", "{again:?}");
    let NoteSubmitted::Started(first) = engine
        .run_owner_note("choix", "R-1", "que faire ?", None)
        .await
        .unwrap()
    else {
        panic!("the note was not started");
    };
    let question = pending_question(&engine, &first.run_id).await;
    engine
        .answer_run_question(&question.id, &question.binding, "keep", Client::Web)
        .await
        .unwrap();
    engine.close();

    let engine = open(&path, &clock);
    let again = engine
        .answer_run_question(&question.id, &question.binding, "drop", Client::Telegram)
        .await
        .unwrap();
    assert!(
        matches!(again, QuestionAnswered::NotPending(_)),
        "{again:?}"
    );
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    assert_eq!(engine.drain_runs().await.unwrap(), 0);
    assert_eq!(run_state(&engine, &first.run_id), "succeeded");
    let detail = engine.run(&first.run_id).unwrap().unwrap();
    assert_eq!(detail.path.last().unwrap().node_id, "kept");
    assert_eq!(step_questions(&engine), 1);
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
    let question = pending_question(&engine, &first.run_id).await;
    engine
        .answer_run_question(&question.id, &question.binding, "keep", Client::Web)
        .await
        .unwrap();
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    let detail = engine.run(&first.run_id).unwrap().unwrap();
    assert_eq!(detail.item.state, "succeeded");
    assert_eq!(detail.outputs[0].value, serde_json::json!(true));
}
