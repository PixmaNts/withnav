//! A persona's step that researches with MCP tools: several searches and then an answer the next
//! step keeps, each refusal said to the model while the turn goes on, and only the listed tools.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

use super::*;

/// What the persona's model does at each turn of its step, then its answer.
#[derive(Default)]
struct Script {
    calls: Vec<(String, Value)>,
    answer: String,
    /// What it read back from each call.
    heard: Vec<String>,
    /// The turn the model takes its time over, for the owner to act meanwhile.
    slow_at: Option<usize>,
}

/// The models: a conversation's (« call … ») and the persona's step, which follows `script`.
async fn model(script: Arc<Mutex<Script>>) -> wiremock::MockServer {
    let server = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::method("POST"))
        .respond_with(move |request: &wiremock::Request| {
            let body: Value = serde_json::from_slice(&request.body).unwrap_or_default();
            let messages = body["messages"].as_array().cloned().unwrap_or_default();
            let text = |m: &Value| match m["content"].as_str() {
                Some(text) => text.to_owned(),
                None => m["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|part| part["text"].as_str())
                    .collect::<Vec<_>>()
                    .join(" "),
            };
            let system: String = messages
                .iter()
                .filter(|m| m["role"] == "system")
                .map(&text)
                .collect();
            if system.contains("RESEARCH") {
                let mut script = script.lock().unwrap();
                let results: Vec<String> = messages
                    .iter()
                    .filter(|m| m["role"] == "tool")
                    .map(&text)
                    .collect();
                let at = results.len();
                script.heard = results;
                let wait = if script.slow_at == Some(at) { 1500 } else { 0 };
                let reply = match script.calls.get(at) {
                    Some((tool, args)) => {
                        support::call_tools(&[(&format!("c{at}"), tool, args.clone())])
                    }
                    None => support::text(&script.answer),
                };
                return reply.set_delay(Duration::from_millis(wait));
            }
            let Some(last) = messages.iter().rposition(|m| m["role"] == "user") else {
                return support::text("done");
            };
            if messages[last..].iter().any(|m| m["role"] == "tool") {
                return support::text("done");
            }
            let said = text(&messages[last]);
            let Some(start) = said.find("call ") else {
                return support::text("done");
            };
            let (tool, args) = said[start + 5..].trim().split_once(' ').unwrap_or_default();
            support::call_tool(tool, &serde_json::from_str(args).unwrap_or_default())
        })
        .mount(&server)
        .await;
    server
}

const SEARCH: &str = "mcp:searxng/searxng_web_search";
const WIRE: &str = "mcp__searxng__searxng_web_search";

fn research(tools: &[&str], persona: &str) -> String {
    json!({
        "lang": 1, "kind": "workflow", "id": "veille", "persona": persona, "mode": "parallel",
        "sensitivity": "private", "inputs": [], "subscribe": [{"event": "owner.note@1"}],
        "limits": {"allowance_s": 600}, "outputs": {"ok": {"type": "boolean"}},
        "steps": [
            {"id": "think", "agent": {"goal": "RESEARCH what is new.", "arguments": {},
                "tools": tools, "max_turns": 40, "max_output_tokens": 16000, "timeout_s": 600,
                "result": {"type": "object", "properties": {"titles": {"type": "array",
                    "items": {"type": "string"}}}, "required": ["titles"]}}},
            {"id": "each", "loop": {"over": "think.result.titles", "max": 5, "as": "title", "do": [
                {"id": "keep", "tool": {"server": "extension:notes", "name": "add", "access": "write",
                    "arguments": {"title": "title"}, "takes": {"title": "string"},
                    "result": {"count": {"type": "integer"}}}}]}},
            {"id": "fin", "output": {"ok": "True"}}
        ]
    })
    .to_string()
}

const TOML: &str = r#"
id = "notes"
title = "Veille"
api = 1
[views.page]
place = "bar"
[tools.add]
label = "Ranger"
description = "Range un titre."
workflow = "write"
input = { title = "string" }
labels = { title = "Titre" }
"#;
const PROGRAM: &str = r#"
def page():
    rows = sql("SELECT text FROM note ORDER BY id")
    return {"title": "Veille", "summary": str(len(rows)),
            "blocks": [{"type": "list", "items": [{"title": r["text"]} for r in rows]}]}

def add(title):
    sql("INSERT INTO note(text) VALUES (?)", title)
    return {"count": len(sql("SELECT id FROM note"))}
"#;

struct Watch {
    home: Home,
    talk: Talk,
    mcp: wiremock::MockServer,
    script: Arc<Mutex<Script>>,
    started: usize,
    _model: wiremock::MockServer,
}

impl Watch {
    /// The Coordinator may search and hand notes; Budget, the watching persona, may search.
    async fn new() -> Self {
        let mcp = support::mcp_server_changing(
            &[support::SEARCH, support::SIBLING, support::READS],
            None,
        )
        .await;
        let (home, mut talk) = talking(&mcp, &[support::SEARCH]).await;
        let script = Arc::new(Mutex::new(Script::default()));
        let model = model(Arc::clone(&script)).await;
        let config = home.path().join("config");
        let models = config.join("models.json");
        let mut all: Value = serde_json::from_slice(&std::fs::read(&models).unwrap()).unwrap();
        all["providers"]["mock"]["base_url"] = json!(format!("{}/v1", model.uri()));
        std::fs::write(&models, all.to_string()).unwrap();
        let grant = |file: &str, from: &str, to: &str| {
            let path = config.join("personas").join(file);
            let text = std::fs::read_to_string(&path)
                .unwrap()
                .replacen(from, to, 1);
            std::fs::write(&path, text).unwrap();
        };
        grant(
            "coordinator.md",
            "  workflow_propose: true",
            "  workflow_run_note: true\n  workflow_propose: true",
        );
        grant(
            "budget.md",
            "tool: theirs",
            "tool: searxng_web_search\n  - server: searxng\n    tool: searxng_status",
        );
        use withnav_harness::permission::rules::{Effect, RuleOrigin, RuleScope};
        let rules = PermissionStore::open(home.data()).unwrap();
        for tool in ["workflow_propose", "workflow_run_note"] {
            rules
                .add(
                    tool,
                    "*",
                    Effect::Allow,
                    RuleScope::Global,
                    RuleOrigin::Manual,
                )
                .unwrap();
        }
        let mut watch = {
            let _ = talk.bosco.child.kill();
            let _ = talk.bosco.child.wait();
            talk.bosco = home.serve();
            let (status, made) = talk
                .bosco
                .post("/api/v1/personas/coordinator/conversations", "{}")
                .await;
            assert_eq!(status, 200, "{made}");
            talk.id = made["session_id"].as_str().unwrap().to_owned();
            talk.seen = 0;
            Self {
                home,
                talk,
                mcp,
                script,
                _model: model,
                started: 0,
            }
        };
        watch.talk.write(TOML, PROGRAM, "page", json!({})).await;
        watch.talk.approve().await;
        watch
    }

    async fn pending(&mut self) -> Value {
        self.talk.bosco.get("/api/v1/cards?state=pending").await["items"][0].clone()
    }

    /// Proposes and approves; the card as the owner read it.
    async fn install(&mut self, definition: &str) -> Value {
        let said = self
            .talk
            .call("workflow_propose", json!({"definition": definition}))
            .await;
        let card = self.pending().await;
        let id = card["id"]
            .as_str()
            .unwrap_or_else(|| panic!("{said}"))
            .to_owned();
        let shown = self.talk.bosco.get(&format!("/api/v1/cards/{id}")).await;
        let answer = json!({"option": "approve", "binding": card["binding"]});
        let (status, said) = self
            .talk
            .bosco
            .post(&format!("/api/v1/cards/{id}/answer"), answer.to_string())
            .await;
        assert_eq!(status, 200, "{said}");
        shown
    }

    fn searches(&self, calls: Vec<(&str, Value)>, titles: &[&str]) {
        let mut script = self.script.lock().unwrap();
        script.calls = calls
            .into_iter()
            .map(|(tool, args)| (tool.to_owned(), args))
            .collect();
        script.answer = json!({"titles": titles}).to_string();
        script.heard.clear();
    }

    fn heard(&self) -> Vec<String> {
        self.script.lock().unwrap().heard.clone()
    }

    async fn run(&mut self, reference: &str) -> Value {
        self.started += 1;
        self.talk
            .call(
                "workflow_run_note",
                json!({"workflow": "veille", "reference": reference, "text": "go"}),
            )
            .await;
        for _ in 0..300 {
            let runs = self.talk.bosco.get("/api/v1/runs").await;
            let all = runs["items"].as_array().unwrap();
            let ended = |run: &&Value| {
                !matches!(run["state"].as_str(), Some("queued" | "running" | "held"))
            };
            // The newest comes first.
            if all.len() == self.started && all.iter().all(|run| ended(&run)) {
                return all[0].clone();
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("the run never ended");
    }

    async fn titles(&mut self) -> Vec<String> {
        let page = self.talk.bosco.page().await;
        let items = page["display"]["blocks"][0]["items"].as_array();
        items
            .into_iter()
            .flatten()
            .map(|item| item["title"].as_str().unwrap().to_owned())
            .collect()
    }
}

fn search(query: &str) -> (&'static str, Value) {
    (WIRE, json!({"text": query}))
}

// Given a persona that may search, and a workflow whose step lists that tool by name
// When its step searches twice, then answers
// Then the card named the tool as outside, both searches were made, and what it found is kept;
//   a later run that finds nothing new ends well and keeps nothing
#[tokio::test(flavor = "multi_thread")]
async fn a_step_researches_in_several_turns_and_keeps_what_it_found() {
    let mut w = Watch::new().await;
    let card = w.install(&research(&[SEARCH], "budget")).await;
    let sentence = card["change"]["does"].as_str().unwrap();
    assert!(
        sentence.contains("avec l’outil searxng_web_search (searxng)"),
        "{sentence}"
    );
    assert_eq!(card["change"]["reading_tools"], Value::Null, "{card}");
    w.searches(vec![search("rust"), search("lamp")], &["Une nouveauté"]);
    let run = w.run("n1").await;
    assert_eq!(run["state"], "succeeded", "{run}");
    assert_eq!(support::calls(&w.mcp).await.len(), 2);
    let heard = w.heard();
    assert!(heard[1].contains("lamp"), "{heard:?}");
    assert_eq!(w.titles().await, ["Une nouveauté"]);

    w.searches(vec![search("rust")], &[]);
    let run = w.run("n2").await;
    assert_eq!(run["state"], "succeeded", "{run}");
    assert_eq!(w.titles().await, ["Une nouveauté"]);
}

// Given that step
// When a deny rule is written between two searches, the model calls a tool it was not given, and
//   an answer of the server is huge
// Then each call that may not be made is refused in words and the turn goes on to its answer
#[tokio::test(flavor = "multi_thread")]
async fn a_call_that_may_not_be_made_is_said_and_the_turn_goes_on() {
    let mut w = Watch::new().await;
    w.install(&research(&[SEARCH], "budget")).await;
    let sibling = "mcp__searxng__searxng_images";
    w.searches(
        vec![
            (sibling, json!({"text": "x"})),
            search(&"long ".repeat(10_000)),
        ],
        &["Trouvé"],
    );
    let run = w.run("n1").await;
    assert_eq!(run["state"], "succeeded", "{run}");
    assert_eq!(support::calls(&w.mcp).await, ["searxng_web_search"]);
    let heard = w.heard();
    assert!(
        heard[1].len() < 20_000 && heard[1].contains("cut here by Bosco"),
        "{}",
        heard[1].len()
    );

    use withnav_harness::permission::rules::{Effect, RuleOrigin, RuleScope};
    PermissionStore::open(w.home.data())
        .unwrap()
        .add(
            WIRE,
            "*",
            Effect::Deny,
            RuleScope::Global,
            RuleOrigin::Manual,
        )
        .unwrap();
    w.searches(vec![search("rust")], &["Sans recherche"]);
    let run = w.run("n2").await;
    assert_eq!(run["state"], "succeeded", "{run}");
    assert_eq!(support::calls(&w.mcp).await.len(), 1);
    assert!(
        w.heard()[0].contains("a written rule refuses this call"),
        "{:?}",
        w.heard()
    );
    assert_eq!(w.titles().await, ["Trouvé", "Sans recherche"]);
}

// Given that step, and then a server that is gone
// When the persona searches
// Then the model is told and the run goes on with what it answers
#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_is_down_is_said_to_the_model() {
    let mut w = Watch::new().await;
    w.install(&research(&[SEARCH], "budget")).await;
    w.mcp.reset().await;
    w.searches(vec![search("rust")], &["Quand même"]);
    let run = w.run("n1").await;
    assert_eq!(run["state"], "succeeded", "{run}");
    assert!(w.heard()[0].contains("go on without it"), "{:?}", w.heard());
    assert_eq!(w.titles().await, ["Quand même"]);
}

// Given a step that lists a tool its persona is not granted, or a whole server
// When it is proposed
// Then it is refused with what to do
#[tokio::test(flavor = "multi_thread")]
async fn a_tool_the_persona_does_not_hold_is_refused_with_what_to_do() {
    let mut w = Watch::new().await;
    for tool in [
        "mcp:searxng/searxng_images",
        "mcp:searxng",
        "mcp:ailleurs/x",
    ] {
        let definition = research(&[tool], "budget");
        let said = w
            .talk
            .call("workflow_propose", json!({"definition": definition}))
            .await;
        assert!(
            said.contains("unavailable_tool") && said.contains("persona_draft"),
            "{tool}: {said}"
        );
    }
}

// Given that step between two searches
// When the owner withdraws the persona's grant of the tool
// Then the second search is not made, the model is told, and the turn goes on to its answer
#[tokio::test(flavor = "multi_thread")]
async fn a_grant_withdrawn_between_two_turns_stops_the_next_call() {
    let mut w = Watch::new().await;
    w.install(&research(&[SEARCH], "budget")).await;
    w.searches(vec![search("rust"), search("lamp")], &["Trouvé"]);
    w.script.lock().unwrap().slow_at = Some(1);
    let withdraw = withdrawal(&w.talk);
    let mcp = &w.mcp;
    let withdraw = async {
        while support::calls(mcp).await.is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        withdraw.await;
    };
    w.started = 1;
    let talk = &mut w.talk;
    let note = json!({"workflow": "veille", "reference": "n1", "text": "go"});
    tokio::join!(talk.call("workflow_run_note", note), withdraw);
    let run = w.talk.bosco.get("/api/v1/runs").await["items"][0].clone();
    assert_eq!(run["state"], "succeeded", "{run}");
    assert_eq!(support::calls(&w.mcp).await.len(), 1);
    let heard = w.heard();
    assert!(
        heard[1].contains("you are not granted this tool now"),
        "{heard:?}"
    );
}

// Given a tool its server declares read-only, and one it does not
// When a step lists both
// Then the card knows which only reads; the other may act outside
#[tokio::test(flavor = "multi_thread")]
async fn a_tool_declared_read_only_is_not_said_to_act() {
    let mut w = Watch::new().await;
    let reads = "mcp:searxng/searxng_status";
    let card = w.install(&research(&[SEARCH, reads], "budget")).await;
    assert_eq!(card["change"]["reading_tools"], json!([reads]), "{card}");
}

/// The owner saves Budget with no MCP tool left.
fn withdrawal(talk: &Talk) -> impl Future<Output = ()> + use<> {
    let url = format!("{}/api/v1/personas/budget/definition", talk.bosco.address);
    let (client, origin) = (talk.bosco.client.clone(), talk.bosco.address.clone());
    async move {
        let get = client.get(&url).header("x-assistant-request", "1");
        let view: Value = get.send().await.unwrap().json().await.unwrap();
        let tools: Vec<Value> = view["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|group| {
                let granted: Vec<&Value> = group["tools"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|t| t["granted"] == true)
                    .map(|t| &t["name"])
                    .collect();
                json!({"group": group["id"], "whole": group["whole"], "granted": granted})
            })
            .collect();
        let edit = json!({"revision": view["revision"], "description": view["description"],
            "role": view["role"], "model": view["model"]["configured"], "access": view["access"],
            "root": view["root"]["configured"], "tools": tools, "mcp": []});
        let put = client
            .put(&url)
            .header("x-assistant-request", "1")
            .header("origin", &origin)
            .header("content-type", "application/json")
            .body(edit.to_string());
        let answer = put.send().await.unwrap();
        assert!(
            answer.status().is_success(),
            "{}",
            answer.text().await.unwrap()
        );
    }
}

// Given a workflow approved while its persona held the tool
// When the grant is gone before a run starts
// Then the run is made all the same: the model is told when it calls, and answers
#[tokio::test(flavor = "multi_thread")]
async fn a_grant_withdrawn_before_the_run_does_not_fail_it() {
    let mut w = Watch::new().await;
    w.install(&research(&[SEARCH], "budget")).await;
    withdrawal(&w.talk).await;
    w.searches(vec![search("rust")], &["Sans outil"]);
    let run = w.run("n1").await;
    assert_eq!(run["state"], "succeeded", "{run}");
    assert_eq!(support::calls(&w.mcp).await.len(), 0);
    assert!(
        w.heard()[0].contains("you are not granted this tool now"),
        "{:?}",
        w.heard()
    );
}

/// How each call of the steps was recorded, in order.
fn outcomes(w: &Watch) -> Vec<String> {
    let db = rusqlite::Connection::open(w.home.data().join("engine.db")).unwrap();
    db.prepare("SELECT outcome FROM agent_call ORDER BY run_id, seq")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

// Given a tool that may act, and one that only reads
// When the server does what is asked and no answer comes back, and the model asks the same again
// Then the outcome is recorded unknown; the first is not sent again, the second is, and the turn
//   goes on with everything else
#[tokio::test(flavor = "multi_thread")]
async fn an_unknown_outcome_is_not_repeated_unless_the_tool_only_reads() {
    let mut w = Watch::new().await;
    let reads = "mcp:searxng/searxng_status";
    w.install(&research(&[SEARCH, reads], "budget")).await;
    let status = || ("mcp__searxng__searxng_status", json!({"text": "drop"}));
    w.searches(
        vec![
            search("drop"),
            search("drop"),
            search("lamp"),
            status(),
            status(),
        ],
        &["Fini"],
    );
    let run = w.run("n1").await;
    assert_eq!(run["state"], "succeeded", "{run}");
    assert_eq!(
        support::calls(&w.mcp).await,
        [
            "searxng_web_search",
            "searxng_web_search",
            "searxng_status",
            "searxng_status"
        ]
    );
    let heard = w.heard();
    assert!(heard[0].contains("may have been done"), "{heard:?}");
    assert!(heard[0].contains("do not repeat"), "{heard:?}");
    assert!(heard[1].contains("do not repeat"), "{heard:?}");
    assert_eq!(
        outcomes(&w),
        ["unknown", "error", "ok", "unknown", "unknown"]
    );
}

// Given a step that lists `fetch`, and no rule written for any site
// When its persona reads pages
// Then a public address is read on the card's word, a written deny still refuses, and an address
//   of this machine needs a rule that names it
#[tokio::test(flavor = "multi_thread")]
async fn a_listed_fetch_reads_the_web_without_a_rule_for_each_site() {
    use withnav_harness::permission::rules::{Effect, RuleOrigin, RuleScope};
    let mut w = Watch::new().await;
    let local = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::any())
        .respond_with(wiremock::ResponseTemplate::new(200).set_body_string("chez moi"))
        .mount(&local)
        .await;
    let card = w.install(&research(&["fetch"], "budget")).await;
    let sentence = card["change"]["does"].as_str().unwrap();
    assert!(
        sentence.contains("peut lire n’importe quelle page du web"),
        "{sentence}"
    );
    let fetch = |url: String| ("fetch", json!({"url": url}));
    // A name that resolves nowhere: nothing leaves this machine, and no rule was asked for.
    let public = "https://nowhere.invalid/page".to_owned();
    let calls = vec![fetch(public.clone()), fetch(format!("{}/x", local.uri()))];
    w.searches(calls.clone(), &[]);
    assert_eq!(w.run("n1").await["state"], "succeeded");
    let heard = w.heard();
    assert!(!heard[0].contains("rule"), "{heard:?}");
    assert!(
        local.received_requests().await.unwrap().is_empty(),
        "{heard:?}"
    );

    let rules = PermissionStore::open(w.home.data()).unwrap();
    let local_rule = format!("{}/*", local.uri());
    for (pattern, effect) in [
        ("https://nowhere.invalid/*", Effect::Deny),
        (local_rule.as_str(), Effect::Allow),
    ] {
        rules
            .add(
                "fetch",
                pattern,
                effect,
                RuleScope::Global,
                RuleOrigin::Manual,
            )
            .unwrap();
    }
    w.searches(calls, &[]);
    assert_eq!(w.run("n2").await["state"], "succeeded");
    let heard = w.heard();
    assert!(heard[0].contains("rule"), "{heard:?}");
    assert!(heard[1].contains("chez moi"), "{heard:?}");
}
