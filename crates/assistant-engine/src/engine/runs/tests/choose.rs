//! An `ask` step that has the owner pick one item of a list the run computed, or none.

use super::ask::{approved, pending_question, run_state, step_questions};
use super::branch::{fresh, started};
use super::*;
use crate::QuestionAnswered;
use crate::ports::transform::TransformReply;
use crate::test_support::ports::ScriptedTransforms;
use serde_json::Value;
use std::time::Duration;

/// A transform finds cars, the owner picks one, and both arms write what was picked.
pub(crate) fn choose_workflow() -> Value {
    json!({"lang":1,"kind":"workflow","id":"voiture","persona":"budget","mode":"parallel",
        "sensitivity":"private","inputs":[],"subscribe":[{"event":"owner.note@1"}],
        "limits":{"allowance_s":60},
        "outputs":{"chosen":{"type":"string"},"price":{"type":"integer"}},"steps":[
        {"id":"tri","transform":{"program":"{'cars': []}",
            "arguments":{"text":"event.payload.text"},
            "result":{"cars":{"type":"array","items":{"type":"object","required":["price","seller"],
                "properties":{"name":{"type":"string"},"price":{"type":"integer"},
                    "link":{"type":"string"},"note":{"type":"string"},
                    "seller":{"type":"string"}}}}}}},
        {"id":"which","ask":{"context":"'Quelle voiture ?'",
            "choose":{"from":"tri.cars","title":"name","text":"note","value":"price","url":"link"},
            "on_answer":{"chosen":[{"id":"kept","output":{
                "chosen":"which.item.seller",
                "price":"which.item.price"}}]},
            "on_refused":[{"id":"none_taken","output":{"chosen":"'aucune'","price":"0"}}]}}]})
}

fn cars(count: usize) -> Value {
    let cars: Vec<Value> = (1..=count)
        .map(|n| {
            json!({"name": format!("Voiture {n}"), "price": n * 1000,
                "link": format!("https://example.org/{n}"), "note": "Peu servie",
                "seller": format!("Vendeur {n}")})
        })
        .collect();
    json!({ "cars": cars })
}

/// A home with its N1 worker, as a host gives one: a transform is refused without it.
fn home() -> (
    tempfile::TempDir,
    ControlledClock,
    Engine,
    Arc<ScriptedTransforms>,
) {
    let (dir, clock, engine) = fresh();
    let transforms = Arc::new(ScriptedTransforms::default());
    engine.set_transform_runner(transforms.clone());
    (dir, clock, engine, transforms)
}

/// Starts a run of the approved `workflow` whose transform answers `found`.
async fn run_with(
    engine: &Engine,
    transforms: &ScriptedTransforms,
    workflow: &Value,
    found: Value,
    reference: &str,
) -> crate::engine::runs::NoteRun {
    transforms.push_reply(TransformReply::Result(found));
    let id = workflow["id"].as_str().unwrap();
    started(
        engine
            .run_owner_note(id, reference, "cherche", None)
            .await
            .unwrap(),
    )
}

async fn run_found(engine: &Engine, transforms: &ScriptedTransforms, found: Value) -> String {
    approved(engine, &choose_workflow()).await;
    run_with(engine, transforms, &choose_workflow(), found, "R-1")
        .await
        .run_id
}

fn outputs(engine: &Engine, run: &str) -> Vec<(String, Value)> {
    super::branch::route(engine, run).1
}

fn taken(chosen: &str, price: i64) -> Vec<(String, Value)> {
    vec![
        ("chosen".into(), json!(chosen)),
        ("price".into(), json!(price)),
    ]
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owner_takes_one_item_and_later_steps_read_the_frozen_one() {
    let (_dir, _clock, engine, transforms) = home();
    let run = run_found(&engine, &transforms, cars(3)).await;
    assert_eq!(run_state(&engine, &run), "waiting");

    let question = pending_question(&engine, &run).await;
    assert_eq!(question.options, ["1", "2", "3"]);
    let shown = serde_json::to_value(question.display.as_ref().unwrap()).unwrap();
    assert_eq!(
        shown["blocks"][1],
        json!({"type": "list", "numbered": true, "exact": true, "items": [
            {"title": "Voiture 1", "text": "Peu servie", "value": 1000.0, "url": "https://example.org/1"},
            {"title": "Voiture 2", "text": "Peu servie", "value": 2000.0, "url": "https://example.org/2"},
            {"title": "Voiture 3", "text": "Peu servie", "value": 3000.0, "url": "https://example.org/3"}]})
    );
    // Bound whole, the fields nobody shows included.
    assert_eq!(
        question.request["choose"]["items"][1]["seller"],
        "Vendeur 2"
    );

    assert!(matches!(
        engine
            .answer_run_question(&question.id, &question.binding, "4", Client::Web)
            .await
            .unwrap(),
        QuestionAnswered::UnknownOption
    ));
    assert!(!matches!(
        engine
            .answer_run_question(&question.id, &"0".repeat(64), "2", Client::Web)
            .await
            .unwrap(),
        QuestionAnswered::Answered(_)
    ));
    assert!(matches!(
        engine
            .answer_run_question(&question.id, &question.binding, "2", Client::Web)
            .await
            .unwrap(),
        QuestionAnswered::Answered(_)
    ));
    assert!(!matches!(
        engine
            .answer_run_question(&question.id, &question.binding, "3", Client::Web)
            .await
            .unwrap(),
        QuestionAnswered::Answered(_)
    ));
    engine.drain_runs().await.unwrap();
    assert_eq!(run_state(&engine, &run), "succeeded");
    assert_eq!(outputs(&engine, &run), taken("Vendeur 2", 2000));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn none_and_an_expiry_take_the_none_arm() {
    for way in ["refuse", "ignore", "expire"] {
        let (_dir, clock, engine, transforms) = home();
        let run = run_found(&engine, &transforms, cars(2)).await;
        let question = pending_question(&engine, &run).await;
        match way {
            "expire" => {
                clock.advance(crate::run_questions::QUESTION_LIFETIME + Duration::from_secs(1))
            }
            "ignore" => {
                let ignoring = crate::run_questions::Answering {
                    question_id: question.id.clone(),
                    binding: question.binding.clone(),
                    answer: crate::run_questions::Answer::Ignore,
                    client: Client::Web,
                };
                let answered = engine.record_answer(ignoring).await.unwrap();
                assert!(matches!(answered, QuestionAnswered::Answered(c) if c.state == "ignored"));
            }
            _ => {
                engine
                    .answer_run_question(&question.id, &question.binding, "refuse", Client::Web)
                    .await
                    .unwrap();
            }
        }
        engine.drain_runs().await.unwrap();
        assert_eq!(run_state(&engine, &run), "succeeded");
        assert_eq!(outputs(&engine, &run), taken("aucune", 0));
        // Only a « no » reads as one: the run says it got no answer otherwise.
        let path = engine.run(&run).unwrap().unwrap().path;
        let step = path.iter().find(|step| step.node_id == "which").unwrap();
        assert_eq!(step.unanswered, way != "refuse", "{way}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_empty_list_asks_nothing_and_the_run_says_so() {
    let (_dir, _clock, engine, transforms) = home();
    let run = run_found(&engine, &transforms, cars(0)).await;
    assert_eq!(run_state(&engine, &run), "succeeded");
    assert_eq!(step_questions(&engine), 0);
    assert_eq!(outputs(&engine, &run), taken("aucune", 0));
    let path = engine.run(&run).unwrap().unwrap().path;
    let step = path.iter().find(|step| step.node_id == "which").unwrap();
    assert_eq!(serde_json::to_value(step).unwrap()["nothing_found"], true);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_list_that_cannot_be_shown_whole_fails_the_run_without_a_question() {
    let mut untitled = cars(2);
    untitled["cars"][1].as_object_mut().unwrap().remove("name");
    let mut blank = cars(1);
    blank["cars"][0]["name"] = json!("  ");
    let mut heavy = cars(20);
    for car in heavy["cars"].as_array_mut().unwrap() {
        car["seller"] = json!("x".repeat(4000));
    }
    let mut long = cars(1);
    long["cars"][0]["note"] = json!("x".repeat(601));
    let mut link = cars(1);
    link["cars"][0]["link"] = json!("javascript:alert(1)");
    for (found, cause) in [
        (cars(21), "choose_too_many"),
        (untitled, "choose_no_title"),
        (blank, "choose_no_title"),
        (heavy, "choose_too_large"),
        (long, "choose_unshowable"),
        (link, "choose_unshowable"),
    ] {
        let (_dir, _clock, engine, transforms) = home();
        let run = run_found(&engine, &transforms, found).await;
        let detail = engine.run(&run).unwrap().unwrap();
        assert_eq!(detail.item.state, "failed", "{cause}");
        assert_eq!(detail.item.failure_cause.as_deref(), Some(cause));
        assert_eq!(detail.path.last().unwrap().failure.as_deref(), Some(cause));
        assert_eq!(step_questions(&engine), 0);
    }
    let (_dir, _clock, engine, transforms) = home();
    let run = run_found(&engine, &transforms, cars(20)).await;
    assert_eq!(pending_question(&engine, &run).await.options.len(), 20);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_list_waits_over_a_restart_and_goes_with_a_cancelled_run() {
    let (dir, clock, engine, transforms) = home();
    let run = run_found(&engine, &transforms, cars(2)).await;
    let question = pending_question(&engine, &run).await;
    engine.close();
    let engine = open(&dir.path().join("engine.db"), &clock);
    engine.set_transform_runner(transforms.clone());
    assert_eq!(
        pending_question(&engine, &run).await.request,
        question.request
    );
    engine
        .answer_run_question(&question.id, &question.binding, "1", Client::Web)
        .await
        .unwrap();
    engine.drain_runs().await.unwrap();
    assert_eq!(outputs(&engine, &run), taken("Vendeur 1", 1000));

    let cancelled = run_with(&engine, &transforms, &choose_workflow(), cars(2), "R-2").await;
    let question = pending_question(&engine, &cancelled.run_id).await;
    engine.cancel_run(&cancelled.run_id).await.unwrap();
    engine.drain_runs().await.unwrap();
    assert_eq!(run_state(&engine, &cancelled.run_id), "cancelled");
    assert_eq!(
        engine.run_question(&question.id).unwrap().unwrap().state,
        "withdrawn"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_loop_asks_each_list_in_turn() {
    let (_dir, _clock, engine, transforms) = home();
    let mut workflow = choose_workflow();
    workflow["outputs"] = json!({});
    let mut ask = workflow["steps"][1].clone();
    ask["ask"]["on_answer"]["chosen"] = json!([{"id":"kept","task":{"create":{
        "assignee":"owner","title":"which.item.seller","category":"achats","data":{}}}}]);
    ask["ask"]["on_refused"] = json!([]);
    workflow["steps"][0]["transform"]["result"]["rounds"] =
        json!({"type":"array","items":{"type":"string"}});
    workflow["steps"] = json!([workflow["steps"][0].clone(),
        {"id":"each","loop":{"over":"tri.rounds","max":2,"as":"turn","do":[ask]}}]);
    approved(&engine, &workflow).await;
    let mut found = cars(2);
    found["rounds"] = json!(["a", "b"]);
    let run = run_with(&engine, &transforms, &workflow, found, "R-1").await;
    for number in ["2", "1"] {
        let question = pending_question(&engine, &run.run_id).await;
        engine
            .answer_run_question(&question.id, &question.binding, number, Client::Web)
            .await
            .unwrap();
        engine.drain_runs().await.unwrap();
    }
    assert_eq!(run_state(&engine, &run.run_id), "succeeded");
    let tasks = engine.tasks(&TaskQuery::default()).unwrap().items;
    let mut titles: Vec<_> = tasks.iter().map(|task| task.title.clone()).collect();
    titles.sort();
    assert!(
        tasks
            .iter()
            .all(|task| task.provenance == assistant_api::web::Provenance::External)
    );
    assert_eq!(titles, ["Vendeur 1", "Vendeur 2"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_approval_proposal_says_what_he_will_choose_among_and_what_follows() {
    let (_dir, _clock, engine, _) = home();
    let Proposal::Proposed { proposal, .. } = engine
        .propose_workflow(serde_json::to_vec(&choose_workflow()).unwrap())
        .await
        .unwrap()
    else {
        panic!("refused");
    };
    assert_eq!(
        engine
            .proposed_definition(&proposal)
            .unwrap()
            .unwrap()
            .change
            .does,
        "Fait un calcul, puis vous fait choisir un élément, ou aucun, dans la liste « cars » \
         (20 au plus) : si vous en choisissez un, note le résultat chosen et le résultat price ; \
         si vous n’en choisissez aucun, ne répondez pas ou que la liste est vide, note chosen : \
         « aucune » et price : 0."
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_definition_choosing_wrongly_is_refused() {
    let (_dir, _clock, engine, _) = home();
    type Change = fn(&mut Value);
    let cases: [(&str, Change); 8] = [
        ("ask_options_or_choose", |ask| ask["options"] = json!(["a"])),
        ("ask_options_or_choose", |ask| {
            ask.as_object_mut().unwrap().remove("choose");
        }),
        ("choose_from_type", |ask| {
            ask["choose"]["from"] = json!("event.payload.text")
        }),
        ("choose_field", |ask| {
            ask["choose"]["title"] = json!("absent")
        }),
        ("choose_field", |ask| {
            ask["choose"]["title"] = json!("price")
        }),
        ("schema", |ask| ask["choose"]["image"] = json!("link")),
        ("missing_answer", |ask| ask["on_answer"] = json!({})),
        ("unknown_answer_branch", |ask| {
            ask["on_answer"]["other"] = json!([])
        }),
    ];
    for (code, change) in cases {
        let mut workflow = choose_workflow();
        change(&mut workflow["steps"][1]["ask"]);
        let proposal = engine
            .propose_workflow(serde_json::to_vec(&workflow).unwrap())
            .await
            .unwrap();
        let Proposal::Invalid(errors) = proposal else {
            panic!("{code}: {proposal:?}");
        };
        assert!(errors.iter().any(|e| e.code == code), "{code}: {errors:?}");
    }
    // The item is read in the chosen arm only.
    let mut workflow = choose_workflow();
    workflow["steps"][1]["ask"]["on_refused"][0]["output"]["price"] = json!("which.item.price");
    assert!(matches!(
        engine
            .propose_workflow(serde_json::to_vec(&workflow).unwrap())
            .await
            .unwrap(),
        Proposal::Invalid(_)
    ));
}

// The hash is the one the engine gave this definition before a question could offer a list.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_with_options_keeps_its_hash_and_its_proposal() {
    let (_dir, _clock, engine) = fresh();
    let workflow = json!({"lang":1,"kind":"workflow","id":"choix","persona":"budget",
        "mode":"parallel","sensitivity":"private","inputs":[],
        "subscribe":[{"event":"owner.note@1"}],"limits":{"allowance_s":60},"outputs":{},
        "steps":[{"id":"which","ask":{"context":"event.payload.text","options":["keep"],
            "on_answer":{"keep":[]},"on_refused":[]}}]});
    let Proposal::Proposed { proposal, .. } = engine
        .propose_workflow(serde_json::to_vec(&workflow).unwrap())
        .await
        .unwrap()
    else {
        panic!("refused");
    };
    let change = engine
        .proposed_definition(&proposal)
        .unwrap()
        .unwrap()
        .change;
    assert_eq!(
        (change.proposed_hash.as_str(), change.does.as_str()),
        (
            "b35ca1ab611300696f31a058b6ae9a299fbbadcfe0c24a1e1b8ced3d94ccb080",
            "Vous demande de choisir (keep).",
        )
    );
}

// A title is the text of a stranger: it must not write a line, or reorder one, under the numbers.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_shown_title_stays_on_its_line() {
    let (_dir, _clock, engine, transforms) = home();
    let mut found = cars(1);
    found["cars"][0]["name"] = json!("Clio\n2. Offerte\u{202e}");
    let run = run_found(&engine, &transforms, found).await;
    let question = pending_question(&engine, &run).await;
    assert_eq!(
        question.request["choose"]["shown"][0]["title"],
        "Clio 2. Offerte⟨U+202E⟩"
    );
}

// « AB » and « A » + a word joiner + « B » are two offers that would read the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_title_shows_what_it_holds_or_the_run_fails() {
    for name in ["\u{2060}", "\u{200d}\u{00ad}", "\u{3164} "] {
        let (_dir, _clock, engine, transforms) = home();
        let mut found = cars(1);
        found["cars"][0]["name"] = json!(name);
        let run = run_found(&engine, &transforms, found).await;
        let detail = engine.run(&run).unwrap().unwrap();
        assert_eq!(
            detail.item.failure_cause.as_deref(),
            Some("choose_no_title"),
            "{name:?}"
        );
    }
    let (_dir, _clock, engine, transforms) = home();
    let mut found = cars(5);
    for (index, name) in [
        "A\u{2060}B",
        "A\u{200d}B",
        "A\u{00ad}B",
        "A\u{fe0f}B",
        "A\u{e0100}B",
    ]
    .iter()
    .enumerate()
    {
        found["cars"][index]["name"] = json!(name);
    }
    let run = run_found(&engine, &transforms, found).await;
    let question = pending_question(&engine, &run).await;
    let shown = &question.request["choose"]["shown"];
    assert_eq!(shown[0]["title"], "A⟨U+2060⟩B");
    assert_eq!(shown[1]["title"], "A⟨U+200D⟩B");
    assert_eq!(shown[2]["title"], "A⟨U+00AD⟩B");
    assert_eq!(shown[3]["title"], "A⟨U+FE0F⟩B");
    assert_eq!(shown[4]["title"], "A⟨U+E0100⟩B");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_question_knows_when_a_field_of_its_items_is_not_drawn() {
    for (extra, unshown) in [(true, true), (false, false)] {
        let (_dir, _clock, engine, transforms) = home();
        let mut found = cars(2);
        if !extra {
            for car in found["cars"].as_array_mut().unwrap() {
                car["seller"] = json!(null);
            }
        }
        let mut workflow = choose_workflow();
        let seller = &mut workflow["steps"][0]["transform"]["result"]["cars"]["items"];
        seller["required"] = json!(["price"]);
        workflow["steps"][1]["ask"]["on_answer"]["chosen"] = json!([{"id":"kept","output":{
            "chosen":"'x'","price":"which.item.price"}}]);
        approved(&engine, &workflow).await;
        let run = run_with(&engine, &transforms, &workflow, found, "R-1").await;
        let question = pending_question(&engine, &run.run_id).await;
        assert_eq!(question.request["choose"]["unshown"], unshown, "{extra}");
    }
}

/// The choose workflow whose question is a text of the transform, `tri.big`.
fn long_question() -> Value {
    let mut workflow = choose_workflow();
    workflow["steps"][0]["transform"]["result"]["big"] = json!({"type":"string"});
    workflow["steps"][1]["ask"]["context"] = json!("tri.big");
    workflow
}

// An empty list asks nothing, so a question too long to be shown is never shown: the run goes on,
// and a test case of the proposal says what the real run does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_list_is_settled_before_the_question_in_a_run_and_in_a_test_case() {
    for (count, state) in [(0, "succeeded"), (1, "failed")] {
        let (_dir, _clock, engine, transforms) = home();
        let mut found = cars(count);
        found["big"] = json!("x".repeat(17_000));
        let workflow = long_question();
        approved(&engine, &workflow).await;
        let run = run_with(&engine, &transforms, &workflow, found.clone(), "R-1").await;
        assert_eq!(run_state(&engine, &run.run_id), state, "{count}");

        let mut tested = workflow.clone();
        tested["id"] = json!("voiture-essai");
        let Proposal::Proposed { proposal, .. } = engine
            .propose_workflow(serde_json::to_vec(&tested).unwrap())
            .await
            .unwrap()
        else {
            panic!("refused");
        };
        let case = serde_json::from_value(json!({
            "name": "c", "event": {"payload": {"reference": "R-1", "text": "x"}},
            "fixtures": {"tri": found, "which": null}, "expect": {"state": state}}))
        .unwrap();
        let outcome = engine.test_proposal(&proposal, &[case]).await.unwrap();
        let crate::TestCasesOutcome::Ran(report) = outcome else {
            panic!("not run: {outcome:?}");
        };
        assert_eq!(
            report.cases[0].verdict,
            assistant_api::web::TestVerdict::Pass,
            "{:#?}",
            report.cases[0]
        );
    }
}

// Two offers that differ only past the third decimal, or by seconds, are two offers.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_list_to_choose_from_is_written_without_loss() {
    let (_dir, _clock, engine, transforms) = home();
    let mut workflow = choose_workflow();
    workflow["steps"][0]["transform"]["result"]["cars"]["items"]["properties"]["price"] =
        json!({"type":"number"});
    workflow["outputs"]["price"] = json!({"type":"number"});
    let mut found = cars(2);
    for (index, (name, price)) in [
        ("2026-12-20T09:00:01+01:00", 1.2341),
        ("2026-12-20T09:00:02+01:00", 1.2344),
    ]
    .into_iter()
    .enumerate()
    {
        found["cars"][index]["name"] = json!(name);
        found["cars"][index]["price"] = json!(price);
        found["cars"][index]["note"] = json!(format!("2026-12-20T12:30:0{index}+01:00"));
    }
    approved(&engine, &workflow).await;
    let run = run_with(&engine, &transforms, &workflow, found, "R-1").await;
    let question = pending_question(&engine, &run.run_id).await;
    let list = question.display.unwrap().blocks.pop().unwrap();
    let list = assistant_api::display::Display {
        blocks: vec![list],
        ..Default::default()
    };
    let paris = assistant_core::time::zone::named_zone("Europe/Paris")
        .unwrap()
        .1;
    let written = assistant_core::display::literal_text(&list, paris, 4000);
    for said in [
        "20 décembre 2026 à 09:00:01 : 1,2341",
        "20 décembre 2026 à 09:00:02 : 1,2344",
        "20 décembre 2026 à 12:30:01",
    ] {
        assert!(written.contains(said), "{written}");
    }
}
