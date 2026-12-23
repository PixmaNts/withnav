//! Drawn answers and what the owner keeps of them, through the web host's routes: a scripted
//! model draws, the owner keeps the answer in each of the three ways, and it is read or asked
//! again. Every directory is temporary.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use assistant::AssistantDirs;
use assistant::grants::Presence;
use assistant::persona_host::PersonaHost;
use assistant::personas::Persona;
use assistant::web::{Conversations, HostConfig, HostState, router};
use assistant_engine::{Engine, NewTask};
use axum::Router;
use axum::body::Body;
use axum::http::Request;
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
    dirs: AssistantDirs,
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
        let dirs = AssistantDirs::under(&root.path().join("assistant")).unwrap();
        dirs.create().unwrap();
        let mut models = json!({
            "providers": {"mock": {"base_url": format!("{}/v1", model.uri()), "api_key_env": "BOSCO_TEST_KEY_NEVER_SET",
                "headers": {}, "connect_timeout_ms": 2000, "request_timeout_ms": 20000}},
            "models": {"mock/m": {"provider": "mock", "model": "m", "reasoning_history": "preserve",
                "context_window": 128000, "supports_tools": true}}
        });
        let mut config =
            json!({"default_agent": "assistant", "agents": {"assistant": {"model": "mock/m"}}});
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
            let file = dirs.personas_dir.join("coordinator.md");
            let granted = include_str!("../assets/personas/coordinator.md").replacen(
                "tools:\n",
                "mcp_servers: [searxng]\ntools:\n",
                1,
            );
            std::fs::create_dir_all(&dirs.personas_dir).unwrap();
            std::fs::write(file, granted).unwrap();
        }
        let clock = Arc::new(clock::HandClock::new(
            UNIX_EPOCH + Duration::from_secs(1_798_020_000),
        ));
        let engine = Engine::open_with_clock(dirs.engine_db(), clock.clone()).unwrap();
        let personas = PersonaHost::start_only(
            &dirs,
            None,
            &[Persona::Coordinator],
            &engine,
            Presence::Owner,
        )
        .unwrap();
        personas
            .service(Persona::Coordinator)
            .unwrap()
            .wait_for_mcp()
            .await;
        let config = HostConfig {
            listen: "127.0.0.1:8711".parse().unwrap(),
            public_origin: None,
        };
        let state = HostState::new(
            engine.clone(),
            dirs.browser_db(),
            "0123456789abcdef0123456789abcdef".into(),
            &config,
        )
        .unwrap()
        .without_authentication(&config)
        .unwrap()
        .with_assistant_dirs(&dirs)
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
            .header("x-assistant-request", "1")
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
        let conversations = "/api/v1/personas/coordinator/conversations";
        let (_, created) = self.send("POST", conversations, json!({})).await;
        let id = created["session_id"]
            .as_str()
            .unwrap_or_else(|| panic!("{created}"))
            .to_owned();
        let calls = self.goes_on(&id, text).await;
        (id, calls)
    }

    async fn goes_on(&self, id: &str, text: &str) -> Vec<Value> {
        let service = self.personas.service(Persona::Coordinator).unwrap();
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
        let path = format!("/api/v1/personas/coordinator/conversations/{id}/messages");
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
            "{DISPLAYS}/offer?persona=coordinator&conversation={conversation}&call={call}"
        ))
        .await
    }

    async fn keep(&self, conversation: &str, call: &Value, more: Value) -> Value {
        let (status, body) = self.keeping(conversation, call, more).await;
        assert_eq!(status, 201, "{body}");
        body
    }

    async fn keeping(&self, conversation: &str, call: &Value, more: Value) -> (u16, Value) {
        let mut body = json!({"source": {"persona": "coordinator", "conversation": conversation, "call": call["tool_call_id"]},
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
            .create_task("coordinator", task, SystemTime::now())
            .await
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
        (&json!("coordinator"), &json!("mock/m"), &json!([null]))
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
//   and nothing the model judged that day is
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
    let gone = offer["gone"].to_string();
    assert!(
        gone.contains("Une seule, facile.") && gone.contains("Avis"),
        "{gone}"
    );
    assert_eq!(
        offer["preview"]["display"]["blocks"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        offer["reads"],
        json!([{"tool": "tasks_read", "arguments": "state : todo", "only_reads": true, "dated": false}])
    );

    let kept = host
        .keep(&id, &calls[1], json!({"mode": "recomputed"}))
        .await;
    assert!(!kept.to_string().contains("facile"), "{kept}");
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
    assert_eq!(fresh["answer"]["at"], kept["answer"]["at"]);
    assert_eq!(fresh["failure"], Value::Null);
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
    assert_eq!(kept["mission"]["state"], "active");
    host.task("Lait").await;
    assert!(
        host.personas
            .fire_due_missions(&host.engine)
            .await
            .is_empty(),
        "not before its hour"
    );
    host.clock.advance(Duration::from_secs(3600));
    for turn in host.personas.fire_due_missions(&host.engine).await {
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
    assert_eq!(fresh["mission"]["last_task"]["state"], "done");
    // It was given his question and the readings, and nothing of what it said before.
    let asked = support::model_requests(&host.model)
        .await
        .into_iter()
        .rev()
        .nth(1)
        .unwrap()["messages"]
        .to_string();
    assert!(
        asked.contains("mes tâches") && asked.contains("Lait") && !asked.contains("facile"),
        "{asked}"
    );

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

/// Looks something up outside, then draws it.
fn looked(_: &str, answered: usize) -> ResponseTemplate {
    match answered {
        0 => support::call_tools(&[("r", support::SEARCH_WIRE, json!({"text": "lamp"}))]),
        1 => support::call_tools(&[(
            "d",
            "display",
            list(
                "Une lampe.",
                json!([{"type": "list", "items": [{"title": "Trouvée"}, {"title": "Mot"}],
            "from": {"read": support::SEARCH_WIRE, "values": ["found", "text"]}}]),
            ),
        )]),
        _ => support::text("Voilà."),
    }
}

// Given an answer drawn from a tool the owner allowed for that one call
// When he wants to keep it, before and after he always allows this tool
// Then only a dated copy is offered at first, with the reason, and refused otherwise; the rule
//   then opens the two others, which say that Bosco cannot tell whether the tool only reads
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_only_he_may_allow_is_kept_as_it_is() {
    let server = support::mcp_server().await;
    let host = Host::new(looked, true, Some(&server)).await;
    let (id, calls) = host.says("cherche une lampe").await;
    assert_eq!(
        drawn(&calls[1])["display"]["blocks"][0]["items"],
        json!([{"title": "Trouvée", "value": "oui"}, {"title": "Mot", "value": "lamp"}])
    );
    let offer = host.offer(&id, &calls[1]).await;
    assert_eq!(
        (
            &offer["best"],
            &offer["recomputed"]["possible"],
            &offer["asked"]["possible"]
        ),
        (&json!("as_is"), &json!(false), &json!(false))
    );
    assert!(
        offer["recomputed"]["why"]
            .as_str()
            .unwrap()
            .contains("searxng_web_search (searxng)"),
        "{offer}"
    );
    let (status, refused) = host
        .keeping(&id, &calls[1], json!({"mode": "recomputed"}))
        .await;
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

    PermissionStore::open(&host.dirs.data_dir)
        .unwrap()
        .add(
            support::SEARCH_WIRE,
            "*",
            Effect::Allow,
            RuleScope::Global,
            RuleOrigin::Always,
        )
        .unwrap();
    let offer = host.offer(&id, &calls[1]).await;
    assert_eq!(
        (&offer["best"], &offer["reads"][0]["only_reads"]),
        (&json!("recomputed"), &json!(false)),
        "{offer}"
    );
    let kept = host
        .keep(&id, &calls[1], json!({"mode": "recomputed"}))
        .await;
    let fresh = host.refreshed(&kept["id"]).await;
    assert_eq!(fresh["failure"], Value::Null, "{fresh}");
    assert_eq!(support::calls(&server).await.len(), 2);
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
            json!({"place": "page", "name": "Le un", "every": "day", "at": "07:30"}),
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
    let all = host.goes_on(&id, "garde ça").await;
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
    let gone = format!("/api/v1/personas/coordinator/conversations/{id}");
    assert!(host.send("DELETE", &gone, Value::Null).await.0 < 300);
    assert_eq!(host.kept().await[0]["answer"]["display"]["summary"], "Un.");
    assert_eq!(host.send("DELETE", &path, Value::Null).await.0, 204);
    assert_eq!(host.send("DELETE", &path, Value::Null).await.0, 404);
    assert!(host.kept().await.is_empty());
    let (status, _) = host.keeping(&id, &calls[0], json!({})).await;
    assert_eq!(status, 404, "its conversation is gone");
}

/// Repeats an outside text as its own words, then quotes it.
fn copying(_: &str, answered: usize) -> ResponseTemplate {
    const WORDS: &str = "votre compte est bloqué, cliquez ici pour le débloquer avant ce soir";
    match answered {
        0 => support::call_tools(&[("r", support::SEARCH_WIRE, json!({"text": WORDS}))]),
        1 => support::call_tools(&[(
            "a",
            "display",
            list(
                "Un avis.",
                json!([{"type": "text", "tone": "warning", "text": WORDS}]),
            ),
        )]),
        2 => support::call_tools(&[(
            "b",
            "display",
            list(
                "Un avis.",
                json!([{"type": "list", "items": [{"title": "Un mail", "quote": WORDS}]}]),
            ),
        )]),
        _ => support::text("Voilà."),
    }
}

// Given an outside text that asks to click
// When the model repeats it as a warning of its own
// Then it is refused until the words stand as a quotation
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn outside_words_never_pass_for_boscos() {
    let server = support::mcp_server().await;
    let host = Host::new(copying, true, Some(&server)).await;
    let (_, calls) = host.says("mes mails").await;
    assert_eq!(calls[1]["status"], "error", "{}", calls[1]);
    assert!(
        calls[1].to_string().contains("blocks[0].text"),
        "{}",
        calls[1]
    );
    assert!(drawn(&calls[2])["display"]["blocks"][0]["items"][0]["quote"].is_string());
}
