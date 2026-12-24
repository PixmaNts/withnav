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
            let asked = messages[last]["content"].to_string().contains("va voir");
            let found = messages[last..].iter().any(|m| m["role"] == "tool");
            if asked && !found && !body["tools"].as_array().is_none_or(Vec::is_empty) {
                return support::call_tool("fetch", &json!({"url": "http://127.0.0.1:9/x"}));
            }
            support::text("Noté.")
        })
        .mount(&server)
        .await;
    server
}

/// A host whose every background layer is the second provider's.
async fn two_providers(model: &str) -> (Host, MockServer) {
    let second = second_provider().await;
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
    std::fs::write(dirs.config_dir.join("config.json"), config.to_string()).unwrap();
    withnav_harness::provider::auth::set_key(&dirs.config_dir, "second", "test-key").unwrap();
    let clock = Arc::new(HandClock::new(SystemTime::now()));
    let mut host = Host::open(root, dirs, provider, clock, script, String::new()).await;
    host.pair().await;
    host.look().await;
    (host, second)
}

const DEFINITION: &str = "/api/v1/personas/budget/definition";

impl Host {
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
