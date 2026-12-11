//! The owner's persona definition editor through the web host's router: Budget's definition read
//! and saved over its real file, checked field by field, installed for Budget's next
//! conversations without restarting the host, and kept after a restart. What a conversation
//! actually runs with is read from the requests a scripted local provider receives; every
//! directory is temporary and no port is opened.

use std::time::Duration;

use assistant::AssistantDirs;
use assistant::grants::Presence;
use assistant::pairing::PairingStore;
use assistant::persona_host::PersonaHost;
use assistant::personas::{CONVERSATIONAL, Persona, definition_file};
use assistant::profile;
use assistant::web::{Conversations, HostConfig, HostState, router};
use assistant_engine::Engine;
use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use axum::response::Response;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, ResponseTemplate};

const TOKEN: &str = "0123456789abcdef0123456789abcdef";
const ORIGIN: &str = "http://127.0.0.1:8711";
const BUDGET: &str = "/api/v1/personas/budget/definition";

struct Host {
    _root: tempfile::TempDir,
    dirs: AssistantDirs,
    personas: PersonaHost,
    app: Router,
    cookie: String,
    provider: MockServer,
}

fn now_ms() -> i64 {
    i64::try_from(time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000).unwrap()
}

#[path = "support/personas.rs"]
mod support;

/// The default `config.json`: the `assistant` agent is the default and uses the first model.
fn default_config() -> Value {
    json!({"default_agent": profile::AGENT, "agents": {profile::AGENT: {"model": "mock/mock-model"}}})
}

/// Two chat models of one scripted provider, and `config` as `config.json`.
fn configure(dirs: &AssistantDirs, base: &str, config: &Value) {
    dirs.create().unwrap();
    let model = |name: &str| {
        json!({"provider": "mock", "model": name, "reasoning_history": "preserve",
               "context_window": 128000, "supports_tools": true})
    };
    let models = json!({
        "providers": {"mock": {
            "base_url": format!("{base}/v1"),
            "api_key_env": "ASSISTANT_TEST_KEY_NEVER_SET",
            "headers": {},
            "connect_timeout_ms": 2000,
            "request_timeout_ms": 20000
        }},
        "models": {"mock/mock-model": model("mock-model"), "mock/other-model": model("other-model")}
    });
    std::fs::write(dirs.models_path(), models.to_string()).unwrap();
    std::fs::write(dirs.config_dir.join("config.json"), config.to_string()).unwrap();
    withnav_harness::provider::auth::set_key(&dirs.config_dir, "mock", "test-key").unwrap();
}

fn reply() -> ResponseTemplate {
    let chunk =
        json!({"choices": [{"index": 0, "finish_reason": "stop", "delta": {"content": "Noté."}}]});
    ResponseTemplate::new(200).set_body_raw(
        format!("data: {chunk}\n\ndata: [DONE]\n\n"),
        "text/event-stream",
    )
}

impl Host {
    async fn new() -> Self {
        Self::configured(&default_config(), None).await
    }

    /// A host whose `config.json` is `config` and `persona-mcp.json` is `declarations`.
    async fn configured(config: &Value, declarations: Option<Value>) -> Self {
        let provider = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(reply())
            .mount(&provider)
            .await;
        let root = tempfile::tempdir().unwrap();
        let dirs = AssistantDirs::under(&root.path().join("assistant")).unwrap();
        configure(&dirs, &provider.uri(), config);
        if let Some(declarations) = declarations {
            std::fs::write(
                dirs.config_dir.join("persona-mcp.json"),
                declarations.to_string(),
            )
            .unwrap();
        }
        let engine = Engine::open(dirs.engine_db()).unwrap();
        let mut host = Self::serving(root, dirs, engine, provider, String::new());
        let code = PairingStore::open(&host.dirs.browser_db())
            .unwrap()
            .mint_code(now_ms())
            .unwrap();
        let response = host
            .send(
                "POST",
                "/api/v1/pair/exchange",
                &json!({ "code": code }).to_string(),
                &[("origin", ORIGIN)],
            )
            .await;
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        let cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
        host.cookie = cookie.split_once("; ").unwrap().0.to_owned();
        host
    }

    fn serving(
        root: tempfile::TempDir,
        dirs: AssistantDirs,
        engine: Engine,
        provider: MockServer,
        cookie: String,
    ) -> Self {
        let personas = PersonaHost::start(&dirs, None, &engine, Presence::Owner).unwrap();
        let config = HostConfig {
            listen: "127.0.0.1:8711".parse().unwrap(),
            public_origin: None,
        };
        let state = HostState::new(engine, dirs.browser_db(), TOKEN.into(), &config)
            .unwrap()
            .with_conversations(Conversations::from_host(&personas));
        Self {
            _root: root,
            dirs,
            personas,
            app: router(state),
            cookie,
            provider,
        }
    }

    /// The same home, provider and paired browser after a restart.
    async fn restart(self) -> Self {
        self.personas.close().await;
        let Self {
            _root,
            dirs,
            personas,
            app,
            cookie,
            provider,
        } = self;
        drop((app, personas));
        // The engine's writer thread lets go of engine.db's lock once it has drained.
        let mut engine = Engine::open(dirs.engine_db());
        for _ in 0..100 {
            if !matches!(engine, Err(assistant_engine::EngineError::InUse(_))) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
            engine = Engine::open(dirs.engine_db());
        }
        Self::serving(_root, dirs, engine.unwrap(), provider, cookie)
    }

    async fn send(
        &self,
        method: &str,
        path: &str,
        body: &str,
        headers: &[(&str, &str)],
    ) -> Response {
        let mut request = Request::builder().method(method).uri(path);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        self.app
            .clone()
            .oneshot(request.body(Body::from(body.to_owned())).unwrap())
            .await
            .unwrap()
    }

    async fn read(&self, path: &str) -> Response {
        self.send("GET", path, "", &[("cookie", &self.cookie)])
            .await
    }

    async fn owner(&self, method: &str, path: &str, body: &Value) -> Response {
        self.send(
            method,
            path,
            &body.to_string(),
            &[
                ("cookie", &self.cookie),
                ("x-assistant-request", "1"),
                ("origin", ORIGIN),
                ("content-type", "application/json"),
            ],
        )
        .await
    }

    async fn definition(&self) -> Value {
        let response = self.read(BUDGET).await;
        assert_eq!(response.status(), StatusCode::OK);
        json_body(response).await
    }

    async fn create(&self, persona: &str) -> String {
        let response = self
            .owner(
                "POST",
                &format!("/api/v1/personas/{persona}/conversations"),
                &json!({}),
            )
            .await;
        let body = json_body(response).await;
        body["session_id"]
            .as_str()
            .expect("a conversation")
            .to_owned()
    }

    /// Sends `text` to `persona`'s conversation `id`, waits for the end of the turn, and
    /// returns the request the provider received for it.
    async fn turn(&self, persona: &str, id: &str, text: &str) -> Value {
        let service = self
            .personas
            .service(Persona::conversational(persona).unwrap())
            .unwrap();
        let cursor = service
            .session_summary(id.parse().unwrap())
            .await
            .unwrap()
            .current_seq;
        let before = self.provider.received_requests().await.unwrap().len();
        let sent = self
            .owner(
                "POST",
                &format!("/api/v1/personas/{persona}/conversations/{id}/messages"),
                &json!({"content": [{"type": "text", "text": text}]}),
            )
            .await;
        assert_eq!(sent.status(), StatusCode::OK);
        self.until_turn_end(persona, id, cursor).await;
        let requests = self.provider.received_requests().await.unwrap();
        assert_eq!(requests.len(), before + 1, "one model request per turn");
        serde_json::from_slice(&requests.last().unwrap().body).unwrap()
    }

    async fn until_turn_end(&self, persona: &str, id: &str, cursor: u64) {
        let cursor = cursor.to_string();
        let response = self
            .send(
                "GET",
                &format!("/api/v1/personas/{persona}/conversations/{id}/events"),
                "",
                &[("cookie", &self.cookie), ("last-event-id", &cursor)],
            )
            .await;
        assert_eq!(response.status(), StatusCode::OK);
        let mut body = response.into_body();
        let mut text = String::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        while !text.contains("\"turn.end\"") {
            let next = tokio::time::timeout_at(deadline, body.frame())
                .await
                .expect("the turn ended within 30 s")
                .expect("the stream stays open until the turn ends")
                .unwrap();
            if let Ok(data) = next.into_data() {
                text.push_str(std::str::from_utf8(&data).unwrap());
            }
        }
    }
}

async fn json_body(response: Response) -> Value {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

/// The system text and tool names of a provider request, and its model.
fn request_parts(request: &Value) -> (String, Vec<String>, String) {
    let system = request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "system")
        .map(|m| m["content"].to_string())
        .collect::<Vec<_>>()
        .join("\n");
    let mut tools: Vec<String> = request["tools"]
        .as_array()
        .map(|tools| {
            tools
                .iter()
                .map(|t| t["function"]["name"].as_str().unwrap().to_owned())
                .collect()
        })
        .unwrap_or_default();
    tools.sort();
    (system, tools, request["model"].as_str().unwrap().to_owned())
}

/// The editable fields of `view` as an edit, on its revision.
fn edit_of(view: &Value) -> Value {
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
    let mcp: Vec<Value> = view["mcp"]["servers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| json!({"server": s["id"], "tools": s["granted"]}))
        .collect();
    json!({
        "revision": view["revision"],
        "description": view["description"],
        "role": view["role"],
        "model": view["model"]["configured"],
        "access": view["access"],
        "root": view["root"]["configured"],
        "tools": tools,
        "mcp": mcp,
    })
}

fn set_group(edit: &mut Value, group: &str, whole: bool, granted: &[&str]) {
    let entry = edit["tools"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|g| g["group"] == group)
        .unwrap();
    *entry = json!({"group": group, "whole": whole, "granted": granted});
}

async fn assert_invalid(host: &Host, edit: &Value, status: StatusCode, code: &str, path: &str) {
    let file = definition_file(&host.dirs.personas_dir, Persona::Budget);
    let before = std::fs::read(&file).unwrap();
    let response = host.owner("PUT", BUDGET, edit).await;
    assert_eq!(response.status(), status, "{edit}");
    let body = json_body(response).await;
    assert_eq!(body["code"], code, "{body}");
    if !path.is_empty() {
        assert_eq!(body["errors"][0]["path"], path, "{body}");
    }
    assert_eq!(
        std::fs::read(&file).unwrap(),
        before,
        "a refused edit wrote"
    );
}

// Given a running host and the owner's paired browser
// When the owner reads Budget's definition
// Then it is the file's, self-describing: role as contract, model layers, rights by group with
//   fetch and the engine's groups shown as unavailable with their reason, the default root,
//   no MCP server; a bearer and an unknown persona are refused
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owner_reads_a_persona_definition_from_its_file() {
    let host = Host::new().await;
    let view = host.definition().await;
    let file = definition_file(&host.dirs.personas_dir, Persona::Budget);
    assert_eq!(view["file"], json!(file));
    assert!(
        view["revision"].as_str().unwrap().starts_with("sha256:"),
        "{view}"
    );
    assert_eq!(
        view["role"],
        "Help the owner reason about budgets using supplied facts; distinguish estimates from verified amounts. Ask before consequential action."
    );
    assert!(view["role_note"].as_str().unwrap().contains("contract"));
    assert_eq!(
        view["model"],
        json!({"configured": null, "assignment": null, "default_agent": "mock/mock-model",
               "host_override": null, "effective": "mock/mock-model", "source": "default_agent",
               "options": "/api/v1/personas/budget/models"})
    );
    assert_eq!(view["access"], "full");
    assert_eq!(view["root"]["configured"], Value::Null);
    assert_eq!(view["root"]["running"], view["root"]["default"]);
    let group = |id: &str| {
        view["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["id"] == id)
            .unwrap()
            .clone()
    };
    let ids: Vec<&str> = view["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        ["files", "agentic", "web", "tasks", "workflows", "system"]
    );
    let files = group("files");
    assert_eq!(files["whole"], false);
    assert!(
        files["tools"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["granted"] == true && t["available"] == true)
    );
    let web = group("web");
    assert_eq!(web["whole_allowed"], false);
    assert_eq!(web["tools"][0]["name"], "fetch");
    assert_eq!(web["tools"][0]["available"], false);
    assert!(web["note"].as_str().unwrap().contains("MCP"));
    let tasks = group("tasks");
    assert_eq!(tasks["whole_allowed"], false);
    assert!(
        tasks["tools"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("Coordinator only")
    );
    let system = group("system");
    assert!(
        system["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "bash" && t["available"] == false)
    );
    assert_eq!(view["mcp"]["servers"], json!([]));
    assert_eq!(view["pending_restart"], json!([]));
    assert!(view.get("applied").is_none());

    let bearer = format!("Bearer {TOKEN}");
    let refused = host
        .send("GET", BUDGET, "", &[("authorization", &bearer)])
        .await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        host.read("/api/v1/personas/mail-extraction/definition")
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
    host.personas.close().await;
}

// Given a Budget conversation started before the edit
// When the owner saves a new role, model and native tools for Budget, without a restart
// Then the file holds them, Budget's next conversation's request carries the new contract,
//   model and tools, the earlier conversation keeps what it started with and its history, the
//   Coordinator is untouched, and after a restart the edit is still the definition
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_saved_edit_reaches_the_next_conversation_without_a_restart() {
    let host = Host::new().await;
    let earlier = host.create("budget").await;
    let coordinator = host.create("coordinator").await;
    let first = host.turn("budget", &earlier, "Bonjour").await;
    let (old_system, old_tools, old_model) = request_parts(&first);
    assert!(old_system.contains("reason about budgets"), "{old_system}");
    assert_eq!(old_model, "mock-model");
    assert!(old_tools.contains(&"write".to_owned()), "{old_tools:?}");

    let view = host.definition().await;
    let mut edit = edit_of(&view);
    edit["role"] = json!("Tiens le budget du foyer au centime près.");
    edit["description"] = json!("Household budget");
    edit["model"] = json!("mock/other-model");
    set_group(&mut edit, "files", false, &["read", "grep"]);
    set_group(&mut edit, "agentic", false, &["ask"]);
    let saved = host.owner("PUT", BUDGET, &edit).await;
    assert_eq!(saved.status(), StatusCode::OK);
    let saved = json_body(saved).await;
    assert_eq!(
        saved["applied"],
        json!({"new_conversations": ["description", "role", "model", "tools"], "restart": []})
    );
    assert_eq!(saved["pending_restart"], json!([]));
    assert_eq!(saved["model"]["source"], "definition");
    assert_ne!(saved["revision"], view["revision"]);
    let file = definition_file(&host.dirs.personas_dir, Persona::Budget);
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("Tiens le budget du foyer"), "{text}");
    assert!(text.contains("\"mock/other-model\""), "{text}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    assert_eq!(host.definition().await["revision"], saved["revision"]);

    let next = host.create("budget").await;
    let request = host.turn("budget", &next, "Combien ce mois-ci ?").await;
    let (system, tools, model) = request_parts(&request);
    assert!(system.contains("au centime près"), "{system}");
    assert!(!system.contains("reason about budgets"), "{system}");
    assert_eq!(model, "other-model");
    assert_eq!(tools, ["ask", "grep", "read"]);

    // The earlier conversation keeps its contract, model and tools, and its history.
    let again = host.turn("budget", &earlier, "Et la suite ?").await;
    let (system, tools, model) = request_parts(&again);
    assert!(system.contains("reason about budgets"), "{system}");
    assert_eq!(model, "mock-model");
    assert_eq!(tools, old_tools);
    let history = again["messages"].to_string();
    assert!(history.contains("Bonjour"), "{history}");

    // Another persona's service is not touched.
    let coordinator_request = host.turn("coordinator", &coordinator, "Salut").await;
    assert!(
        request_parts(&coordinator_request)
            .1
            .contains(&"task_create".to_owned())
    );

    let host = host.restart().await;
    let reread = host.definition().await;
    assert_eq!(reread["role"], "Tiens le budget du foyer au centime près.");
    assert_eq!(reread["model"]["configured"], "mock/other-model");
    assert_eq!(reread["pending_restart"], json!([]));
    let listed = json_body(host.read("/api/v1/personas/budget/conversations").await).await;
    assert_eq!(listed["sessions"].as_array().unwrap().len(), 2, "{listed}");
    let after = host.create("budget").await;
    let (system, tools, model) = request_parts(&host.turn("budget", &after, "Bonjour").await);
    assert!(system.contains("au centime près"));
    assert_eq!(model, "other-model");
    assert_eq!(tools, ["ask", "grep", "read"]);
    host.personas.close().await;
}

// Given Budget's definition
// When the owner saves edits that are not valid, or made on an older revision
// Then each is refused naming its field, the file keeps its bytes, and Budget's next
//   conversation still runs with the definition as it was
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_invalid_edit_changes_nothing() {
    let host = Host::new().await;
    let view = host.definition().await;
    let valid = edit_of(&view);
    let unprocessable = StatusCode::UNPROCESSABLE_ENTITY;
    type Change = Box<dyn Fn(&mut Value)>;
    let cases: Vec<(Change, &str)> = vec![
        (Box::new(|e| e["model"] = json!("mock/unknown")), "/model"),
        (Box::new(|e| e["access"] = json!("admin")), "/access"),
        (Box::new(|e| e["role"] = json!("  ")), "/role"),
        (
            Box::new(|e| e["description"] = json!("two\nlines")),
            "/description",
        ),
        (
            Box::new(|e| set_group(e, "web", false, &["fetch"])),
            "/tools/web",
        ),
        (
            Box::new(|e| set_group(e, "system", false, &["bash"])),
            "/tools/system",
        ),
        (
            Box::new(|e| set_group(e, "tasks", false, &["task_create"])),
            "/tools/tasks",
        ),
        (
            Box::new(|e| set_group(e, "workflows", true, &[])),
            "/tools/workflows",
        ),
        (
            Box::new(|e| set_group(e, "files", false, &["ask"])),
            "/tools/files",
        ),
        (
            Box::new(|e| {
                e["tools"].as_array_mut().unwrap().pop();
            }),
            "/tools/system",
        ),
        (
            Box::new(|e| e["mcp"] = json!([{"server": "Sear", "tools": ["x"]}])),
            "/mcp",
        ),
        (Box::new(|e| e["root"] = json!("relative/budget")), "/root"),
    ];
    for (change, path) in cases {
        let mut edit = valid.clone();
        change(&mut edit);
        assert_invalid(&host, &edit, unprocessable, "definition_invalid", path).await;
    }
    // A root inside the assistant's own configuration is refused by the start's root checks.
    let mut edit = valid.clone();
    edit["root"] = json!(host.dirs.config_dir.join("budget"));
    assert_invalid(&host, &edit, unprocessable, "definition_invalid", "/root").await;
    // A forgotten field is malformed, never a removal.
    let mut edit = valid.clone();
    edit.as_object_mut().unwrap().remove("model");
    assert_invalid(&host, &edit, StatusCode::BAD_REQUEST, "malformed", "").await;
    let mut edit = valid.clone();
    edit["extra"] = json!(1);
    assert_invalid(&host, &edit, StatusCode::BAD_REQUEST, "malformed", "").await;
    // An edit made before a later change of the file never overwrites it.
    let file = definition_file(&host.dirs.personas_dir, Persona::Budget);
    let mut text = std::fs::read_to_string(&file).unwrap();
    text.push_str("Edited by hand.\n");
    std::fs::write(&file, &text).unwrap();
    assert_invalid(
        &host,
        &valid,
        StatusCode::CONFLICT,
        "definition_changed",
        "",
    )
    .await;
    let reread = host.definition().await;
    assert_eq!(
        reread["pending_restart"],
        json!(["role"]),
        "a hand edit is not applied until a restart"
    );
    // Budget still runs with the definition the host started with.
    let id = host.create("budget").await;
    let (system, tools, model) = request_parts(&host.turn("budget", &id, "Bonjour").await);
    assert!(system.contains("reason about budgets"));
    assert!(!system.contains("Edited by hand"));
    assert_eq!(model, "mock-model");
    assert_eq!(tools, ["edit", "glob", "grep", "read", "write"]);
    host.personas.close().await;
}

// Given Budget's definition
// When the owner grants the files group whole, moves the root and grants an MCP tool
// Then the file says `groups: [files]` with no per-tool list for it, the tools apply to the
//   next conversation, while the root and the MCP grant are reported as waiting for a
//   restart, and do apply after it
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn root_and_mcp_wait_for_a_restart_and_say_so() {
    let host = Host::new().await;
    let view = host.definition().await;
    let mut edit = edit_of(&view);
    set_group(&mut edit, "files", true, &[]);
    let elsewhere = host
        .dirs
        .persona_roots
        .parent()
        .unwrap()
        .join("budget-notes");
    edit["root"] = json!(elsewhere);
    edit["mcp"] = json!([{"server": "searxng", "tools": ["searxng_web_search"]}]);
    let saved = host.owner("PUT", BUDGET, &edit).await;
    assert_eq!(saved.status(), StatusCode::OK);
    let saved = json_body(saved).await;
    assert_eq!(
        saved["applied"],
        json!({"new_conversations": ["tools"], "restart": ["mcp", "root"]})
    );
    assert_eq!(saved["pending_restart"], json!(["mcp", "root"]));
    assert!(
        !elsewhere.exists(),
        "a pending root is not created before the restart"
    );
    let text =
        std::fs::read_to_string(definition_file(&host.dirs.personas_dir, Persona::Budget)).unwrap();
    assert!(text.contains("groups:\n  - \"files\"\n"), "{text}");
    assert!(!text.contains("\"read\": true"), "{text}");
    let group = &saved["tools"][0];
    assert_eq!(group["whole"], true);
    assert_eq!(
        saved["mcp"]["servers"],
        json!([{"id": "searxng", "declared": false, "state": null,
                "granted": ["searxng_web_search"]}])
    );
    assert_eq!(saved["root"]["running"], view["root"]["running"]);

    let host = host.restart().await;
    let reread = host.definition().await;
    assert_eq!(reread["pending_restart"], json!([]));
    assert_eq!(reread["root"]["running"], json!(elsewhere));
    assert!(elsewhere.is_dir());
    for persona in CONVERSATIONAL {
        assert!(host.personas.service(persona).is_some());
    }
    host.personas.close().await;
}

// Given config.json naming the Coordinator as its default agent, with its own model, and another
//   model for `assistant`, as nav's habits leave it; and Shopper's search server ready
// When the owner starts conversations with Budget, Shopper and the Coordinator
// Then each runs: Budget and Shopper fall back to the `assistant` model, never the
//   Coordinator's; the Coordinator keeps its assignment; Shopper is offered its search tool;
//   and a model saved in Budget's definition wins over the fallback in its next conversation
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_persona_starts_whatever_agent_config_json_makes_the_default() {
    let mcp = support::mcp_server().await;
    let config = json!({"default_agent": "coordinator", "agents": {
        "coordinator": {"model": "mock/other-model"},
        profile::AGENT: {"model": "mock/mock-model"},
    }});
    let host = Host::configured(&config, Some(support::declaration(&mcp))).await;
    host.personas
        .service(Persona::Shopper)
        .unwrap()
        .wait_for_mcp()
        .await;
    for (persona, model) in [
        ("budget", "mock-model"),
        ("shopper", "mock-model"),
        ("ops", "mock-model"),
        ("coordinator", "other-model"),
    ] {
        let id = host.create(persona).await;
        let (_, tools, used) = request_parts(&host.turn(persona, &id, "Bonjour").await);
        assert_eq!(used, model, "{persona}");
        if persona == "shopper" {
            assert!(
                tools.contains(&support::SEARCH_WIRE.to_owned()),
                "{tools:?}"
            );
        }
    }
    let view = host.definition().await;
    assert_eq!(view["model"]["default_agent"], "mock/mock-model");
    assert_eq!(view["model"]["source"], "default_agent");
    assert_eq!(view["model"]["effective"], "mock/mock-model");
    let mut edit = edit_of(&view);
    edit["model"] = json!("mock/other-model");
    assert_eq!(
        host.owner("PUT", BUDGET, &edit).await.status(),
        StatusCode::OK
    );
    let id = host.create("budget").await;
    let (_, _, used) = request_parts(&host.turn("budget", &id, "Bonjour").await);
    assert_eq!(used, "other-model");
    host.personas.close().await;
}
