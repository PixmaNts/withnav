//! « N'utiliser que ce modèle »: two providers, the second serving every background layer.

use super::*;

/// Answers a tool call for « va voir », « done » otherwise, System One questions included.
async fn second_provider() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(|request: &wiremock::Request| {
            let body: Value = serde_json::from_slice(&request.body).unwrap_or_default();
            if request.url.path().ends_with("/systemone") {
                let answers: serde_json::Map<String, Value> = body["questions"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(id, _)| (id.clone(), json!({"type": "noul", "noul": 0.0})))
                    .collect();
                return ResponseTemplate::new(200).set_body_json(json!({"answers": answers}));
            }
            support::text("done")
        })
        .mount(&server)
        .await;
    server
}

async fn main_provider(script: Script) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(move |request: &wiremock::Request| {
            let body: Value = serde_json::from_slice(&request.body).unwrap_or_default();
            if is_reader(&body) {
                return script
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or_else(|| counted(r#"{"done": true, "lessons": []}"#));
            }
            let messages = body["messages"].as_array().cloned().unwrap_or_default();
            let last = messages.iter().rposition(|m| m["role"] == "user").unwrap();
            if body["model"] == "mute" && messages[0].to_string().contains("You write the memory") {
                return ResponseTemplate::new(500);
            }
            let asked = messages[last]["content"].to_string().contains("va voir");
            let found = messages[last..].iter().any(|m| m["role"] == "tool");
            if asked && !found && !body["tools"].as_array().is_none_or(Vec::is_empty) {
                return support::call_tool("fetch", &json!({"url": "http://127.0.0.1:9/x"}));
            }
            let said = messages[last]["content"].to_string();
            if said.contains("sans fin") {
                let done = messages[last..]
                    .iter()
                    .filter(|m| m["role"] == "tool")
                    .count();
                if done < 520 {
                    return support::call_tool("read", &json!({"path": format!("absent-{done}")}));
                }
            }
            if !found && said.contains("delegue") {
                return support::call_tool(
                    "persona_delegate",
                    &json!({"persona": "ops", "goal": "Voici mon secret."}),
                );
            }
            if !found && said.contains("confie") {
                return support::call_tool(
                    "task_create",
                    &json!({"title": "Voici mon secret.", "category": "notes",
                        "assignee": "persona:ops"}),
                );
            }
            if said.contains("lentement") {
                return support::text("Noté.").set_delay(Duration::from_secs(6));
            }
            support::text("Noté.")
        })
        .mount(&server)
        .await;
    server
}

/// A host whose every background layer is the second provider's.
async fn two_providers(model: &str) -> (Host, MockServer) {
    let (Restricted { host, second }, ()) =
        two_providers_with(model, second_provider().await, json!({})).await;
    (host, std::sync::Arc::into_inner(second).unwrap())
}

struct Restricted {
    host: Host,
    second: std::sync::Arc<MockServer>,
}

impl std::ops::Deref for Restricted {
    type Target = Host;
    fn deref(&self) -> &Host {
        &self.host
    }
}

async fn two_providers_with(model: &str, second: MockServer, more: Value) -> (Restricted, ()) {
    let root = tempfile::Builder::new()
        .prefix("assistant-one-model-")
        .tempdir()
        .unwrap();
    let script = Script::default();
    let provider = main_provider(Arc::clone(&script)).await;
    let dirs = AssistantDirs::under(&root.path().join("assistant")).unwrap();
    vault_support::install_key(&dirs.config_dir, &root.path().join("vault.key"), 0x41);
    configure(&dirs, &provider.uri(), json!({}));
    let read = |path: std::path::PathBuf| -> Value {
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    };
    let mut models = read(dirs.models_path());
    models["providers"]["second"] = json!({
        "base_url": format!("{}/v1", second.uri()), "api_key_env": "BOSCO_TEST_KEY_NEVER_SET",
        "headers": {}, "connect_timeout_ms": 2000, "request_timeout_ms": 20000
    });
    models["models"]["second/meta"] = json!({"provider": "second", "model": "meta",
        "context_window": 128000, "supports_tools": true});
    models["models"]["second/instinct"] =
        json!({"provider": "second", "model": "instinct", "api": "systemone"});
    std::fs::write(dirs.models_path(), models.to_string()).unwrap();
    let mut config = read(dirs.config_dir.join("config.json"));
    config["layers"] = json!({"instinct": "second/instinct", "metacognition": "second/meta",
        "learning": "second/meta"});
    config["agents"]["budget"] = json!({"model": model});
    for (key, value) in more.as_object().unwrap() {
        config[key] = value.clone();
    }
    std::fs::write(dirs.config_dir.join("config.json"), config.to_string()).unwrap();
    withnav_harness::provider::auth::set_key(&dirs.config_dir, "second", "test-key").unwrap();
    let clock = Arc::new(HandClock::new(SystemTime::now()));
    let mut host = Host::open(root, dirs, provider, clock, script, String::new()).await;
    host.pair().await;
    host.look().await;
    let second = std::sync::Arc::new(second);
    (Restricted { host, second }, ())
}

const DEFINITION: &str = "/api/v1/personas/budget/definition";

impl Host {
    /// Gives `persona` its model in `config.json`.
    fn assign(&self, persona: &str, model: &str) {
        let file = self.dirs.config_dir.join("config.json");
        let mut config: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        config["agents"][persona] = json!({"model": model});
        std::fs::write(&file, config.to_string()).unwrap();
    }

    /// Writes the provider `name` of the catalogue, `change` applied to what it holds (a new one
    /// is `mock`'s twin, serving `mock`'s models).
    fn provider_entry(&self, name: &str, change: impl FnOnce(&mut Value)) {
        let mut models: Value =
            serde_json::from_slice(&std::fs::read(self.dirs.models_path()).unwrap()).unwrap();
        if models["providers"][name].is_null() {
            models["providers"][name] = models["providers"]["mock"].clone();
            let key = format!("{name}/mock-model");
            models["models"][&key] = models["models"]["mock/mock-model"].clone();
            models["models"][&key]["provider"] = json!(name);
        }
        change(&mut models["providers"][name]);
        std::fs::write(self.dirs.models_path(), models.to_string()).unwrap();
    }

    async fn restrict(&self, persona: &str) {
        let path = format!("/api/v1/personas/{persona}/definition");
        let view = self.read(&path).await;
        let tools: Vec<Value> = view["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|group| {
                let granted: Vec<&Value> = group["tools"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|t| {
                        (t["granted"] == true
                            || persona == "coordinator"
                                && (t["name"] == "persona_delegate" || t["name"] == "task_create"))
                            && group["whole"] != true
                    })
                    .map(|t| &t["name"])
                    .collect();
                json!({"group": group["id"], "whole": group["whole"], "granted": granted})
            })
            .collect();
        let edit = json!({"revision": view["revision"], "description": view["description"],
            "role": view["role"], "model": view["model"]["configured"], "access": view["access"],
            "root": view["root"]["configured"], "tools": tools, "mcp": [], "only_model": true});
        let (status, body) = self.owner("PUT", &path, &edit).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    /// Saves budget's definition as the page does, `change` over what it holds, `fetch` granted.
    async fn define(&self, change: Value) -> Value {
        let view = self.read(DEFINITION).await;
        let tools: Vec<Value> = view["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|group| {
                let mut granted: Vec<&Value> = group["tools"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|t| t["granted"] == true || t["name"] == "fetch")
                    .map(|t| &t["name"])
                    .collect();
                if group["whole"] == true {
                    granted.clear();
                }
                json!({"group": group["id"], "whole": group["whole"], "granted": granted})
            })
            .collect();
        let mut edit = json!({"revision": view["revision"], "description": view["description"],
            "role": view["role"], "model": view["model"]["configured"], "access": view["access"],
            "root": view["root"]["configured"], "tools": tools, "mcp": []});
        for (key, value) in change.as_object().unwrap() {
            edit[key] = value.clone();
        }
        let (status, body) = self.owner("PUT", DEFINITION, &edit).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    /// A long conversation that compacts, a permission without a rule, a goal, a lesson and an
    /// agent step of a workflow, all of budget's.
    async fn does_everything(&self) {
        let persona = self.personas.roster().persona("budget").cloned().unwrap();
        let service = self.personas.service(&persona).unwrap();
        let id = self.create("budget").await;
        let parsed = id.parse().unwrap();
        for (name, argument) in [
            ("goal", "ranger les comptes"),
            ("goal", "criterion tout est rangé"),
        ] {
            service.run_command(parsed, name, argument).await.unwrap();
        }
        let long = "Les comptes de mars. ".repeat(800);
        for text in [long.as_str(), long.as_str(), "Et avril ?"] {
            self.says("budget", &id, text).await;
        }
        service.run_command(parsed, "compact", "").await.unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
        self.says("budget", &id, "Merci").await;
        self.asks_permission(&id).await;
        self.look_after(MINUTE * 40).await;
        self.look_after(MINUTE * 40).await;
        self.activate(&workflow()).await;
        self.engine
            .run_owner_note("releve", "A", "une note", None)
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
    }

    /// A call with no written rule: the turn stops on the owner's card.
    async fn asks_permission(&self, id: &str) {
        let path = format!("/api/v1/personas/budget/conversations/{id}/messages");
        let content = json!({"content": [{"type": "text", "text": "va voir la page"}]});
        let (status, body) = self.owner("POST", &path, &content).await;
        assert!(status.is_success(), "{body}");
        let persona = self.personas.roster().persona("budget").cloned().unwrap();
        let service = self.personas.service(&persona).unwrap();
        for _ in 0..600 {
            if !service.waiting().await.is_empty() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("no permission was asked");
    }

    /// Sends `text`, allows the call it asks for once, and waits for the turn's end.
    async fn approves(&self, persona: &str, id: &str, text: &str) {
        let base = format!("/api/v1/personas/{persona}/conversations/{id}");
        let content = json!({"content": [{"type": "text", "text": text}]});
        let (status, body) = self
            .owner("POST", &format!("{base}/messages"), &content)
            .await;
        assert!(status.is_success(), "{body}");
        let found = self.personas.roster().persona(persona).cloned().unwrap();
        let service = self.personas.service(&found).unwrap();
        let parsed = id.parse().unwrap();
        for _ in 0..600 {
            if let Some(waiting) = service.waiting().await.first() {
                let path = format!("{base}/permissions/{}", waiting.request_id);
                let (status, body) = self
                    .owner("POST", &path, &json!({"decision": "allow_once"}))
                    .await;
                assert!(status.is_success(), "{body}");
                continue;
            }
            let idle = service
                .session_handle(parsed)
                .is_none_or(|handle| handle.actor_state() == "idle");
            let through = service.session_summary(parsed).await.unwrap().current_seq;
            let done = service
                .history()
                .replay(parsed, None, through)
                .await
                .unwrap()
                .iter()
                .rfind(|event| event.kind == "turn.end")
                .is_some_and(|event| event.payload["outcome"] == "done");
            if idle && done {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the turn did not end");
    }

    async fn command(&self, id: &str, name: &str) {
        let persona = self.personas.roster().persona("budget").cloned().unwrap();
        let service = self.personas.service(&persona).unwrap();
        service
            .run_command(id.parse().unwrap(), name, "")
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
    }

    async fn activate(&self, workflow: &Value) {
        let proposal = self
            .engine
            .propose_workflow(serde_json::to_vec(workflow).unwrap())
            .await
            .unwrap();
        let assistant_engine::Proposal::Proposed { card, .. } = proposal else {
            panic!("the workflow is refused");
        };
        self.engine
            .answer_card(
                &card.id,
                &card.binding,
                "approve",
                assistant_engine::cards::Surface::Web,
            )
            .await
            .unwrap();
    }
}

fn workflow() -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": "releve", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {},
        "steps": [{"id": "classify", "agent": {
            "goal": "Classify this note.", "arguments": {"text": "event.payload.text"},
            "tools": [], "max_turns": 1, "max_output_tokens": 64, "timeout_s": 15}}]
    })
}

// Given two providers, the second serving instinct, metacognition and learning, and budget using
//   only its model
// When a long conversation compacts, a call has no rule, a goal is checked, a lesson is read and
//   a workflow's agent step runs
// Then the second provider receives nothing at all
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn with_only_its_model_the_other_provider_receives_nothing() {
    let (host, second) = two_providers("mock/mock-model").await;
    host.define(json!({"only_model": true})).await;
    host.does_everything().await;
    let received = second.received_requests().await.unwrap();
    let bodies: Vec<String> = received
        .iter()
        .map(|r| format!("{} {}", r.url.path(), String::from_utf8_lossy(&r.body)))
        .collect();
    assert!(bodies.is_empty(), "{bodies:#?}");
    // Each background job ran, on budget's model.
    let asked = json!(host.requests().await).to_string();
    for job in ["You write the memory", "success criteria"] {
        assert!(asked.contains(job), "{job}");
    }
    assert!(
        !host.readings().await.is_empty(),
        "the lesson is read by budget's model"
    );
    let run = host.read("/api/v1/runs/event:1:releve").await;
    assert_eq!(run["state"], "succeeded", "{run}");
}

// Given a lesson budget's own model gives « for everyone », budget keeping to its model
// When it is kept
// Then it is told to budget alone: no other persona's model reads it
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lesson_of_a_restricted_persona_stays_with_it() {
    let (host, _second) = two_providers("mock/mock-model").await;
    host.define(json!({"only_model": true})).await;
    host.conversation("budget", &[WANTS, "Parfait, merci !"])
        .await;
    host.will_read(reading(
        true,
        &[lesson(SHORT, "je veux des résumés courts")],
    ));
    host.look_after(MINUTE * 3).await;
    assert_eq!(host.texts().await, [SHORT]);
    assert!(!host.system_of_new("coordinator").await.contains(SHORT));
    assert!(host.system_of_new("budget").await.contains(SHORT));
}

// Given budget keeping to its model and a workflow that makes a task for the Coordinator, whose
//   model is another one
// When it is proposed
// Then it is refused: the task's text would be read by that model
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_for_a_persona_on_another_model_is_refused() {
    let (host, _second) = two_providers("mock/other-model").await;
    host.define(json!({"only_model": true})).await;
    let handing = json!({
        "lang": 1, "kind": "workflow", "id": "passe", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {},
        "steps": [{"id": "give", "task": {"create": {
            "title": "event.payload.text", "assignee": "persona:coordinator",
            "category": "notes", "data": {"reference": "event.payload.reference"}}}}]
    });
    let proposal = host
        .engine
        .propose_workflow(serde_json::to_vec(&handing).unwrap())
        .await
        .unwrap();
    let assistant_engine::Proposal::Invalid(errors) = proposal else {
        panic!("proposed: {proposal:?}");
    };
    assert!(errors.iter().any(|e| e.code == "other_model"), "{errors:?}");
}

// Given a conversation of budget's opened, and then moved to another model, before the setting
// When the setting is switched on and the conversation goes on, a call without a rule included
// Then it is read by budget's model again, and the second provider receives nothing more
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_open_conversation_takes_the_setting_at_its_next_message() {
    let (host, second) = two_providers("mock/mock-model").await;
    let id = host.create("budget").await;
    host.says("budget", &id, "Bonjour").await;
    let path = format!("/api/v1/personas/budget/conversations/{id}/model");
    let (status, body) = host
        .owner("POST", &path, &json!({"model": "second/meta"}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    host.says("budget", &id, "Encore").await;
    let long = "Les comptes de mars. ".repeat(800);
    host.says("budget", &id, &long).await;
    host.says("budget", &id, "Et avril ?").await;
    let before = second.received_requests().await.unwrap().len();
    assert!(before > 0);
    host.define(json!({"only_model": true})).await;
    // Before any message: the former summary writer is not asked either.
    host.command(&id, "compact").await;
    assert_eq!(second.received_requests().await.unwrap().len(), before);
    host.says("budget", &id, "Merci").await;
    host.asks_permission(&id).await;
    let received = second.received_requests().await.unwrap();
    assert_eq!(received.len(), before, "{:?}", &received[before..]);
}

// Given budget keeping to its model
// When the owner picks another one for a conversation, without then with his confirmation
// Then it is refused in words naming both, then done: the choice is his
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_model_for_a_conversation_asks_him_first() {
    let (host, _second) = two_providers("mock/mock-model").await;
    host.define(json!({"only_model": true})).await;
    let id = host.create("budget").await;
    let path = format!("/api/v1/personas/budget/conversations/{id}/model");
    let (status, body) = host
        .owner("POST", &path, &json!({"model": "second/meta"}))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "other_reader", "{body}");
    assert_eq!(
        body["errors"][0]["message"],
        "Ce persona n’utilise que mock/mock-model. Avec second/meta, cet autre modèle lira la conversation."
    );
    let create = "/api/v1/personas/budget/conversations";
    let (status, body) = host
        .owner("POST", create, &json!({"model": "second/meta"}))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let (status, body) = host
        .owner(
            "POST",
            &path,
            &json!({"model": "second/meta", "other_reader_confirmed": true}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // His choice holds, another setting saved meanwhile included.
    let second_before = _second.received_requests().await.unwrap().len();
    host.says("budget", &id, "Bonjour").await;
    host.define(json!({"description": "Comptes personnels"}))
        .await;
    host.says("budget", &id, "Encore").await;
    assert_eq!(
        _second.received_requests().await.unwrap().len(),
        second_before + 2
    );
}

// Given a model of budget's own that is in no catalogue any more
// When it keeps to its model and the owner writes
// Then no other model takes its place
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_model_that_cannot_be_used_is_never_replaced() {
    let (host, second) = two_providers("mock/gone").await;
    let view = host.read(DEFINITION).await;
    assert_eq!(view["model"]["effective"], "mock/gone");
    host.personas.close().await;
    let file = host.dirs.personas_dir.join("budget.md");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, text.replacen("---\n", "---\nonly_model: true\n", 1)).unwrap();
    let host = host.restart().await;
    let before = host.requests().await.len();
    let (status, body) = host
        .owner("POST", "/api/v1/personas/budget/conversations", &json!({}))
        .await;
    assert!(!status.is_success(), "{body}");
    assert_eq!(host.requests().await.len(), before);
    assert!(second.received_requests().await.unwrap().is_empty());
}

// Given budget's page, the setting off then on
// When the owner reads who reads it
// Then each model has its line with what it is given, then only its own, with what stops
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_page_says_who_reads_and_what_no_longer_runs() {
    let (host, _second) = two_providers("mock/mock-model").await;
    let off = host.read(DEFINITION).await["readers"].clone();
    let models = |readers: &Value| -> Vec<String> {
        readers["lines"]
            .as_array()
            .unwrap()
            .iter()
            .map(|line| line["model"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(
        models(&off),
        ["mock/mock-model", "second/meta", "second/instinct"]
    );
    assert_eq!(off["not_run"], json!([]));
    let on = host.define(json!({"only_model": true})).await["readers"].clone();
    assert_eq!(models(&on), ["mock/mock-model"]);
    assert_eq!(on["not_run"].as_array().unwrap().len(), 4, "{on}");
}

// Given a workflow of budget's deciding on a second model, approved before the setting
// When budget keeps to its model: the same is proposed again, and the approved one runs
// Then the proposal is refused with what to do, the run fails in words, nothing is sent
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_decision_on_another_model_is_refused_at_proposal_and_at_run() {
    let (host, second) = two_providers("mock/mock-model").await;
    let deciding = json!({
        "lang": 1, "kind": "workflow", "id": "tri", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {},
        "steps": [{"id": "which", "model": "second/instinct", "decide": {
            "question": "Is it urgent?", "arguments": {"text": "event.payload.text"},
            "answers": {"urgent": [], "ordinary": [], "unsure": []}}}]
    });
    host.activate(&deciding).await;
    host.define(json!({"only_model": true})).await;
    host.engine
        .run_owner_note("tri", "A", "une note", None)
        .await
        .unwrap();
    let mut again = deciding.clone();
    again["id"] = json!("tri-encore");
    let proposal = host
        .engine
        .propose_workflow(serde_json::to_vec(&again).unwrap())
        .await
        .unwrap();
    let assistant_engine::Proposal::Invalid(errors) = proposal else {
        panic!("proposed: {proposal:?}");
    };
    assert!(errors.iter().any(|e| e.code == "other_model"), "{errors:?}");
    let run = host.read("/api/v1/runs/event:1:tri").await;
    assert!(
        run.to_string().contains("n’est lu que par son modèle"),
        "{run}"
    );
    assert!(second.received_requests().await.unwrap().is_empty());
}

// Given the same home with the setting off
// When the same things happen
// Then the layers read them as before: instinct judges, metacognition summarizes
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn with_the_setting_off_the_layers_read_as_before() {
    let (host, second) = two_providers("mock/mock-model").await;
    host.define(json!({})).await;
    host.does_everything().await;
    let received = second.received_requests().await.unwrap();
    assert!(
        received
            .iter()
            .any(|r| r.url.path().ends_with("/systemone"))
    );
    let asked: String = received
        .iter()
        .map(|r| String::from_utf8_lossy(&r.body).into_owned())
        .collect();
    for job in [
        "You write the memory",
        "success criteria",
        "You review one tool call",
        "worth remembering",
    ] {
        assert!(asked.contains(job), "{job}");
    }
}

// Given an open conversation of budget's, then budget keeping to a model that cannot be used
// When the owner writes again
// Then the former model reads nothing more
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_switch_that_fails_leaves_the_conversation_unread() {
    let (host, second) = two_providers("mock/mock-model").await;
    let mut models: Value =
        serde_json::from_slice(&std::fs::read(host.dirs.models_path()).unwrap()).unwrap();
    models["providers"]["nokey"] = models["providers"]["mock"].clone();
    models["models"]["nokey/x"] = json!({"provider": "nokey", "model": "x",
        "context_window": 128000, "supports_tools": true});
    std::fs::write(host.dirs.models_path(), models.to_string()).unwrap();
    let id = host.create("budget").await;
    host.says("budget", &id, "Bonjour").await;
    let before = host.requests().await.len();
    let file = host.dirs.config_dir.join("config.json");
    let mut config: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    config["agents"]["budget"] = json!({"model": "nokey/x"});
    std::fs::write(&file, config.to_string()).unwrap();
    host.define(json!({"only_model": true})).await;
    host.says("budget", &id, "Encore").await;
    assert_eq!(host.requests().await.len(), before);
    assert!(second.received_requests().await.unwrap().is_empty());
}

// Given budget keeping to its model, then a setting elsewhere changed while a rejected override
//   could not be replaced
// When the owner writes again
// Then the override he never confirmed still reads nothing
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_edit_does_not_confirm_a_rejected_override() {
    let (host, second) = two_providers("mock/mock-model").await;
    let id = host.create("budget").await;
    let path = format!("/api/v1/personas/budget/conversations/{id}/model");
    let (status, _) = host
        .owner("POST", &path, &json!({"model":"second/meta"}))
        .await;
    assert_eq!(status, StatusCode::OK);
    host.assign("budget", "missing/removed");
    host.define(json!({"only_model":true})).await;
    let before = second.received_requests().await.unwrap().len();
    host.says("budget", &id, "Premier message").await;
    host.define(json!({"description":"Comptes personnels"}))
        .await;
    host.says("budget", &id, "Message confidentiel").await;
    assert_eq!(second.received_requests().await.unwrap().len(), before);
    let persona = host.personas.roster().persona("budget").cloned().unwrap();
    let service = host.personas.service(&persona).unwrap();
    let parsed = id.parse().unwrap();
    let through = service.session_summary(parsed).await.unwrap().current_seq;
    let told = service
        .history()
        .replay(parsed, None, through)
        .await
        .unwrap();
    let ended = told.iter().rfind(|event| event.kind == "turn.end").unwrap();
    assert!(
        ended
            .payload
            .to_string()
            .contains("rien n’est envoyé à un autre"),
        "{}",
        ended.payload
    );
}

// Given a long conversation on another model, and budget then keeping to a smaller one
// When it goes on and must be compacted to fit
// Then only budget's model writes the summary
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn going_back_to_its_model_never_asks_the_former_one_to_summarize() {
    let (host, second) = two_providers("second/meta").await;
    let mut models: Value =
        serde_json::from_slice(&std::fs::read(host.dirs.models_path()).unwrap()).unwrap();
    models["models"]["mock/small"] = json!({"provider": "mock", "model": "small",
        "context_window": 24000, "max_output_tokens": 2000, "supports_tools": true});
    std::fs::write(host.dirs.models_path(), models.to_string()).unwrap();
    let id = host.create("budget").await;
    let long = "Les comptes de mars. ".repeat(1500);
    for _ in 0..3 {
        host.says("budget", &id, &long).await;
    }
    host.assign("budget", "mock/small");
    let before = second.received_requests().await.unwrap().len();
    host.define(json!({"only_model": true})).await;
    host.says("budget", &id, "Et maintenant ?").await;
    let received = second.received_requests().await.unwrap();
    assert_eq!(
        received.len(),
        before,
        "{}",
        String::from_utf8_lossy(&received[before].body)
    );
    assert!(
        json!(host.requests().await)
            .to_string()
            .contains("You write the memory")
    );
}

// Given a watchdog whose judge has not answered yet
// When budget is restricted meanwhile, and the judge then doubts
// Then the reviewer is not asked
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reviewer_asked_after_the_restriction_receives_nothing() {
    let second = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(|request: &wiremock::Request| {
            if request.url.path().ends_with("/systemone") {
                return ResponseTemplate::new(200)
                    .set_body_json(json!({"answers": {"subagent_progress": {
                        "type": "choice", "choice": "doubt", "confidence": 1.0,
                        "probabilities": {"active": 0.0, "stuck": 0.0, "doubt": 1.0}}}}))
                    .set_delay(Duration::from_millis(1500));
            }
            support::text(r#"{"decision": "continue"}"#)
        })
        .mount(&second)
        .await;
    let (host, ()) = two_providers_with(
        "mock/mock-model",
        second,
        json!({"agent": {"watchdog_interval_secs": 1}}),
    )
    .await;
    let second_uri = host.second.clone();
    let id = host.create("budget").await;
    let path = format!("/api/v1/personas/budget/conversations/{id}/messages");
    let content = json!({"content": [{"type": "text", "text": "réponds lentement"}]});
    let (status, body) = host.owner("POST", &path, &content).await;
    assert!(status.is_success(), "{body}");
    for _ in 0..200 {
        if !second_uri.received_requests().await.unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        second_uri.received_requests().await.unwrap().len(),
        1,
        "the judge"
    );
    host.define(json!({"only_model": true})).await;
    tokio::time::sleep(Duration::from_secs(4)).await;
    let received = second_uri.received_requests().await.unwrap();
    assert_eq!(received.len(), 1, "{}", received.len());
}

fn relayed() -> [Value; 2] {
    let contract = |id: &str, steps: Value| {
        json!({"lang": 1, "kind": "workflow", "id": id, "persona": "ops", "mode": "parallel",
            "sensitivity": "private", "inputs": [], "limits": {"allowance_s": 60}, "outputs": {},
            "callable": {"description": "Classe un texte.", "allow": ["budget", "ops"],
                "input": {"type": "object", "properties": {"text": {"type": "string"}},
                    "required": ["text"]}},
            "subscribe": [], "steps": steps})
    };
    [
        contract(
            "interne",
            json!([{"id": "classify", "agent": {
            "goal": "Classify this.", "arguments": {"text": "event.payload.text"},
            "tools": [], "max_turns": 1, "max_output_tokens": 64, "timeout_s": 15}}]),
        ),
        contract(
            "relais",
            json!([{"id": "on", "call": {
            "workflow": "interne", "arguments": {"text": "event.payload.text"}}}]),
        ),
    ]
}

// Given workflows of another persona on another model, one calling the other, that budget may call,
//   and a call admitted before budget was restricted
// When it runs, and budget then calls again
// Then the run stops in words, the new call is refused, and the other model receives nothing
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workflow_of_another_persona_keeps_the_caller_restriction() {
    let (host, second) = two_providers("mock/mock-model").await;
    host.assign("ops", "second/meta");
    for workflow in relayed() {
        host.activate(&workflow).await;
    }
    let admitted = host
        .engine
        .call_workflow("budget", "r1", "relais", json!({"text": "secret"}))
        .await
        .unwrap();
    let assistant_engine::WorkflowCall::Admitted { run_id } = admitted else {
        panic!("{admitted:?}");
    };
    host.define(json!({"only_model": true})).await;
    for _ in 0..4 {
        host.engine.drive_call_runs().await.unwrap();
    }
    let run = host.read(&format!("/api/v1/runs/{run_id}")).await;
    assert_eq!(run["state"], "failed", "{run}");
    let again = host
        .engine
        .call_workflow("budget", "r2", "relais", json!({"text": "secret"}))
        .await
        .unwrap();
    let assistant_engine::WorkflowCall::Refused(reason) = again else {
        panic!("{again:?}");
    };
    assert!(
        reason.to_string().contains("n’est lu que par son modèle"),
        "{reason}"
    );
    assert!(second.received_requests().await.unwrap().is_empty());
}

// Given the Coordinator keeping to its model and Ops on another one
// When it delegates a goal to Ops, then gives it a task
// Then both are refused in words before anything opens, and nothing is sent or written
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restricted_persona_hands_its_text_to_no_other_model() {
    let (host, second) = two_providers("mock/mock-model").await;
    host.assign("ops", "second/meta");
    host.restrict("coordinator").await;
    let tasks = host.read("/api/v1/tasks").await["items"].clone();
    for text in ["delegue", "confie"] {
        let id = host.create("coordinator").await;
        host.approves("coordinator", &id, text).await;
        let last = json!(host.requests().await.last().unwrap()).to_string();
        assert!(last.contains("n’est lu que par son modèle"), "{last}");
    }
    assert_eq!(host.read("/api/v1/tasks").await["items"], tasks);
    assert!(second.received_requests().await.unwrap().is_empty());
}

// Given budget allowed to call a workflow of a persona on another model, and facts to be learned
// When the owner reads who reads budget
// Then that model is listed for the workflow, and the learning says it is given what is known
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_list_names_callable_workflows_and_what_learning_is_given() {
    let (host, _second) = two_providers("mock/mock-model").await;
    host.assign("ops", "second/meta");
    for workflow in relayed() {
        host.activate(&workflow).await;
    }
    let readers = host.read(DEFINITION).await["readers"].to_string();
    assert!(readers.contains("« relais »"), "{readers}");
    assert!(
        readers.contains("ce qui est déjà retenu de vous"),
        "{readers}"
    );
    let on = host.define(json!({"only_model": true})).await["readers"].clone();
    assert_eq!(
        on["coordinator_note"],
        "Le Coordinateur, avec son propre modèle, peut encore lire les tâches que ce persona \
         écrit et ses réponses à une délégation."
    );
    assert!(on.to_string().contains("« relais »"), "{on}");
}

// Given a long conversation on another model, and budget then keeping to one that cannot write
//   its summary
// When it goes on
// Then it stops there in words, and the former model is asked nothing
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_model_that_cannot_summarize_stops_the_conversation() {
    let (host, second) = two_providers("second/meta").await;
    let mut models: Value =
        serde_json::from_slice(&std::fs::read(host.dirs.models_path()).unwrap()).unwrap();
    models["models"]["mock/mute"] = json!({"provider": "mock", "model": "mute",
        "context_window": 24000, "max_output_tokens": 2000, "supports_tools": true});
    std::fs::write(host.dirs.models_path(), models.to_string()).unwrap();
    let id = host.create("budget").await;
    let long = "Les comptes de mars. ".repeat(1500);
    for _ in 0..3 {
        host.says("budget", &id, &long).await;
    }
    host.assign("budget", "mock/mute");
    let before = second.received_requests().await.unwrap().len();
    host.define(json!({"only_model": true})).await;
    host.says("budget", &id, "Et maintenant ?").await;
    assert_eq!(second.received_requests().await.unwrap().len(), before);
    let persona = host.personas.roster().persona("budget").cloned().unwrap();
    let service = host.personas.service(&persona).unwrap();
    let parsed = id.parse().unwrap();
    let through = service.session_summary(parsed).await.unwrap().current_seq;
    let told = service
        .history()
        .replay(parsed, None, through)
        .await
        .unwrap();
    let ended = told.iter().rfind(|event| event.kind == "turn.end").unwrap();
    assert!(
        ended
            .payload
            .to_string()
            .contains("une nouvelle conversation"),
        "{}",
        ended.payload
    );
}

/// A watchdog's reviewer on `twin`, a second provider of budget's very address and model name,
/// told apart only by `headers` or `key`; budget is restricted while the judge has not answered.
/// Returns how many requests went out as `twin`.
async fn asked_of_a_twin(headers: Value, key: &str) -> usize {
    let judge = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"answers": {"subagent_progress": {
                    "type": "choice", "choice": "doubt", "confidence": 1.0,
                    "probabilities": {"active": 0.0, "stuck": 0.0, "doubt": 1.0}}}}))
                .set_delay(Duration::from_millis(1500)),
        )
        .mount(&judge)
        .await;
    let (host, ()) = two_providers_with(
        "mock/mock-model",
        judge,
        json!({"agent": {"watchdog_interval_secs": 1}}),
    )
    .await;
    host.provider_entry("twin", |provider| provider["headers"] = headers);
    let file = host.dirs.config_dir.join("config.json");
    let mut config: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    config["layers"]["metacognition"] = json!("twin/mock-model");
    std::fs::write(&file, config.to_string()).unwrap();
    withnav_harness::provider::auth::set_key(&host.dirs.config_dir, "twin", key).unwrap();
    let id = host.create("budget").await;
    let path = format!("/api/v1/personas/budget/conversations/{id}/messages");
    let content = json!({"content": [{"type": "text", "text": "réponds lentement"}]});
    let (status, body) = host.owner("POST", &path, &content).await;
    assert!(status.is_success(), "{body}");
    for _ in 0..200 {
        if !host.second.received_requests().await.unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        host.second.received_requests().await.unwrap().len(),
        1,
        "the judge was asked before the switch"
    );
    host.define(json!({"only_model": true})).await;
    tokio::time::sleep(Duration::from_secs(4)).await;
    host.provider
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| {
            r.headers.contains_key("x-route")
                || r.headers["authorization"].to_str().unwrap() == "Bearer twin-key"
        })
        .count()
}

// Given a reviewer on a provider of the same address and model name with other routing headers
// When budget is restricted while the judge has not answered
// Then that provider receives nothing
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_twin_provider_is_another_reader() {
    assert_eq!(
        asked_of_a_twin(json!({"x-route": "twin"}), "test-key").await,
        0
    );
}

// Given the same with another key alone
// Then that provider receives nothing either
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_twin_with_another_key_is_another_reader() {
    assert_eq!(asked_of_a_twin(json!({}), "twin-key").await, 0);
}

// Given budget keeping to a model whose address sends the request elsewhere (307)
// When the owner writes
// Then the redirection is not followed, and he is told so
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_redirection_is_not_followed() {
    let (host, second) = two_providers("moving/moved").await;
    let moving = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(307).insert_header(
            "location",
            format!("{}/v1/chat/completions", second.uri()).as_str(),
        ))
        .mount(&moving)
        .await;
    let mut models: Value =
        serde_json::from_slice(&std::fs::read(host.dirs.models_path()).unwrap()).unwrap();
    models["providers"]["moving"] = models["providers"]["mock"].clone();
    models["providers"]["moving"]["base_url"] = json!(format!("{}/v1", moving.uri()));
    models["models"]["moving/moved"] = models["models"]["mock/mock-model"].clone();
    models["models"]["moving/moved"]["provider"] = json!("moving");
    models["models"]["moving/moved"]["model"] = json!("moved");
    std::fs::write(host.dirs.models_path(), models.to_string()).unwrap();
    withnav_harness::provider::auth::set_key(&host.dirs.config_dir, "moving", "test-key").unwrap();
    host.define(json!({"only_model": true})).await;
    let id = host.create("budget").await;
    host.says("budget", &id, "Mon secret").await;
    assert!(!moving.received_requests().await.unwrap().is_empty());
    assert!(second.received_requests().await.unwrap().is_empty());
    let persona = host.personas.roster().persona("budget").cloned().unwrap();
    let service = host.personas.service(&persona).unwrap();
    let parsed = id.parse().unwrap();
    let through = service.session_summary(parsed).await.unwrap().current_seq;
    let told = service
        .history()
        .replay(parsed, None, through)
        .await
        .unwrap();
    let ended = told.iter().rfind(|event| event.kind == "turn.end").unwrap();
    assert!(
        ended.payload.to_string().contains("redirection"),
        "{}",
        ended.payload
    );
}

// Given the Coordinator keeping to its model and Ops on the same one, without the setting
// When it delegates to Ops, gives it a task, and calls a workflow of Ops
// Then each is refused, saying what to switch on; with the setting on Ops, the task is made
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_same_model_is_not_enough_without_the_setting() {
    let (host, _second) = two_providers("mock/mock-model").await;
    host.restrict("coordinator").await;
    let tasks = host.read("/api/v1/tasks").await["items"].clone();
    for text in ["delegue", "confie"] {
        let id = host.create("coordinator").await;
        host.approves("coordinator", &id, text).await;
        let last = json!(host.requests().await.last().unwrap()).to_string();
        assert!(
            last.contains("activez « N’utiliser que ce modèle »"),
            "{last}"
        );
    }
    assert_eq!(host.read("/api/v1/tasks").await["items"], tasks);
    let [mut inner, _] = relayed();
    inner["callable"]["allow"] = json!(["coordinator", "ops"]);
    host.activate(&inner).await;
    let call = |request: &'static str| {
        host.engine
            .call_workflow("coordinator", request, "interne", json!({"text": "secret"}))
    };
    let refused = call("r1").await.unwrap();
    let assistant_engine::WorkflowCall::Refused(reason) = refused else {
        panic!("{refused:?}");
    };
    assert!(
        reason
            .to_string()
            .contains("activez « N’utiliser que ce modèle »"),
        "{reason}"
    );
    host.restrict("ops").await;
    let admitted = call("r2").await.unwrap();
    assert!(
        matches!(admitted, assistant_engine::WorkflowCall::Admitted { .. }),
        "{admitted:?}"
    );
}

// Given a conversation of budget's opened while a watchdog could judge it
// When budget is restricted, and the next turn never ends by itself
// Then it stops at the fixed number of steps
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restricted_open_conversation_keeps_a_limit_on_its_steps() {
    let (host, _second) = two_providers("mock/mock-model").await;
    let id = host.create("budget").await;
    host.says("budget", &id, "Bonjour").await;
    host.define(json!({"only_model": true})).await;
    let before = host.requests().await.len();
    let path = format!("/api/v1/personas/budget/conversations/{id}/messages");
    let content = json!({"content": [{"type": "text", "text": "va sans fin"}]});
    let (status, body) = host.owner("POST", &path, &content).await;
    assert!(status.is_success(), "{body}");
    let mut seen = 0;
    for _ in 0..300 {
        tokio::time::sleep(Duration::from_millis(400)).await;
        let now = host.requests().await.len();
        if now == seen {
            break;
        }
        seen = now;
    }
    assert_eq!(seen - before, 500);
}

// Given an open conversation of budget's, keeping to its model
// When the owner renews the provider's key, adds a header, then moves its address
// Then his next message goes to the provider as it now is, each time
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_open_conversation_follows_its_provider_as_the_owner_edits_it() {
    let (host, _second) = two_providers("mock/mock-model").await;
    host.define(json!({"only_model": true})).await;
    let id = host.create("budget").await;
    host.says("budget", &id, "Bonjour").await;
    let sent = |server: Vec<wiremock::Request>| server.last().unwrap().headers.clone();

    withnav_harness::provider::auth::set_key(&host.dirs.config_dir, "mock", "new-key").unwrap();
    host.says("budget", &id, "Clé").await;
    let headers = sent(host.provider.received_requests().await.unwrap());
    assert_eq!(headers["authorization"], "Bearer new-key");

    host.provider_entry("mock", |provider| {
        provider["headers"] = json!({"x-new": "yes"})
    });
    host.says("budget", &id, "En-tête").await;
    let headers = sent(host.provider.received_requests().await.unwrap());
    assert!(headers.contains_key("x-new"));

    let moved = second_provider().await;
    host.provider_entry("mock", |provider| {
        provider["base_url"] = json!(format!("{}/v1", moved.uri()));
    });
    host.says("budget", &id, "Adresse").await;
    assert!(!moved.received_requests().await.unwrap().is_empty());
}

// Given a conversation he confirmed for another model
// When he renews that provider's key
// Then it goes on with it
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_confirmed_model_follows_its_provider_too() {
    let (host, second) = two_providers("mock/mock-model").await;
    host.define(json!({"only_model": true})).await;
    let id = host.create("budget").await;
    let path = format!("/api/v1/personas/budget/conversations/{id}/model");
    let choice = json!({"model": "second/meta", "other_reader_confirmed": true});
    let (status, body) = host.owner("POST", &path, &choice).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    host.says("budget", &id, "Bonjour").await;
    withnav_harness::provider::auth::set_key(&host.dirs.config_dir, "second", "new-key").unwrap();
    host.says("budget", &id, "Encore").await;
    let received = second.received_requests().await.unwrap();
    assert_eq!(
        received.last().unwrap().headers["authorization"],
        "Bearer new-key"
    );
}

// Given the Coordinator keeping to its model, Ops on the same one without the setting, and a
//   workflow of Ops it may call
// When the owner reads who reads the Coordinator
// Then neither is listed as a reading, and both are said not to run
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_list_shows_nothing_that_is_refused() {
    let (host, _second) = two_providers("mock/mock-model").await;
    let path = "/api/v1/personas/coordinator/definition";
    let [mut inner, _] = relayed();
    inner["callable"]["allow"] = json!(["coordinator", "ops"]);
    host.activate(&inner).await;
    host.restrict("coordinator").await;
    let readers = host.read(path).await["readers"].clone();
    let lines = readers["lines"].to_string();
    assert!(!lines.contains("« ops »"), "{lines}");
    assert!(!lines.contains("« interne »"), "{lines}");
    let not_run = readers["not_run"].to_string();
    assert!(not_run.contains("« ops »"), "{not_run}");
    assert!(not_run.contains("« interne »"), "{not_run}");
}
