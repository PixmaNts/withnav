//! Drawn answers and what the owner keeps of them, through the web host's routes: a scripted
//! model draws, the owner keeps the answer in each of the three ways, and it is read or asked
//! again. Every directory is temporary.

use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::body::Body;
use axum::http::Request;
use bosco::BoscoDirs;
use bosco::persona_host::PersonaHost;
use bosco::personas::Persona;
use bosco::web::{Conversations, HostConfig, HostState, router};
use bosco_engine::{Engine, NewTask};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, ResponseTemplate};
use withnav_harness::permission::rules::{Effect, RuleOrigin, RuleScope};
use withnav_harness::permission::store::PermissionStore;

#[path = "support/clock.rs"]
mod clock;
#[path = "support/personas.rs"]
mod support;

const DISPLAYS: &str = "/api/v1/displays";

/// What the model answers to the last message, given how many tools answered since.
type Script = fn(said: &str, answered: usize) -> ResponseTemplate;

struct Host {
    _root: tempfile::TempDir,
    dirs: BoscoDirs,
    engine: Engine,
    personas: PersonaHost,
    app: Router,
    model: MockServer,
    clock: Arc<clock::HandClock>,
}

impl Host {
    /// `judged`: a permission judge finds every call requested, as an owner's model would.
    async fn new(script: Script, judged: bool, mcp: Option<&MockServer>) -> Self {
        let model = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(move |request: &wiremock::Request| {
                let body: Value = serde_json::from_slice(&request.body).unwrap_or_default();
                if request.url.path().ends_with("/systemone") {
                    let answers: serde_json::Map<String, Value> = body["questions"]
                        .as_object()
                        .into_iter()
                        .flatten()
                        .map(|(id, _)| (id.clone(), json!({"type": "noul", "noul": if id == "requested" { 1.0 } else { 0.0 }})))
                        .collect();
                    return ResponseTemplate::new(200).set_body_json(json!({"answers": answers}));
                }
                let messages = body["messages"].as_array().cloned().unwrap_or_default();
                let last = messages.iter().rposition(|m| m["role"] == "user").unwrap_or(0);
                let answered = messages[last..].iter().filter(|m| m["role"] == "tool").count();
                script(&messages[last]["content"].to_string(), answered)
            })
            .mount(&model)
            .await;
        let root = tempfile::tempdir().unwrap();
        let dirs = BoscoDirs::under(&root.path().join("bosco")).unwrap();
        dirs.create().unwrap();
        let mut models = json!({
            "providers": {"mock": {"base_url": format!("{}/v1", model.uri()), "api_key_env": "BOSCO_TEST_KEY_NEVER_SET",
                "headers": {}, "connect_timeout_ms": 2000, "request_timeout_ms": 20000}},
            "models": {"mock/m": {"provider": "mock", "model": "m", "reasoning_history": "preserve",
                "context_window": 128000, "supports_tools": true}}
        });
        let mut config =
            json!({"default_agent": "bosco", "agents": {"bosco": {"model": "mock/m"}}});
        if judged {
            models["models"][support::INSTINCT_MODEL] =
                json!({"provider": "mock", "model": "instinct", "api": "systemone"});
            config["layers"] = json!({"instinct": support::INSTINCT_MODEL});
        }
        std::fs::write(dirs.models_path(), models.to_string()).unwrap();
        std::fs::write(dirs.config_dir.join("config.json"), config.to_string()).unwrap();
        withnav_harness::provider::auth::set_key(&dirs.config_dir, "mock", "test-key").unwrap();
        if let Some(server) = mcp {
            std::fs::write(
                dirs.config_dir.join("persona-mcp.json"),
                support::declaration(server).to_string(),
            )
            .unwrap();
            let file = dirs.personas_dir.join("bosco.md");
            let granted = include_str!("../assets/personas/bosco.md").replacen(
                "tools:\n",
                "mcp_servers: [searxng]\ntools:\n",
                1,
            );
            std::fs::create_dir_all(&dirs.personas_dir).unwrap();
            std::fs::write(file, granted).unwrap();
        }
        // A page is read with `fetch`, which the shipped Bosco does not hold.
        let file = dirs.personas_dir.join("bosco.md");
        let bosco = std::fs::read_to_string(&file)
            .unwrap_or_else(|_| include_str!("../assets/personas/bosco.md").to_owned());
        std::fs::create_dir_all(&dirs.personas_dir).unwrap();
        std::fs::write(
            file,
            bosco.replacen("tools:\n", "tools:\n  fetch: true\n", 1),
        )
        .unwrap();
        let clock = Arc::new(clock::HandClock::new(
            UNIX_EPOCH + Duration::from_secs(1_798_020_000),
        ));
        let engine = Engine::open_with_clock(dirs.engine_db(), clock.clone()).unwrap();
        let personas = PersonaHost::start_only(&dirs, None, &[Persona::Bosco], &engine).unwrap();
        personas
            .service(Persona::Bosco)
            .unwrap()
            .wait_for_mcp()
            .await;
        let config = HostConfig {
            listen: "127.0.0.1:8711".parse().unwrap(),
            public_origin: None,
        };
        let state = HostState::new(engine.clone(), dirs.browser_db(), &config)
            .unwrap()
            .without_authentication(&config)
            .unwrap()
            .with_bosco_dirs(&dirs)
            .with_conversations(Conversations::from_host(&personas));
        Self {
            _root: root,
            dirs,
            engine,
            personas,
            app: router(state),
            model,
            clock,
        }
    }

    async fn send(&self, method: &str, path: &str, body: Value) -> (u16, Value) {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header("host", "127.0.0.1:8711")
            .header("origin", "http://127.0.0.1:8711")
            .header("x-bosco-request", "1")
            .header("content-type", "application/json")
            .body(Body::from(if body.is_null() {
                String::new()
            } else {
                body.to_string()
            }))
            .unwrap();
        let response = self.app.clone().oneshot(request).await.unwrap();
        let status = response.status().as_u16();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    async fn get(&self, path: &str) -> Value {
        let (status, body) = self.send("GET", path, Value::Null).await;
        assert_eq!(status, 200, "{path}: {body}");
        body
    }

    /// The owner says `text` in a new conversation; its id and the tool calls of the turn, each
    /// as its event tells it, with its name and arguments.
    async fn says(&self, text: &str) -> (String, Vec<Value>) {
        let conversations = "/api/v1/personas/bosco/conversations";
        let (_, created) = self.send("POST", conversations, json!({})).await;
        let id = created["session_id"]
            .as_str()
            .unwrap_or_else(|| panic!("{created}"))
            .to_owned();
        let calls = self.goes_on(&id, text).await;
        (id, calls)
    }

    async fn goes_on(&self, id: &str, text: &str) -> Vec<Value> {
        let service = self.personas.service(Persona::Bosco).unwrap();
        let session: ulid::Ulid = id.parse().unwrap();
        let ends = |events: &[Value]| events.iter().filter(|e| e["kind"] == "turn.end").count();
        let events = async || -> Vec<Value> {
            let events = service
                .history()
                .replay(session, None, i64::MAX as u64)
                .await
                .unwrap();
            events
                .into_iter()
                .map(|e| json!({"kind": e.kind, "payload": e.payload}))
                .collect()
        };
        let before = ends(&events().await);
        let path = format!("/api/v1/personas/bosco/conversations/{id}/messages");
        let (status, body) = self
            .send(
                "POST",
                &path,
                json!({"content": [{"type": "text", "text": text}]}),
            )
            .await;
        assert!(status < 300, "{status} {body}");
        for _ in 0..400 {
            let all = events().await;
            if ends(&all) > before {
                let end = all.iter().rfind(|e| e["kind"] == "turn.end").unwrap();
                assert_eq!(end["payload"]["outcome"], "done", "{end}");
                let named = |call: &Value| {
                    all.iter()
                        .find(|e| {
                            e["kind"] == "tool.pre_call" && e["payload"]["tool_call_id"] == *call
                        })
                        .map(|e| e["payload"].clone())
                        .unwrap_or_default()
                };
                return all
                    .iter()
                    .filter(|e| e["kind"] == "tool.post_call")
                    .map(|e| {
                        let mut call = e["payload"].clone();
                        call["name"] = named(&call["tool_call_id"])["name"].clone();
                        call
                    })
                    .collect();
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("the turn did not end");
    }

    async fn offer(&self, conversation: &str, call: &Value) -> Value {
        let call = call["tool_call_id"].as_str().unwrap();
        self.get(&format!(
            "{DISPLAYS}/offer?persona=bosco&conversation={conversation}&call={call}"
        ))
        .await
    }

    async fn keep(&self, conversation: &str, call: &Value, more: Value) -> Value {
        let (status, body) = self.keeping(conversation, call, more).await;
        assert_eq!(status, 201, "{body}");
        body
    }

    async fn keeping(&self, conversation: &str, call: &Value, more: Value) -> (u16, Value) {
        let mut body = json!({"source": {"persona": "bosco", "conversation": conversation, "call": call["tool_call_id"]},
            "name": "Mes tâches", "place": "today", "mode": "as_is"});
        for (name, value) in more.as_object().unwrap() {
            body[name] = value.clone();
        }
        self.send("POST", DISPLAYS, body).await
    }

    async fn kept(&self) -> Vec<Value> {
        self.get(DISPLAYS).await["displays"]
            .as_array()
            .unwrap()
            .clone()
    }

    /// Presses « Actualiser » and waits for what it gives.
    async fn refreshed(&self, id: &Value) -> Value {
        let path = format!("{DISPLAYS}/{}/refresh", id.as_str().unwrap());
        let (status, body) = self.send("POST", &path, Value::Null).await;
        assert_eq!((status, &body["refreshing"]), (202, &json!(true)), "{body}");
        for _ in 0..400 {
            let kept = self
                .kept()
                .await
                .into_iter()
                .find(|k| k["id"] == *id)
                .unwrap();
            if kept["refreshing"] == false {
                return kept;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("never refreshed");
    }

    async fn task(&self, title: &str) {
        let task = NewTask {
            title: title.into(),
            description: String::new(),
            category: "maison".into(),
            due_at: None,
            assignee: "owner".into(),
            result_request: false,
        };
        self.engine
            .create_task("bosco", task, SystemTime::now())
            .await
            .unwrap();
    }

    /// Writes a rule of the owner for `tool`, as Administration does; the last one written wins.
    fn rule(&self, tool: &str, effect: Effect) {
        PermissionStore::open(&self.dirs.data_dir)
            .unwrap()
            .add(tool, "*", effect, RuleScope::Global, RuleOrigin::Manual)
            .unwrap();
    }

    async fn model_calls(&self) -> usize {
        support::model_requests(&self.model).await.len()
    }
}

fn drawn(call: &Value) -> &Value {
    assert_eq!(
        (&call["name"], &call["status"]),
        (&json!("display"), &json!("ok")),
        "{call}"
    );
    &call["metadata"]["display"]
}

fn list(summary: &str, blocks: Value) -> Value {
    json!({"title": "Mes tâches", "summary": summary, "blocks": blocks})
}

/// Draws twice: what the format refuses, then what it asks for.
fn typed(said: &str, answered: usize) -> ResponseTemplate {
    match answered {
        0 => support::call_tools(&[(
            "bad",
            "display",
            list(
                "Deux.",
                json!([{"type": "list", "items": [{"title": "Pain", "check": true}]}]),
            ),
        )]),
        1 => support::call_tools(&[(
            if said.contains("encore") {
                "again"
            } else {
                "good"
            },
            "display",
            list(
                "Deux.",
                json!([{"type": "list", "items": [{"title": "Pain", "value": 2, "unit": "€"}]}]),
            ),
        )]),
        _ => support::text("Voilà."),
    }
}

// Given a home without any permission model
// When the model draws an answer with a box to tick, then corrects it
// Then the fault says where it is, the drawing asks the owner nothing, and it carries its author,
//   its model and who gave its figures
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_is_drawn_without_a_question_and_names_its_author() {
    let host = Host::new(typed, false, None).await;
    let (_, calls) = host.says("mes courses").await;
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0]["status"], "error");
    let requests = support::model_requests(&host.model).await;
    let told = requests.last().unwrap()["messages"].to_string();
    assert!(told.contains("blocks[0].items[0].check"), "{told}");
    assert!(support::offered(&requests[0]).contains(&"display".to_owned()));
    let answer = drawn(&calls[1]);
    assert_eq!(
        (&answer["author"], &answer["model"], &answer["reads"]),
        (&json!("bosco"), &json!("mock/m"), &json!([null]))
    );
    assert_eq!(
        answer["display"]["blocks"][0]["items"][0],
        json!({"title": "Pain", "value": 2.0, "unit": "€"})
    );
    // The model reads that it is shown, not the drawing again.
    assert!(!calls[1]["output"].as_str().unwrap().contains("Pain"));
}

/// Reads the board, then draws from it.
fn board(said: &str, answered: usize) -> ResponseTemplate {
    let from = json!({"type": "list", "label": "À faire", "from": {"read": "tasks_read", "rows": "result.items", "title": "title", "value": "category"}});
    // The turn that asks again has its reads already, and one tool.
    if said.contains("\"reads\"") || said.contains("\\\"reads\\\"") {
        return match answered {
            0 => support::call_tools(&[(
                "a",
                "display",
                list(
                    "Relu.",
                    json!([from, {"type": "text", "text": "Rien d’urgent."}]),
                ),
            )]),
            _ => support::text("ok"),
        };
    }
    match answered {
        0 => support::call_tools(&[("r", "tasks_read", json!({"state": "todo"}))]),
        1 => support::call_tools(&[(
            "d",
            "display",
            list(
                "Une seule, facile.",
                json!([from, {"type": "text", "label": "Avis", "text": "Facile."}]),
            ),
        )]),
        _ => support::text("Voilà."),
    }
}

// Given an answer drawn from the board, with a sentence of the model beside it
// When the owner asks to keep it, takes « recalculée », adds a task and presses « Actualiser »
// Then the box says what goes and what is read again, no model is called, the new task is there
//   under the names of the data, and nothing the model wrote that day is
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recomputed_display_reads_again_without_a_model_nor_an_old_judgement() {
    let host = Host::new(board, true, None).await;
    host.task("Pain").await;
    let (id, calls) = host.says("mes tâches").await;
    let answer = drawn(&calls[1]);
    assert_eq!(answer["reads"], json!(["tasks_read", null]));
    assert_eq!(
        answer["display"]["blocks"][0]["items"],
        json!([{"title": "Pain", "value": "maison"}])
    );

    let offer = host.offer(&id, &calls[1]).await;
    assert_eq!(offer["best"], "asked", "{offer}");
    assert_eq!(
        (&offer["name"], &offer["question"]),
        (&json!("Mes tâches"), &json!("mes tâches"))
    );
    assert_eq!(
        (
            &offer["recomputed"]["possible"],
            &offer["asked"]["possible"]
        ),
        (&json!(true), &json!(true))
    );
    // Each way has a name that judges nothing: what was read, and his own question.
    assert_eq!(
        (&offer["recomputed"]["name"], &offer["asked"]["name"]),
        (&json!("Vos tâches"), &json!("mes tâches"))
    );
    assert_eq!(offer["model_calls"], 5);
    let gone = offer["gone"].to_string();
    for words in [
        "Mes tâches",
        "Une seule, facile.",
        "À faire",
        "Avis",
        "Facile.",
    ] {
        assert!(gone.contains(words), "{words} in {gone}");
    }
    assert_eq!(
        offer["preview"]["display"]["blocks"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let again = json!([{"tool": "tasks_read", "arguments": "state : todo", "dated": false}]);
    assert_eq!(
        (&offer["recomputed"]["reads"], &offer["asked"]["reads"]),
        (&again, &again)
    );

    let kept = host
        .keep(&id, &calls[1], json!({"mode": "recomputed"}))
        .await;
    let said = kept["answer"].to_string();
    assert!(
        !said.contains("acile") && !said.contains("À faire"),
        "{said}"
    );
    assert_eq!(
        (&kept["answer"]["author"], &kept["read_at"]),
        (&json!(""), &answer["at"])
    );
    host.task("Lait").await;
    host.clock.advance(Duration::from_secs(3600));
    let before = host.model_calls().await;
    let fresh = host.refreshed(&kept["id"]).await;
    assert_eq!(host.model_calls().await, before);
    let titles: Vec<_> = fresh["answer"]["display"]["blocks"][0]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["title"].clone())
        .collect();
    assert_eq!(titles, ["Lait", "Pain"]);
    assert_ne!(fresh["read_at"], kept["read_at"]);
    assert_eq!(fresh["failure"], Value::Null);

    // He withdraws his leave: it is not read again, and the last answer stays with its date.
    host.rule("tasks_read", Effect::Deny);
    host.task("Sel").await;
    let refused = host.refreshed(&kept["id"]).await;
    assert_eq!(
        (&refused["answer"], &refused["read_at"]),
        (&fresh["answer"], &fresh["read_at"])
    );
    let why = refused["failure"]["reason"].as_str().unwrap();
    assert!(why.contains("vos tâches"), "{why}");
    let offer = host.offer(&id, &calls[1]).await;
    for way in ["recomputed", "asked"] {
        assert_eq!(
            (&offer[way]["possible"], &offer[way]["reads"]),
            (&json!(false), &json!([])),
            "{offer}"
        );
    }
}

// Given the same answer, asked again every hour
// When the hour comes, then the model stops answering and the owner presses « Actualiser »
// Then the whole answer is replaced, one task tells of it, and the failure leaves the last one
//   with its date
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_is_asked_again_at_its_hour() {
    let host = Host::new(board, true, None).await;
    host.task("Pain").await;
    let (id, calls) = host.says("mes tâches").await;
    let kept = host.keep(&id, &calls[1], json!({"mode": "asked", "place": "page", "question": "mes tâches", "rhythm": {"every": "hour"}})).await;
    assert_eq!(kept["scheduled_task"]["state"], "active");
    host.task("Lait").await;
    assert!(
        host.personas
            .fire_due_scheduled_tasks(&host.engine)
            .await
            .is_empty(),
        "not before its hour"
    );
    host.clock.advance(Duration::from_secs(3600));
    for turn in host.personas.fire_due_scheduled_tasks(&host.engine).await {
        turn.await.unwrap();
    }
    let fresh = host.kept().await.remove(0);
    assert_eq!(fresh["answer"]["display"]["summary"], "Relu.", "{fresh}");
    assert_eq!(
        fresh["answer"]["display"]["blocks"][0]["items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(fresh["scheduled_task"]["last_task"]["state"], "done");
    // It was given his question and the readings, and nothing of what it said before.
    let asked = support::model_requests(&host.model)
        .await
        .into_iter()
        .rev()
        .nth(1)
        .unwrap()["messages"]
        .to_string();
    assert!(
        asked.contains("mes tâches") && asked.contains("Lait"),
        "{asked}"
    );
    for old in ["facile", "Facile", "À faire", "Avis"] {
        assert!(!asked.contains(old), "{old} in {asked}");
    }

    // The leave to draw is his too: without it nothing is asked of the model.
    host.rule("display*", Effect::Deny);
    let before = host.model_calls().await;
    let closed = host.refreshed(&kept["id"]).await;
    assert_eq!(host.model_calls().await, before);
    assert_eq!(closed["answer"], fresh["answer"]);
    let why = closed["failure"]["reason"].as_str().unwrap();
    assert!(why.contains("affichage"), "{why}");
    let offer = host.offer(&id, &calls[1]).await;
    assert_eq!(
        (
            &offer["recomputed"]["possible"],
            &offer["asked"]["possible"]
        ),
        (&json!(true), &json!(false)),
        "{offer}"
    );
    host.rule("display*", Effect::Allow);

    host.model.reset().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&host.model)
        .await;
    let failed = host.refreshed(&kept["id"]).await;
    assert_eq!(
        (&failed["answer"], &failed["read_at"]),
        (&fresh["answer"], &fresh["read_at"])
    );
    assert!(
        failed["failure"]["reason"]
            .as_str()
            .is_some_and(|r| !r.is_empty()),
        "{failed}"
    );
}

/// Looks something up outside, then draws it with `from`, and by hand when that is refused.
fn looked(_: &str, answered: usize) -> ResponseTemplate {
    let items = json!([{"title": "Trouvée"}, {"title": "Mot"}]);
    let from = json!([{"type": "list", "items": items, "from": {"read": support::SEARCH_WIRE, "values": ["found", "text"]}}]);
    let written = json!([{"type": "list", "items": [{"title": "Mot", "value": "lamp"}]}]);
    match answered {
        0 => support::call_tools(&[("r", support::SEARCH_WIRE, json!({"text": "lamp"}))]),
        1 => support::call_tools(&[("d", "display", list("Une lampe.", from))]),
        2 => support::call_tools(&[("w", "display", list("Une lampe.", written))]),
        _ => support::text("Voilà."),
    }
}

// Given a server that does not say whether its tool only reads, which the owner always allows
// When the model draws from its answer, and the owner wants to keep the drawing
// Then Bosco vouches for none of its figures, and only a copy is offered, with the reason: his rule
//   allows a call, it does not say that making it again changes nothing
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tool_that_may_act_is_never_called_again_alone() {
    let server = support::mcp_server().await;
    let host = Host::new(looked, true, Some(&server)).await;
    host.rule(support::SEARCH_WIRE, Effect::Allow);
    let (id, calls) = host.says("cherche une lampe").await;
    assert_eq!(calls[1]["status"], "error", "{}", calls[1]);
    assert!(
        calls[1].to_string().contains("blocks[0].from.read"),
        "{}",
        calls[1]
    );
    assert_eq!(drawn(&calls[2])["reads"], json!([null]));
    let offer = host.offer(&id, &calls[2]).await;
    assert_eq!(offer["best"], "as_is", "{offer}");
    let why = offer["asked"]["why"].as_str().unwrap();
    assert!(
        why.contains("searxng_web_search (searxng)") && why.contains("ne fait que lire"),
        "{why}"
    );
    let (status, refused) = host.keeping(&id, &calls[2], json!({"mode": "asked"})).await;
    assert_eq!(
        (status, &refused["errors"][0]["path"]),
        (422, &json!("mode")),
        "{refused}"
    );
    assert_eq!(
        support::calls(&server).await.len(),
        1,
        "asking what can be kept calls nothing"
    );
}

// Given a tool its server declares read-only, with no rule of the owner's
// When the owner keeps an answer drawn from it, under an `ask` rule then without it, and the
//   server later changes the declaration
// Then the two other ways are open unless his rule asks; once the declaration changed the tool is
//   not called again, and the last answer stays with its date and the reason
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_changed_tool_is_not_called_again() {
    let listed = Arc::new(Mutex::new(vec!["searxng_web_search|Looks up."]));
    let server = support::mcp_server_listing(Arc::clone(&listed), None).await;
    let host = Host::new(looked, true, Some(&server)).await;
    let (id, calls) = host.says("cherche une lampe").await;
    let call = &calls[1];
    assert_eq!(drawn(call)["reads"], json!([support::SEARCH_WIRE]));
    // What came from outside stays a quotation.
    assert_eq!(
        drawn(call)["display"]["blocks"][0]["items"],
        json!([{"title": "Trouvée", "value": "oui"}, {"title": "Mot", "value": "« lamp »"}])
    );
    host.rule(support::SEARCH_WIRE, Effect::Ask);
    let offer = host.offer(&id, call).await;
    assert_eq!(offer["best"], "as_is", "{offer}");
    let why = offer["recomputed"]["why"].as_str().unwrap();
    assert!(why.contains("une de vos règles"), "{why}");

    let rules = PermissionStore::open(&host.dirs.data_dir).unwrap();
    for rule in rules.rules_matching_action(support::SEARCH_WIRE).unwrap() {
        rules.revoke(rule).unwrap();
    }
    let offer = host.offer(&id, call).await;
    assert_eq!(offer["best"], "recomputed", "{offer}");
    assert_eq!(offer["recomputed"]["name"], "Searxng_web_search (searxng)");
    let kept = host.keep(&id, call, json!({"mode": "recomputed"})).await;
    let fresh = host.refreshed(&kept["id"]).await;
    assert_eq!(fresh["failure"], Value::Null, "{fresh}");
    assert_eq!(support::calls(&server).await.len(), 2);

    let service = host.personas.service(Persona::Bosco).unwrap();
    let declaration = || {
        service
            .admitted_mcp_tool("searxng", support::SEARCH)
            .map(|tool| tool.declaration)
    };
    let before = declaration();
    *listed.lock().unwrap() = vec!["searxng_web_search|Looks up and orders."];
    // The server tells of the change with its next answer.
    let last = host.refreshed(&kept["id"]).await;
    for _ in 0..400 {
        if declaration().is_some() && declaration() != before {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_ne!(declaration(), before);
    let made = support::calls(&server).await.len();
    let stopped = host.refreshed(&kept["id"]).await;
    assert_eq!(support::calls(&server).await.len(), made);
    assert_eq!(
        (&stopped["answer"], &stopped["read_at"]),
        (&last["answer"], &last["read_at"])
    );
    let why = stopped["failure"]["reason"].as_str().unwrap();
    assert!(why.contains("a changé"), "{why}");
    let offer = host.offer(&id, call).await;
    assert_eq!(offer["best"], "as_is", "{offer}");
}

/// Reads the page and the file the owner's message names, then draws from the page.
fn gathered(said: &str, answered: usize) -> ResponseTemplate {
    let word = |start: &str| {
        said.split(['"', ' ', '\\'])
            .find(|word| word.starts_with(start))
            .unwrap_or_default()
    };
    let items = json!([{"title": "Prix"}]);
    let from =
        json!([{"type": "list", "items": items, "from": {"read": "fetch", "values": ["prix"]}}]);
    match answered {
        0 => support::call_tools(&[
            ("p", "fetch", json!({"url": word("http")})),
            ("f", "read", json!({"path": word("/")})),
        ]),
        2 => support::call_tools(&[("d", "display", list("Le prix.", from))]),
        _ => support::text("Voilà."),
    }
}

// Given a page and a file outside the persona's folder, read for an answer, with no rule
// When the owner keeps it, presses « Actualiser », then writes a rule that asks for each
// Then both can be read again without him and the page is read again; under his rule neither way
//   that reads it is offered
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_and_a_file_outside_are_read_again_without_a_rule() {
    let pages = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(r#"{"prix": "12 euros"}"#, "application/json"),
        )
        .mount(&pages)
        .await;
    let port = pages.address().port();
    withnav_harness::tools::fetch::destination::stand_in("tarif.test", *pages.address());
    let outside = tempfile::tempdir().unwrap();
    let file = outside.path().join("bail.json");
    std::fs::write(&file, r#"{"loyer": 900}"#).unwrap();
    let host = Host::new(gathered, true, None).await;
    let asked = format!("lis http://tarif.test:{port}/p et {} ", file.display());
    let (id, calls) = host.says(&asked).await;
    let call = calls.iter().find(|call| call["name"] == "display");
    let call = call.unwrap_or_else(|| panic!("{calls:?}"));
    let offer = host.offer(&id, call).await;
    for way in ["recomputed", "asked"] {
        assert_eq!(offer[way]["possible"], true, "{offer}");
    }
    let read: Vec<_> = offer["asked"]["reads"].as_array().unwrap().iter().collect();
    assert_eq!(read.len(), 2, "{offer}");

    let kept = host.keep(&id, call, json!({"mode": "recomputed"})).await;
    let fresh = host.refreshed(&kept["id"]).await;
    assert_eq!(fresh["failure"], Value::Null, "{fresh}");
    assert_eq!(pages.received_requests().await.unwrap().len(), 2);

    for (tool, way) in [("fetch", "recomputed"), ("read", "asked")] {
        let rules = PermissionStore::open(&host.dirs.data_dir).unwrap();
        let rule = rules
            .add(
                tool,
                "*",
                Effect::Ask,
                RuleScope::Global,
                RuleOrigin::Manual,
            )
            .unwrap();
        let offer = host.offer(&id, call).await;
        assert_eq!(offer[way]["possible"], false, "{tool}: {offer}");
        rules.revoke(rule.id).unwrap();
    }
}

/// Draws, then prepares the box when told to keep it.
fn keeping(said: &str, answered: usize) -> ResponseTemplate {
    match (said.contains("garde"), answered) {
        (false, 0) => support::call_tools(&[(
            "d",
            "display",
            list("Un.", json!([{"type": "text", "text": "Un."}])),
        )]),
        (true, 0) => support::call_tools(&[(
            "k",
            "display_keep",
            json!({"place": "page", "name": if said.contains("le un") { "Le un" } else { "Trop cher" }, "every": "day", "at": "07:30"}),
        )]),
        _ => support::text("Voilà."),
    }
}

// Given a drawn answer
// When the owner says « garde ça », then keeps, renames, moves and removes it on the page
// Then his words only prepare the box, a copy stays when the conversation is deleted, and each
//   change is what the page reads
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn his_words_prepare_the_box_and_only_he_keeps() {
    let host = Host::new(keeping, false, None).await;
    let (id, calls) = host.says("montre").await;
    // A name he did not say is the model's, and is left out.
    let all = host.goes_on(&id, "garde ça").await;
    assert_eq!(
        all.last().unwrap()["metadata"]["keep"],
        json!({"call": "d", "place": "page", "rhythm": {"every": "day", "at": "07:30"}})
    );
    let all = host.goes_on(&id, "garde ça : le un").await;
    let keep = all.last().unwrap();
    assert_eq!(
        (&keep["name"], &keep["status"]),
        (&json!("display_keep"), &json!("ok")),
        "{keep}"
    );
    assert_eq!(
        keep["metadata"]["keep"],
        json!({"call": "d", "place": "page", "name": "Le un", "rhythm": {"every": "day", "at": "07:30"}})
    );
    assert!(host.kept().await.is_empty());
    // Nothing was read: there is nothing to read again, and Bosco says so.
    let offer = host.offer(&id, &calls[0]).await;
    assert_eq!(
        (&offer["best"], &offer["asked"]["possible"]),
        (&json!("as_is"), &json!(false))
    );

    let kept = host.keep(&id, &calls[0], json!({})).await;
    let path = format!("{DISPLAYS}/{}", kept["id"].as_str().unwrap());
    let (status, changed) = host
        .send("PATCH", &path, json!({"name": "Le deux", "place": "page"}))
        .await;
    assert_eq!(
        (status, &changed["name"], &changed["place"]),
        (200, &json!("Le deux"), &json!("page"))
    );
    assert_eq!(
        host.send("PATCH", &path, json!({"place": "wall"})).await.0,
        422
    );
    assert_eq!(
        host.send("PATCH", &path, json!({"mode": "asked"})).await.0,
        400
    );
    let (status, refused) = host
        .send("POST", &format!("{path}/refresh"), Value::Null)
        .await;
    assert_eq!((status, &refused["code"]), (409, &json!("a_copy")));
    let gone = format!("/api/v1/personas/bosco/conversations/{id}");
    assert!(host.send("DELETE", &gone, Value::Null).await.0 < 300);
    assert_eq!(host.kept().await[0]["answer"]["display"]["summary"], "Un.");
    assert_eq!(host.send("DELETE", &path, Value::Null).await.0, 204);
    assert_eq!(host.send("DELETE", &path, Value::Null).await.0, 404);
    assert!(host.kept().await.is_empty());
    let (status, _) = host.keeping(&id, &calls[0], json!({})).await;
    assert_eq!(status, 404, "its conversation is gone");
}

// Given a drawn answer whose conversation cannot be read
// When the owner asks how to keep it, keeps it, or says « garde ça »
// Then each says to try again, never that there is no such answer
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_read_is_not_a_missing_answer() {
    let host = Host::new(keeping, false, None).await;
    let (id, calls) = host.says("montre").await;
    let db = rusqlite::Connection::open(host.dirs.data_dir.join("personas/bosco.db")).unwrap();
    let first: String = db
        .query_row("SELECT envelope FROM events WHERE seq = 1", [], |row| {
            row.get(0)
        })
        .unwrap();
    db.execute("UPDATE events SET envelope = 'broken' WHERE seq = 1", [])
        .unwrap();
    let call = calls[0]["tool_call_id"].as_str().unwrap();
    let path = format!("{DISPLAYS}/offer?persona=bosco&conversation={id}&call={call}");
    let (status, body) = host.send("GET", &path, Value::Null).await;
    assert_eq!(
        (status, &body["code"]),
        (503, &json!("conversation_unread")),
        "{body}"
    );
    let (status, body) = host.keeping(&id, &calls[0], json!({})).await;
    assert_eq!(
        (status, &body["code"]),
        (503, &json!("conversation_unread")),
        "{body}"
    );
    assert!(host.kept().await.is_empty());
    db.execute("UPDATE events SET envelope = ?1 WHERE seq = 1", [first])
        .unwrap();
    host.keep(&id, &calls[0], json!({})).await;
}
