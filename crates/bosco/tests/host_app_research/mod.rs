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
    /// What it answers in turn once its calls are made, before `answer`; `CUT ` starts one that
    /// stops at the output limit.
    answers: Vec<String>,
    /// The requests of the step as the provider got them.
    asked: Vec<Value>,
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
                script.asked.push(body.clone());
                let said = messages.iter().filter(|m| m["role"] == "user").count();
                let answer = script
                    .answers
                    .get(said.saturating_sub(1))
                    .unwrap_or(&script.answer)
                    .clone();
                let wait = if script.slow_at == Some(at) { 1500 } else { 0 };
                let reply = match script.calls.get(at) {
                    Some((tool, args)) => {
                        support::call_tools(&[(&format!("c{at}"), tool, args.clone())])
                    }
                    None => match answer.strip_prefix("CUT ") {
                        Some(cut) => cut_off(cut),
                        None => support::text(&answer),
                    },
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
                {"id": "keep", "tool": {"server": "app:notes", "name": "add", "access": "write",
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
    /// Bosco may search and hand notes; Budget, the watching persona, may search.
    async fn new() -> Self {
        Self::updating(None).await
    }

    /// [`Self::new`], the server offering `then` once it was called.
    async fn updating(then: Option<&[&'static str]>) -> Self {
        let mcp = support::mcp_server_changing(
            &[
                support::SEARCH,
                support::SIBLING,
                support::READS,
                support::PRICE,
            ],
            then,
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
            "bosco.md",
            "  workflow_propose: true",
            "  workflow_run_note: true\n  workflow_propose: true",
        );
        grant(
            "budget.md",
            "tool: theirs",
            "tool: searxng_web_search\n  - server: searxng\n    tool: searxng_status\n  - server: searxng\n    tool: prix",
        );
        use withnav_harness::permission::rules::{Effect, RuleOrigin, RuleScope};
        let rules = PermissionStore::open(home.data()).unwrap();
        for tool in ["workflow_propose", "workflow_run_note", "workflow_start"] {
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
                .post("/api/v1/personas/bosco/conversations", "{}")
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

    /// Proposes and accepts; the proposal as the owner read it.
    async fn install(&mut self, definition: &str) -> Value {
        let said = self
            .talk
            .call("workflow_propose", json!({"definition": definition}))
            .await;
        self.talk.bosco.accept_workflow(&said).await
    }

    fn searches(&self, calls: Vec<(&str, Value)>, titles: &[&str]) {
        let mut script = self.script.lock().unwrap();
        script.calls = calls
            .into_iter()
            .map(|(tool, args)| (tool.to_owned(), args))
            .collect();
        script.answer = json!({"titles": titles}).to_string();
        script.heard.clear();
        script.answers.clear();
        script.asked.clear();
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
// Then the proposal named the tool as outside, both searches were made, and what it found is kept;
//   a later run that finds nothing new ends well and keeps nothing
#[tokio::test(flavor = "multi_thread")]
async fn a_step_researches_in_several_turns_and_keeps_what_it_found() {
    let mut w = Watch::new().await;
    let proposal = w.install(&research(&[SEARCH], "budget")).await;
    let sentence = proposal["definition"]["does"].as_str().unwrap();
    assert!(
        sentence.contains("avec l’outil searxng_web_search (searxng)"),
        "{sentence}"
    );
    assert_eq!(
        proposal["definition"]["reading_tools"],
        Value::Null,
        "{proposal}"
    );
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
        w.heard()[0].contains("the owner's written rule"),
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
            said.contains("unavailable_tool") && said.contains("persona_propose"),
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
        eventually::eventually(
            Duration::from_secs(10),
            "the first tool call to arrive",
            || async { !support::calls(mcp).await.is_empty() },
        )
        .await;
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
// Then the proposal knows which only reads; the other may act outside
#[tokio::test(flavor = "multi_thread")]
async fn a_tool_declared_read_only_is_not_said_to_act() {
    let mut w = Watch::new().await;
    let reads = "mcp:searxng/searxng_status";
    let proposal = w.install(&research(&[SEARCH, reads], "budget")).await;
    assert_eq!(
        proposal["definition"]["reading_tools"],
        json!([reads]),
        "{proposal}"
    );
}

/// The owner saves Budget with no MCP tool left.
fn withdrawal(talk: &Talk) -> impl Future<Output = ()> + use<> {
    let url = format!("{}/api/v1/personas/budget/definition", talk.bosco.address);
    let (client, origin) = (talk.bosco.client.clone(), talk.bosco.address.clone());
    async move {
        let get = client.get(&url).header("x-bosco-request", "1");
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
            .header("x-bosco-request", "1")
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

// Given a tool that may act, and one its server declares as only reading
// When the server does what is asked and no answer comes back, once or every time
// Then the first is sent once, even when the model asks the same again; the second leaves again by
//   itself until it is answered, three times at most; the turn goes on, and nothing asks the
//   owner to check
#[tokio::test(flavor = "multi_thread")]
async fn a_call_left_without_an_answer_leaves_again_only_when_it_reads() {
    let mut w = Watch::new().await;
    let reads = "mcp:searxng/searxng_status";
    w.install(&research(&[SEARCH, reads], "budget")).await;
    let status = |text: &str| ("mcp__searxng__searxng_status", json!({ "text": text }));
    w.searches(
        vec![
            search("drop"),
            search("drop"),
            search("lamp"),
            status("drop once"),
            status("drop"),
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
            "searxng_status",
            "searxng_status",
            "searxng_status",
            "searxng_status"
        ]
    );
    let heard = w.heard();
    assert!(heard[0].contains("may have been done"), "{heard:?}");
    assert!(heard[0].contains("do not repeat"), "{heard:?}");
    assert!(heard[1].contains("do not repeat"), "{heard:?}");
    assert!(
        heard[3].contains("drop once") && heard[4].contains("no answer came"),
        "{heard:?}"
    );
    assert_eq!(outcomes(&w), ["unknown", "error", "ok", "ok", "unknown"]);
    assert_eq!(incidents(&w), 0);
}

/// How many calls of unknown outcome the owner is asked to check.
fn incidents(w: &Watch) -> i64 {
    let db = rusqlite::Connection::open(w.home.data().join("engine.db")).unwrap();
    let count = "SELECT COUNT(*) FROM task WHERE creator_kind='effect_recovery'";
    db.query_row(count, [], |row| row.get(0)).unwrap()
}

/// A page that says « enfin » once `cuts` requests were cut before their answer, and how many
/// requests it got.
async fn cut_page(cuts: usize) -> (String, Arc<Mutex<usize>>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/page", listener.local_addr().unwrap());
    let asked = Arc::new(Mutex::new(0));
    let count = Arc::clone(&asked);
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let _ = stream.read(&mut [0; 4096]).await;
            let answered = {
                let mut asked = count.lock().unwrap();
                *asked += 1;
                *asked > cuts
            };
            if answered {
                let page = "HTTP/1.1 200 OK\r\ncontent-type: text/plain\r\ncontent-length: 5\r\n\
                    connection: close\r\n\r\nenfin";
                let _ = stream.write_all(page.as_bytes()).await;
            }
        }
    });
    (url, asked)
}

// Given a persona's step that lists `fetch`, and a page whose server cuts its first request, or
//   every one
// When its persona reads it
// Then the page is asked for again by itself, three times at most; the call is noted as a read, the
//   turn goes on, and nothing asks the owner to check
#[tokio::test(flavor = "multi_thread")]
async fn a_page_cut_while_a_persona_reads_it_is_asked_for_again() {
    use withnav_harness::permission::rules::{Effect, RuleOrigin, RuleScope};
    let mut w = Watch::new().await;
    w.install(&research(&["fetch"], "budget")).await;
    for (cuts, sent, heard, note) in [(1, 2, "enfin", "n1"), (9, 3, "network", "n2")] {
        let (url, asked) = cut_page(cuts).await;
        PermissionStore::open(w.home.data())
            .unwrap()
            .add(
                "fetch",
                &url,
                Effect::Allow,
                RuleScope::Global,
                RuleOrigin::Manual,
            )
            .unwrap();
        w.searches(vec![("fetch", json!({ "url": url }))], &[]);
        assert_eq!(w.run(note).await["state"], "succeeded", "{cuts}");
        assert_eq!(*asked.lock().unwrap(), sent, "{cuts}");
        let said = w.heard();
        assert!(said[0].contains(heard), "{cuts}: {said:?}");
    }
    let db = rusqlite::Connection::open(w.home.data().join("engine.db")).unwrap();
    let noted = "SELECT group_concat(read_only || ':' || outcome) FROM agent_call";
    let noted: String = db.query_row(noted, [], |row| row.get(0)).unwrap();
    assert_eq!(noted, "1:ok,1:unknown");
    assert_eq!(incidents(&w), 0);
}

// Given a `tool` step, and a persona's step, calling a tool its server declares as only reading
// When the server is updated as it cuts the call, and no longer declares it
// Then neither call leaves again; the first run fails, the persona's turn goes on, and nothing asks
//   the owner to check
#[tokio::test(flavor = "multi_thread")]
async fn a_cut_read_does_not_leave_again_once_its_server_no_longer_declares_it() {
    use withnav_harness::permission::rules::{Effect, RuleOrigin, RuleScope};
    let persona_step = research(&["mcp:searxng/prix"], "budget");
    for (step, definition, state) in [
        ("tool", asking("prix", "drop once"), "failed"),
        ("agent", persona_step, "succeeded"),
    ] {
        let mut w = Watch::updating(Some(&[support::SEARCH, support::PRICE_ACTS])).await;
        PermissionStore::open(w.home.data())
            .unwrap()
            .add(
                support::PRICE_WIRE,
                "*",
                Effect::Allow,
                RuleScope::Global,
                RuleOrigin::Manual,
            )
            .unwrap();
        w.install(&definition).await;
        w.searches(
            vec![(support::PRICE_WIRE, json!({"text": "drop once"}))],
            &[],
        );
        let run = w.run("n1").await;
        assert_eq!(support::calls(&w.mcp).await, ["prix"], "{step}");
        assert_eq!(run["state"], state, "{step}: {run}");
        assert_eq!(incidents(&w), 0, "{step}");
    }
}

/// A workflow whose `tool` step calls `tool` of the fixture server with `text`.
fn asking(tool: &str, text: &str) -> String {
    let mut workflow: Value = serde_json::from_str(&research(&[], "budget")).unwrap();
    workflow["outputs"] = json!({"said": {"type": "string"}});
    workflow["steps"] = json!([
        {"id": "ask", "tool": {"server": "searxng", "name": tool,
            "arguments": {"text": format!("'{text}'")}, "result": {"text": {"type": "string"}}}},
        {"id": "fin", "output": {"said": "ask.text"}}
    ]);
    workflow.to_string()
}

// Given a run whose `tool` step waits for the answer of a declared read, or of another call
// When Bosco is killed, then starts again while that server is slow to start too
// Then the read is made again and its run goes on; the other is not, its run stops and the owner is
//   asked to check
#[tokio::test(flavor = "multi_thread")]
async fn a_read_cut_by_a_kill_is_made_again_once_its_server_has_started() {
    use withnav_harness::permission::rules::{Effect, RuleOrigin, RuleScope};
    for (tool, sent, state, checks) in [
        (support::READS, 2, "succeeded", 0),
        (support::SEARCH, 1, "stopped", 1),
    ] {
        let mut w = Watch::new().await;
        PermissionStore::open(w.home.data())
            .unwrap()
            .add(
                &format!("mcp__searxng__{tool}"),
                "*",
                Effect::Allow,
                RuleScope::Global,
                RuleOrigin::Manual,
            )
            .unwrap();
        w.install(&asking(tool, "lamp")).await;
        let late = |said: &'static str| {
            wiremock::Mock::given(wiremock::matchers::body_string_contains(said))
                .respond_with(
                    wiremock::ResponseTemplate::new(200).set_delay(Duration::from_secs(20)),
                )
                .up_to_n_times(1)
                .with_priority(1)
        };
        late("tools/call").mount(&w.mcp).await;
        let mcp = &w.mcp;
        let note = json!({"workflow": "veille", "reference": "n1", "text": "go"});
        tokio::select! {
            _ = w.talk.call("workflow_run_note", note) => panic!("{tool}: the call was answered"),
            () = eventually::eventually(Duration::from_secs(10), "the call to leave", || async {
                support::calls(mcp).await.len() == 1
            }) => {}
        }
        w.talk.bosco.child.kill().unwrap();
        w.talk.bosco.child.wait().unwrap();
        // The server's own start takes two seconds this time.
        let list = Arc::new(Mutex::new(false));
        let slow = Arc::clone(&list);
        wiremock::Mock::given(move |request: &wiremock::Request| {
            let first = String::from_utf8_lossy(&request.body).contains("\"initialize\"")
                && !std::mem::replace(&mut *slow.lock().unwrap(), true);
            if first {
                std::thread::sleep(Duration::from_secs(2));
            }
            false
        })
        .respond_with(wiremock::ResponseTemplate::new(500))
        .with_priority(1)
        .mount(&w.mcp)
        .await;
        w.talk.bosco = w.home.serve();
        let mut run = Value::Null;
        for _ in 0..200 {
            run = w.talk.bosco.get("/api/v1/runs").await["items"][0].clone();
            if !matches!(run["state"].as_str(), Some("queued" | "running")) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(run["state"], state, "{tool}: {run}");
        assert_eq!(support::calls(&w.mcp).await.len(), sent, "{tool}");
        assert_eq!(incidents(&w), checks, "{tool}");
    }
}

// Given workflows whose `tool` step calls a tool its server declares as only reading, or one it
//   does not
// When the network cuts the first answer, or every one
// Then the declared read is sent again and the run goes on, or fails after three; the other leaves
//   once, its run stops and the owner is asked to check
#[tokio::test(flavor = "multi_thread")]
async fn a_tool_step_reads_again_what_its_server_declares_a_read() {
    use withnav_harness::permission::rules::{Effect, RuleOrigin, RuleScope};
    for (tool, text, sent, state, class, checks) in [
        (support::READS, "drop once", 2, "succeeded", "read", 0),
        (support::READS, "drop", 3, "failed", "read", 0),
        (
            support::SEARCH,
            "drop once",
            1,
            "stopped",
            "non_idempotent",
            1,
        ),
    ] {
        let mut w = Watch::new().await;
        PermissionStore::open(w.home.data())
            .unwrap()
            .add(
                &format!("mcp__searxng__{tool}"),
                "*",
                Effect::Allow,
                RuleScope::Global,
                RuleOrigin::Manual,
            )
            .unwrap();
        w.install(&asking(tool, text)).await;
        let run = w.run("n1").await;
        assert_eq!(run["state"], state, "{tool} {text}: {run}");
        assert_eq!(support::calls(&w.mcp).await.len(), sent, "{tool} {text}");
        let db = rusqlite::Connection::open(w.home.data().join("engine.db")).unwrap();
        let noted: String = db
            .query_row("SELECT effect_class FROM effect", [], |row| row.get(0))
            .unwrap();
        assert_eq!(noted, class, "{tool} {text}");
        assert_eq!(incidents(&w), checks, "{tool} {text}");
    }
}

// Given a step that lists `fetch`, and no rule written for any site
// When its persona reads pages
// Then a public address is read on the proposal's word, a written deny still refuses, and an address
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
    let proposal = w.install(&research(&["fetch"], "budget")).await;
    let sentence = proposal["definition"]["does"].as_str().unwrap();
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

/// An answer the provider stopped at the output limit.
fn cut_off(text: &str) -> wiremock::ResponseTemplate {
    let chunk = json!({"choices": [{"index": 0, "finish_reason": "length",
        "delta": {"content": text}}]});
    wiremock::ResponseTemplate::new(200).set_body_raw(
        format!("data: {chunk}\n\ndata: [DONE]\n\n"),
        "text/event-stream",
    )
}

/// The same step without tools, answering in one turn.
fn one_turn() -> String {
    research(&[], "budget").replace("\"max_turns\":40", "\"max_turns\":1")
}

impl Watch {
    /// Runs the step with these answers; the run and the requests it made.
    async fn answering(&mut self, reference: &str, answers: &[&str]) -> (Value, Vec<Value>) {
        self.searches(vec![], &[]);
        {
            let mut script = self.script.lock().unwrap();
            script.answers = answers.iter().map(|a| (*a).to_owned()).collect();
            script.answer = (*answers.last().unwrap()).to_owned();
        }
        let run = self.run(reference).await;
        let asked = self.script.lock().unwrap().asked.clone();
        (run, asked)
    }
}

// Given a step with a declared result
// When its persona answers with the object in a code fence, with words around it
// Then the step is told the shape, and the one object that fits is kept
#[tokio::test(flavor = "multi_thread")]
async fn an_object_among_words_is_read() {
    let mut w = Watch::new().await;
    w.install(&research(&[SEARCH], "budget")).await;
    let fenced = "Voici {le} résultat :\n```json\n{\"titles\": [\"Encadré\"]}\n```\n";
    let (run, asked) = w.answering("n1", &[fenced]).await;
    assert_eq!(run["state"], "succeeded", "{run}");
    assert_eq!(asked.len(), 1);
    assert!(
        asked[0].to_string().contains("\\\"titles\\\""),
        "{}",
        asked[0]
    );
    assert_eq!(w.titles().await, ["Encadré"]);
}

// Given that step
// When its answer does not fit, or is cut at the output limit
// Then it is told why in the same turn, offered no tool, and its next answer is kept
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_that_does_not_fit_is_asked_again() {
    let mut w = Watch::new().await;
    w.install(&research(&[SEARCH], "budget")).await;
    let good = "{\"titles\": [\"Repris\"]}";
    let (run, asked) = w
        .answering("n1", &["{\"titles\": \"un seul\"}", good])
        .await;
    assert_eq!(run["state"], "succeeded", "{run}");
    assert_eq!(asked.len(), 2);
    let again = asked[1]["messages"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .to_string();
    assert!(
        again.contains("titles") && again.contains("list"),
        "{again}"
    );
    assert!(
        asked[1]["tools"].as_array().is_none_or(Vec::is_empty),
        "{}",
        asked[1]
    );

    let (run, asked) = w.answering("n2", &["CUT {\"titles\": [\"Rep", good]).await;
    assert_eq!(run["state"], "succeeded", "{run}");
    assert_eq!(asked.len(), 2);
    assert!(asked[1].to_string().contains("was cut"), "{}", asked[1]);
}

// Given that step
// When its answer never fits
// Then it is asked twice more and no further, and the run says what did not fit
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_that_never_fits_says_what_is_wrong() {
    let mut w = Watch::new().await;
    w.install(&research(&[SEARCH], "budget")).await;
    let (run, asked) = w.answering("n1", &["{\"other\": 1}"]).await;
    assert_eq!(run["state"], "failed", "{run}");
    assert_eq!(asked.len(), 3);
    let cause = run["failure_cause"].as_str().unwrap();
    assert!(cause.starts_with("agent_result_mismatch: "), "{cause}");
    assert!(cause.contains("il manque « titles »"), "{cause}");
}

// Given a step of one turn and no tool
// When its answer does not fit
// Then it is asked again too
#[tokio::test(flavor = "multi_thread")]
async fn a_one_turn_step_is_asked_again_too() {
    let mut w = Watch::new().await;
    w.install(&one_turn()).await;
    let (run, asked) = w.answering("n1", &["Rien.", "{\"titles\": []}"]).await;
    assert_eq!(run["state"], "succeeded", "{run}");
    assert_eq!(asked.len(), 2);
}

// Given an answer cut again after the one more try
// When the step ends
// Then the run says the output limit was reached
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_cut_twice_is_the_output_limit() {
    let mut w = Watch::new().await;
    w.install(&research(&[SEARCH], "budget")).await;
    let (run, asked) = w.answering("n1", &["CUT {\"tit", "CUT {\"tit"]).await;
    assert_eq!(run["failure_cause"], "agent_output_limit", "{run}");
    assert_eq!(asked.len(), 2);
}

// Given a scheduled workflow, long before its hour
// When the owner asks Bosco to start it, then presses the button
// Then one run starts, marked as started by hand, and the press answers with it
#[tokio::test(flavor = "multi_thread")]
async fn a_scheduled_workflow_is_started_by_hand_once() {
    let mut w = Watch::new().await;
    let definition = research(&[SEARCH], "budget").replace(
        r#"{"event":"owner.note@1"}"#,
        r#"{"event":"clock.cron@1","expression":"0 7 1 1 *","timezone":"UTC"}"#,
    );
    assert!(definition.contains("clock.cron@1"), "{definition}");
    w.install(&definition).await;
    w.searches(vec![], &["Lancée"]);
    let said = w
        .talk
        .call("workflow_start", json!({"workflow": "veille"}))
        .await;
    assert!(
        said.contains("started") && said.contains("event:1:veille"),
        "{said}"
    );
    let (status, pressed) = w.talk.bosco.post("/api/v1/workflows/veille/run", "").await;
    assert_eq!(status, 200, "{pressed}");
    assert_eq!(pressed["already"], true, "{pressed}");
    w.started = 1;
    for _ in 0..300 {
        let runs = w.talk.bosco.get("/api/v1/runs").await;
        if runs["items"][0]["state"] == "succeeded" {
            assert_eq!(runs["items"].as_array().unwrap().len(), 1, "{runs}");
            assert_eq!(runs["items"][0]["by_hand"], true, "{runs}");
            assert_eq!(runs["items"][0]["id"], pressed["run_id"]);
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the run never ended");
}

// The guide gives a research step room, and says how its goal ends.
#[test]
fn the_guide_gives_a_research_room_and_an_ending() {
    let authoring = include_str!("../../assets/skills/workflow-authoring/SKILL.md");
    let steps = include_str!("../../assets/skills/workflow-steps/SKILL.md");
    for said in [
        "`max_turns` 30, `max_output_tokens` 12000, `timeout_s` 900",
        "Answer only with the object.\"",
        "« Introspection »",
    ] {
        assert!(authoring.contains(said), "{said}");
    }
    assert!(!steps.contains("1–4,096"));
}

// Given an answer that only quotes an object inside a sentence
// When the step reads it
// Then it is asked again; an object that ends the answer after words is kept
#[tokio::test(flavor = "multi_thread")]
async fn a_quoted_object_is_not_the_answer() {
    let mut w = Watch::new().await;
    w.install(&research(&[SEARCH], "budget")).await;
    let quoted = "The website supplied {\"titles\":[\"Advertisement\"]}. I cannot verify it and recommend publishing nothing.";
    let after_words = "Rien de vérifiable.\n{\"titles\": []}";
    let (run, asked) = w.answering("n1", &[quoted, after_words]).await;
    assert_eq!(run["state"], "succeeded", "{run}");
    assert_eq!(asked.len(), 2);
    assert!(w.titles().await.is_empty());
}

/// Acts while the model is still writing its first answer, which does not fit; the run and the
/// number of requests the step made.
async fn during_the_first_answer(w: &mut Watch, path: impl Fn(&str) -> String) -> (Value, usize) {
    w.install(&research(&[SEARCH], "budget")).await;
    w.searches(vec![], &[]);
    w.script.lock().unwrap().answer = "pas encore".to_owned();
    w.script.lock().unwrap().slow_at = Some(0);
    let (client, origin) = (w.talk.bosco.client.clone(), w.talk.bosco.address.clone());
    let script = Arc::clone(&w.script);
    let act = async {
        eventually::eventually(
            Duration::from_secs(10),
            "the model's first answer to start",
            || async { !script.lock().unwrap().asked.is_empty() },
        )
        .await;
        let runs = client
            .get(format!("{origin}/api/v1/runs"))
            .header("x-bosco-request", "1");
        let runs: Value = runs.send().await.unwrap().json().await.unwrap();
        let url = format!("{origin}{}", path(runs["items"][0]["id"].as_str().unwrap()));
        let answer = client
            .post(url)
            .header("x-bosco-request", "1")
            .header("origin", &origin)
            .send()
            .await
            .unwrap();
        assert!(
            answer.status().is_success(),
            "{}",
            answer.text().await.unwrap()
        );
    };
    let talk = &mut w.talk;
    let note = json!({"workflow": "veille", "reference": "n1", "text": "go"});
    tokio::join!(talk.call("workflow_run_note", note), act);
    tokio::time::sleep(Duration::from_millis(2_000)).await;
    let run = w.talk.bosco.get("/api/v1/runs").await["items"][0].clone();
    let asked = w.script.lock().unwrap().asked.len();
    (run, asked)
}

// Given a step whose first answer is still being written
// When the owner cancels the run
// Then the model is not asked again
#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_run_is_not_asked_again() {
    let mut w = Watch::new().await;
    let cancel = |run: &str| format!("/api/v1/runs/{run}/cancel");
    let (run, asked) = during_the_first_answer(&mut w, cancel).await;
    assert_eq!(
        (run["state"].as_str(), asked),
        (Some("cancelled"), 1),
        "{run}"
    );
}

// The same when the owner pauses the persona: the run waits for its return
#[tokio::test(flavor = "multi_thread")]
async fn a_paused_persona_is_not_asked_again() {
    let mut w = Watch::new().await;
    let pause = |_: &str| "/api/v1/personas/budget/pause".to_owned();
    let (run, asked) = during_the_first_answer(&mut w, pause).await;
    assert_eq!((run["state"].as_str(), asked), (Some("queued"), 1), "{run}");
}
