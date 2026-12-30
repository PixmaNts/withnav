//! The owner's persona definition editor through the web host's router: Budget's definition read
//! and saved over its real file, checked field by field, installed for Budget's next
//! conversations without restarting the host, and kept after a restart. What a conversation
//! actually runs with is read from the requests a scripted local provider receives; every
//! directory is temporary and no port is opened.

use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use axum::response::Response;
use bosco::BoscoDirs;
use bosco::pairing::PairingStore;
use bosco::persona_host::PersonaHost;
use bosco::personas::{Persona, definition_file};
use bosco::profile;
use bosco::web::{Conversations, HostConfig, HostState, router};
use bosco_engine::Engine;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, ResponseTemplate};

const ORIGIN: &str = "http://127.0.0.1:8711";
const BUDGET: &str = "/api/v1/personas/budget/definition";
/// Budget's definition in the editor's canonical output shape, carrying other header fields.
const BUDGET_AUTO: &str = "---\ndescription: Budgets du foyer\nmodel: mock/mock-model\ntools:\n  grep: true\n  read: true\n---\nTiens les comptes du foyer.\n";

// Given a role and a persona sharing a model
// When the owner replaces it, then undoes the replacement
// Then both models are restored and the persona's original bytes are preserved
#[tokio::test]
async fn replacement_round_trip_restores_exact_persona_bytes() {
    let host = Host::with_definitions(
        MockServer::start().await,
        None,
        &[("budget.md", BUDGET_AUTO)],
    )
    .await;
    let revision = host.revision();
    let response = host
        .owner(
            "POST",
            "/api/v1/admin/models/mock%2Fmock-model/replace",
            &json!({"revision": revision, "to":"mock/other-model"}),
        )
        .await;
    let status = response.status();
    let response: Value =
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(status, StatusCode::OK, "{response}");
    let file = host.dirs.personas_dir.join("budget.md");
    assert!(
        std::fs::read_to_string(&file)
            .unwrap()
            .contains("mock/other-model")
    );
    let undo = format!(
        "/api/v1/admin/models/replace/{}/undo",
        response["undo_token"].as_str().unwrap()
    );
    assert_eq!(
        host.owner("POST", &undo, &json!(null)).await.status(),
        StatusCode::OK
    );
    assert_eq!(std::fs::read(&file).unwrap(), BUDGET_AUTO.as_bytes());
    let revision = host.revision();
    let response = host
        .owner(
            "POST",
            "/api/v1/admin/models/mock%2Fmock-model/replace",
            &json!({"revision": revision, "to":"mock/other-model"}),
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let response: Value =
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let undo = format!(
        "/api/v1/admin/models/replace/{}/undo",
        response["undo_token"].as_str().unwrap()
    );
    let changed = std::fs::read_to_string(&file)
        .unwrap()
        .replace("Tiens", "Vérifie");
    std::fs::write(&file, &changed).unwrap();
    assert_eq!(
        host.owner("POST", &undo, &json!(null)).await.status(),
        StatusCode::CONFLICT
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), changed);
    assert_ne!(host.revision(), revision);
    host.clock.advance(Duration::from_secs(600));
    assert_eq!(
        host.owner("POST", &undo, &json!(null)).await.status(),
        StatusCode::NOT_FOUND
    );
}

/// A second persona, on the same model as Budget, to show a persona failure leaves its sibling's
/// file alone.
const SHOPPER_ON_MODEL: &str = "---\ndescription: Compares shopping choices\nmodel: mock/mock-model\naccess: full\n---\nHelp compare shopping choices. SHOPPER-CONTRACT\n";

/// A host serving `definitions`.
async fn administered(definitions: &[(&str, &str)]) -> Host {
    Host::with_definitions(MockServer::start().await, None, definitions).await
}

impl Host {
    fn administration(&self) -> bosco_core::api::admin::AdminState {
        self.personas.model_admin().state().unwrap()
    }

    fn revision(&self) -> String {
        self.administration().revision
    }

    /// Every file an administration save may write, by name.
    fn administered_files(&self) -> std::collections::BTreeMap<String, Vec<u8>> {
        let mut files = std::collections::BTreeMap::new();
        let mut read = |dir: &std::path::Path, names: Vec<String>| {
            for name in names {
                if let Ok(bytes) = std::fs::read(dir.join(&name)) {
                    files.insert(name, bytes);
                }
            }
        };
        read(
            &self.dirs.config_dir,
            ["models.json", "config.json"].map(str::to_owned).to_vec(),
        );
        let personas = std::fs::read_dir(&self.dirs.personas_dir)
            .unwrap()
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .filter(|name| name.ends_with(".md"))
            .collect();
        read(&self.dirs.personas_dir, personas);
        files
    }

    /// The administration API's answer to replacing `mock/mock-model` by `to`.
    async fn replace_mock_model(&self, to: &str) -> Response {
        let revision = self.revision();
        self.owner(
            "POST",
            "/api/v1/admin/models/mock%2Fmock-model/replace",
            &json!({"to": to, "revision": revision}),
        )
        .await
    }
}

// Given Budget and a second persona on one model, the second one's file no longer readable by
//   the editor
// When the owner replaces the model
// Then the answer is 422 `persona_refused` naming that persona, and Budget's file, which would
//   have been rewritten, the assignments and the runtime files are untouched
#[tokio::test]
async fn a_replacement_rewrites_every_persona_or_none() {
    let host = administered(&[("budget.md", BUDGET_AUTO), ("shopper.md", SHOPPER_ON_MODEL)]).await;
    std::fs::write(
        host.dirs.personas_dir.join("shopper.md"),
        "---\naccess: nonsense\n---\nbroken by hand\n",
    )
    .unwrap();
    let state = host.administration();
    let files = host.administered_files();

    let response = host.replace_mock_model("mock/other-model").await;

    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let answer = json_body(response).await;
    assert_eq!(answer["errors"][0]["code"], "persona_refused", "{answer}");
    assert!(
        answer["errors"][0]["message"]
            .as_str()
            .unwrap()
            .starts_with("shopper:"),
        "{answer}"
    );
    assert_eq!(host.administered_files(), files);
    assert_eq!(host.administration(), state);
    assert_eq!(
        host.definition().await["model"]["configured"],
        "mock/mock-model"
    );
}

// Given Budget on a model but no running service for it (the host opened Bosco alone),
//   while the model's usage names Budget
// When the owner replaces the model
// Then Budget's definition is rewritten with the others, so no persona is reported as changed
//   and left on the old model
#[tokio::test]
async fn a_persona_without_a_running_service_is_replaced_like_the_others() {
    let host = administered(&[("budget.md", BUDGET_AUTO)]).await;
    let host = host.restart_only(&[Persona::Bosco]).await;
    assert!(host.personas.service(Persona::Budget).is_none());
    let revision = host.revision();

    let response = host.replace_mock_model("mock/other-model").await;

    assert_eq!(response.status(), StatusCode::OK);
    let result = json_body(response).await;
    assert_eq!(result["changed"]["personas"], json!(["budget"]), "{result}");
    let file = std::fs::read_to_string(host.dirs.personas_dir.join("budget.md")).unwrap();
    assert!(file.contains("mock/other-model"), "{file}");
    assert!(!file.contains("mock/mock-model"), "{file}");
    assert_ne!(host.revision(), revision);

    let undo = format!(
        "/api/v1/admin/models/replace/{}/undo",
        result["undo_token"].as_str().unwrap()
    );
    assert_eq!(
        host.owner("POST", &undo, &json!(null)).await.status(),
        StatusCode::OK
    );
    assert_eq!(
        std::fs::read(host.dirs.personas_dir.join("budget.md")).unwrap(),
        BUDGET_AUTO.as_bytes()
    );
}

struct Host {
    _root: tempfile::TempDir,
    dirs: BoscoDirs,
    personas: PersonaHost,
    app: Router,
    cookie: String,
    provider: MockServer,
    /// The engine the router serves, timed by `clock`, which the test moves.
    engine: Engine,
    clock: Arc<HandClock>,
}

#[path = "support/clock.rs"]
mod clock;
use clock::HandClock;
use std::sync::Arc;

#[path = "support/eventually.rs"]
mod eventually;
#[path = "support/logs.rs"]
mod log_capture;
#[path = "support/vault.rs"]
mod vault_support;

#[path = "host_persona_editor/acp_agents.rs"]
mod acp_agents;

#[path = "host_persona_editor/live_changes.rs"]
mod live_changes;

#[path = "host_persona_editor/mcp_proposal.rs"]
mod mcp_proposal;

#[path = "host_persona_editor/secret_requests.rs"]
mod secret_requests;

#[path = "host_persona_editor/settings_tools.rs"]
mod settings_tools;

/// Every file under `dir` that holds `needle`.
fn holding(dir: &std::path::Path, needle: &str) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(holding(&path, needle));
        } else if let Ok(bytes) = std::fs::read(&path)
            && bytes.windows(needle.len()).any(|w| w == needle.as_bytes())
        {
            found.push(path);
        }
    }
    found
}

#[path = "host_persona_editor/updates.rs"]
mod updates;

#[path = "host_persona_editor/telegram_approvals.rs"]
mod telegram_approvals;
#[path = "host_persona_editor/telegram_media.rs"]
mod telegram_media;

fn now_ms() -> i64 {
    i64::try_from(time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000).unwrap()
}

#[path = "support/personas.rs"]
mod support;

/// A local MCP server named `searxng` in the declarations, listing whatever its list holds.
async fn fixture(tools: &[&'static str]) -> MockServer {
    support::mcp_server_changing(tools, None).await
}

/// Two chat models of one scripted provider; the default agent uses the first.
fn configure(dirs: &BoscoDirs, base: &str) {
    dirs.create().unwrap();
    let model = |name: &str| {
        json!({"provider": "mock", "model": name, "reasoning_history": "preserve",
               "context_window": 128000, "supports_tools": true})
    };
    let models = json!({
        "providers": {"mock": {
            "base_url": format!("{base}/v1"),
            "api_key_env": "BOSCO_TEST_KEY_NEVER_SET",
            "headers": {},
            "connect_timeout_ms": 2000,
            "request_timeout_ms": 20000
        }},
        "models": {"mock/mock-model": model("mock-model"), "mock/other-model": model("other-model")}
    });
    let config = json!({"default_agent": profile::AGENT, "agents": {profile::AGENT: {"model": "mock/mock-model"}}});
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
        Self::declaring(None).await
    }

    /// A host whose model answers every request with text, and whose `persona-mcp.json` is
    /// `declarations`.
    async fn declaring(declarations: Option<Value>) -> Self {
        let provider = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(reply())
            .mount(&provider)
            .await;
        Self::with_provider(provider, declarations).await
    }

    /// A host whose model is `provider` and whose `persona-mcp.json` is `declarations`.
    async fn with_provider(provider: MockServer, declarations: Option<Value>) -> Self {
        Self::with_definitions(provider, declarations, &[]).await
    }

    /// [`Host::with_provider`] with `definitions` (file name, text) written in the definitions
    /// folder before the host starts, as the owner would add them.
    async fn with_definitions(
        provider: MockServer,
        declarations: Option<Value>,
        definitions: &[(&str, &str)],
    ) -> Self {
        Self::build(provider, declarations, definitions, false).await
    }

    /// [`Host::with_provider`] whose provider is also the permission flow's Instinct layer, so
    /// its questions reach the scripted judge.
    async fn judged(provider: MockServer) -> Self {
        Self::build(provider, None, &[], true).await
    }

    async fn build(
        provider: MockServer,
        declarations: Option<Value>,
        definitions: &[(&str, &str)],
        judged: bool,
    ) -> Self {
        let root = tempfile::Builder::new()
            .prefix("bosco-dynamic-")
            .tempdir_in(std::env::temp_dir())
            .unwrap();
        let dirs = BoscoDirs::under(&root.path().join("bosco")).unwrap();
        vault_support::install_key(&dirs.config_dir, &root.path().join("vault.key"), 0x41);
        configure(&dirs, &provider.uri());
        if judged {
            let mut models: Value =
                serde_json::from_str(&std::fs::read_to_string(dirs.models_path()).unwrap())
                    .unwrap();
            models["models"][support::INSTINCT_MODEL] =
                json!({"provider": "mock", "model": "instinct", "api": "systemone"});
            std::fs::write(dirs.models_path(), models.to_string()).unwrap();
            let path = dirs.config_dir.join("config.json");
            let mut config: Value =
                serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
            config["layers"] = json!({"instinct": support::INSTINCT_MODEL});
            std::fs::write(path, config.to_string()).unwrap();
        }
        std::fs::create_dir_all(&dirs.personas_dir).unwrap();
        for (name, text) in definitions {
            std::fs::write(dirs.personas_dir.join(name), text).unwrap();
        }
        if let Some(declarations) = declarations {
            std::fs::write(
                dirs.config_dir.join("persona-mcp.json"),
                declarations.to_string(),
            )
            .unwrap();
        }
        let clock = Arc::new(HandClock::new(std::time::SystemTime::now()));
        let engine = Engine::open_with_clock(dirs.engine_db(), clock.clone()).unwrap();
        let mut host = Self::serving(root, dirs, engine, clock, provider, String::new(), None);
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
        dirs: BoscoDirs,
        engine: Engine,
        clock: Arc<HandClock>,
        provider: MockServer,
        cookie: String,
        only: Option<&[Persona]>,
    ) -> Self {
        let personas = match only {
            Some(only) => PersonaHost::start_only(&dirs, None, only, &engine),
            None => PersonaHost::start(&dirs, None, &engine),
        }
        .unwrap();
        let config = HostConfig {
            listen: "127.0.0.1:8711".parse().unwrap(),
            public_origin: None,
        };
        let state = HostState::new(engine.clone(), dirs.browser_db(), &config)
            .unwrap()
            .with_bosco_dirs(&dirs)
            .with_conversations(Conversations::from_host(&personas));
        Self {
            _root: root,
            dirs,
            personas,
            app: router(state),
            cookie,
            provider,
            engine,
            clock,
        }
    }

    /// The same home, provider and paired browser after a restart.
    async fn restart(self) -> Self {
        self.restart_with(None).await
    }

    /// [`Host::restart`] with services for `only` alone, as a host that opens one persona does;
    /// every definition is still in the roster.
    async fn restart_only(self, only: &[Persona]) -> Self {
        self.restart_with(Some(only)).await
    }

    async fn restart_with(self, only: Option<&[Persona]>) -> Self {
        self.personas.close().await;
        let Self {
            _root,
            dirs,
            personas,
            app,
            cookie,
            provider,
            engine,
            clock,
        } = self;
        drop((app, personas, engine));
        // The engine's writer thread lets go of engine.db's lock once it has drained.
        let open = || Engine::open_with_clock(dirs.engine_db(), clock.clone());
        let mut engine = open();
        for _ in 0..100 {
            if !matches!(engine, Err(bosco_engine::EngineError::InUse(_))) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
            engine = open();
        }
        let engine = engine.unwrap();
        Self::serving(_root, dirs, engine, clock, provider, cookie, only)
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

    /// A read of the owner's page, with the header it gives to those that act.
    async fn read(&self, path: &str) -> Response {
        let headers = [("cookie", self.cookie.as_str()), ("x-bosco-request", "1")];
        self.send("GET", path, "", &headers).await
    }

    async fn owner(&self, method: &str, path: &str, body: &Value) -> Response {
        self.send(
            method,
            path,
            &body.to_string(),
            &[
                ("cookie", &self.cookie),
                ("x-bosco-request", "1"),
                ("origin", ORIGIN),
                ("content-type", "application/json"),
            ],
        )
        .await
    }

    async fn grant_introspection(&self) {
        let mut bosco = edit_of(&self.definition_of("bosco").await);
        set_group(&mut bosco, "introspection", true, &[]);
        self.save("bosco", &bosco).await;
    }

    /// The id of the proposal the scripted model's call leaves.
    async fn propose(&self, conversation: &str, call: &str) -> String {
        let requests = self.turn_all("bosco", conversation, call).await;
        let result = tool_json(requests.last().unwrap());
        result["proposal"].as_str().expect("a proposal").to_owned()
    }

    async fn proposals(&self) -> Vec<Value> {
        let body = json_body(self.read("/api/v1/proposals").await).await;
        body["proposals"].as_array().unwrap().clone()
    }

    async fn proposal(&self, id: &str) -> Value {
        let response = self.read(&format!("/api/v1/proposals/{id}")).await;
        assert_eq!(response.status(), StatusCode::OK);
        json_body(response).await
    }

    async fn answer(&self, id: &str, shown: &Value, choice: &str) -> Response {
        let body = json!({"shown": shown, "choice": choice});
        self.owner("POST", &format!("/api/v1/proposals/{id}/answer"), &body)
            .await
    }

    /// Accepts proposal `id` as corrected.
    async fn correct(&self, id: &str, shown: &Value, edited: &Value) -> Response {
        let body = json!({"shown": shown, "choice": "accept", "edited": edited});
        self.owner("POST", &format!("/api/v1/proposals/{id}/answer"), &body)
            .await
    }

    async fn personas_listed(&self) -> usize {
        let body = json_body(self.read("/api/v1/personas").await).await;
        body["personas"].as_array().unwrap().len()
    }

    async fn definition(&self) -> Value {
        self.definition_of("budget").await
    }

    async fn definition_of(&self, persona: &str) -> Value {
        let response = self
            .read(&format!("/api/v1/personas/{persona}/definition"))
            .await;
        assert_eq!(response.status(), StatusCode::OK);
        json_body(response).await
    }

    /// Saves `edit` as `persona`'s definition and returns the answer.
    async fn save(&self, persona: &str, edit: &Value) -> Value {
        let response = self
            .owner(
                "PUT",
                &format!("/api/v1/personas/{persona}/definition"),
                edit,
            )
            .await;
        let status = response.status();
        let body = json_body(response).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    /// The MCP tools `persona`'s new conversation is offered, by wire name, and the tool calls
    /// the MCP server receives while its model calls `tool`.
    async fn mcp_turn(
        &self,
        persona: &str,
        tool: &str,
        mcp: &MockServer,
    ) -> (Vec<String>, Vec<String>) {
        let before = support::calls(mcp).await.len();
        let id = self.create(persona).await;
        let requests = self.turn_all(persona, &id, &format!("call {tool} q")).await;
        let offered = support::offered(&requests[0])
            .into_iter()
            .filter(|name| name.starts_with("mcp__"))
            .collect();
        (offered, support::calls(mcp).await[before..].to_vec())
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
        let mut requests = self.turn_all(persona, id, text).await;
        assert_eq!(requests.len(), 1, "one model request per turn");
        requests.pop().unwrap()
    }

    /// Sends `text` to `persona`'s conversation `id`, waits for the end of the turn, and
    /// returns every request the provider received for it.
    async fn turn_all(&self, persona: &str, id: &str, text: &str) -> Vec<Value> {
        let found = self.personas.roster().persona(persona).cloned().unwrap();
        let service = self.personas.service(&found).unwrap();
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
        let events = self.until_turn_end(persona, id, cursor).await;
        self.allow_questions(persona, id, events).await;
        let requests = self.provider.received_requests().await.unwrap();
        requests[before..]
            .iter()
            .map(|r| serde_json::from_slice(&r.body).unwrap())
            .collect()
    }

    /// The payloads of the events of `persona`'s conversation `id` after `cursor`, up to the
    /// end of a turn.
    async fn until_turn_end(&self, persona: &str, id: &str, cursor: u64) -> Vec<Value> {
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
        text.lines()
            .filter_map(|line| line.strip_prefix("data: "))
            .filter_map(|data| serde_json::from_str(data).ok())
            .collect()
    }

    /// Answers `allow_once` to every permission question of `persona`'s conversation `id` until its
    /// turn ends without one; `events` are those of the turn so far.
    async fn allow_questions(&self, persona: &str, id: &str, events: Vec<Value>) {
        self.answer_questions(persona, id, events, "allow_once")
            .await;
    }

    /// Answers `decision` to every permission question of `persona`'s conversation `id` until its
    /// turn ends without one.
    async fn answer_questions(
        &self,
        persona: &str,
        id: &str,
        mut events: Vec<Value>,
        decision: &str,
    ) {
        let found = self.personas.roster().persona(persona).cloned().unwrap();
        let service = self.personas.service(&found).unwrap();
        for _ in 0..4 {
            let Some(asked) = events
                .iter()
                .rev()
                .find(|e| e["kind"] == "permission.requested")
                .map(|e| e["payload"].clone())
            else {
                return;
            };
            let cursor = service
                .session_summary(id.parse().unwrap())
                .await
                .unwrap()
                .current_seq;
            let request = asked["request_id"].as_str().unwrap();
            let answered = self
                .owner(
                    "POST",
                    &format!("/api/v1/personas/{persona}/conversations/{id}/questions/{request}"),
                    &json!({"kind": "permission", "decision": decision, "call_digest": asked["call_digest"],
                            "turn_id": asked["turn_id"]}),
                )
                .await;
            assert_eq!(answered.status(), StatusCode::OK);
            events = self.until_turn_end(persona, id, cursor).await;
        }
        panic!("the questions never stopped");
    }
}

/// The value of the line `label` of a proposal.
fn line<'a>(proposal: &'a Value, label: &str) -> &'a str {
    let lines = proposal["lines"].as_array().unwrap();
    let found = lines.iter().find(|l| l["label"] == label);
    found
        .and_then(|l| l["value"].as_str())
        .unwrap_or_else(|| panic!("no line {label:?}: {proposal}"))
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
//   fetch and bash available but not granted, the engine's groups unavailable with their
//   reason, the default root,
//   no MCP server; an unknown persona is refused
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
        "Aidez le propriétaire à raisonner sur les budgets à partir des éléments fournis ; distinguez les estimations des montants vérifiés. Demandez avant toute action qui a des conséquences."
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
        [
            "files",
            "agentic",
            "web",
            "shell",
            "displays",
            "tasks",
            "reminders",
            "introspection",
            "settings",
            "connections",
            "delegation",
            "scheduled_tasks",
            "apps",
            "workflow_notes",
            "workflows",
            "system"
        ]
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
    assert_eq!(
        (
            web["tools"][0]["available"].as_bool(),
            web["tools"][0]["granted"].as_bool()
        ),
        (Some(true), Some(false))
    );
    assert!(web["note"].as_str().unwrap().contains("MCP"));
    let shell = group("shell");
    assert_eq!(shell["whole_allowed"], false);
    assert_eq!(
        shell["tools"],
        json!([{"name": "bash", "granted": false, "available": true}])
    );
    assert!(shell["note"].as_str().unwrap().contains("not a sandbox"));
    let tasks = group("tasks");
    assert_eq!(tasks["whole_allowed"], true);
    assert!(
        tasks["tools"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["granted"] == false && t["available"] == true)
    );
    let workflows = group("workflows");
    assert_eq!(workflows["whole_allowed"], false);
    assert!(
        workflows["tools"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("Bosco only")
    );
    let system = group("system");
    assert!(
        system["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "session_attach" && t["available"] == false)
    );
    assert_eq!(view["mcp"]["servers"], json!([]));
    assert_eq!(view["pending_restart"], json!([]));
    assert!(view.get("applied").is_none());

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
//   Bosco is untouched, and after a restart the edit is still the definition
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_saved_edit_reaches_new_and_open_conversations_without_a_restart() {
    let host = Host::new().await;
    let earlier = host.create("budget").await;
    let bosco = host.create("bosco").await;
    let first = host.turn("budget", &earlier, "Bonjour").await;
    let (old_system, old_tools, old_model) = request_parts(&first);
    assert!(
        old_system.contains("raisonner sur les budgets"),
        "{old_system}"
    );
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
        json!({"next_message": ["description", "role", "model", "tools"]})
    );
    assert_eq!(saved["pending_restart"], json!([]));
    assert_eq!(saved["model"]["source"], "definition");
    assert_ne!(saved["revision"], view["revision"]);
    let file = definition_file(&host.dirs.personas_dir, Persona::Budget);
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("Tiens le budget du foyer"), "{text}");
    assert!(text.contains("model: mock/other-model\n"), "{text}");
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
    assert!(!system.contains("raisonner sur les budgets"), "{system}");
    assert_eq!(model, "other-model");
    assert_eq!(tools, ["ask", "grep", "read"]);

    // The earlier conversation has the new contract, model and tools from its next message, and
    // keeps its history.
    let again = host.turn("budget", &earlier, "Et la suite ?").await;
    let (system, tools, model) = request_parts(&again);
    assert!(system.contains("au centime près"), "{system}");
    assert!(!system.contains("raisonner sur les budgets"), "{system}");
    assert_eq!(model, "other-model");
    assert_eq!(tools, ["ask", "grep", "read"]);
    let history = again["messages"].to_string();
    assert!(history.contains("Bonjour"), "{history}");

    // Another persona's service is not touched.
    let bosco_request = host.turn("bosco", &bosco, "Salut").await;
    assert!(
        request_parts(&bosco_request)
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
        (Box::new(|e| set_group(e, "web", true, &[])), "/tools/web"),
        (
            Box::new(|e| set_group(e, "shell", true, &[])),
            "/tools/shell",
        ),
        (
            Box::new(|e| set_group(e, "system", false, &["request_secret"])),
            "/tools/system",
        ),
        (
            Box::new(|e| set_group(e, "workflows", false, &["workflow_propose"])),
            "/tools/workflows",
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
    // A root inside Bosco's own configuration is refused by the start's root checks.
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
    assert!(system.contains("raisonner sur les budgets"));
    assert!(!system.contains("Edited by hand"));
    assert_eq!(model, "mock-model");
    assert_eq!(tools, ["edit", "glob", "grep", "read", "write"]);
    host.personas.close().await;
}

// Given Budget's definition
// When the owner grants the files group whole, moves the root and grants an MCP tool
// Then the file says `groups: [files]` with no per-tool list for it, and all three are in effect
//   at once, the server connected and the new folder made
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tools_root_and_mcp_are_in_effect_once_saved() {
    let mcp = fixture(&[support::SEARCH, support::SIBLING]).await;
    let host = Host::declaring(Some(support::declaration(&mcp))).await;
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
    let saved = host.save("budget", &edit).await;
    assert_eq!(
        saved["applied"],
        json!({"next_message": ["tools", "mcp", "root"]})
    );
    assert_eq!(saved["pending_restart"], json!([]));
    assert!(elsewhere.is_dir());
    assert_eq!(saved["root"]["running"], json!(elsewhere));
    let text =
        std::fs::read_to_string(definition_file(&host.dirs.personas_dir, Persona::Budget)).unwrap();
    assert!(text.contains("groups:\n- files\n"), "{text}");
    assert!(!text.contains("read: true"), "{text}");
    assert_eq!(saved["tools"][0]["whole"], true);
    assert_eq!(
        saved["mcp"]["servers"],
        json!([{"id": "searxng", "declared": true, "state": "ready",
                "granted": ["searxng_web_search"], "whole": false,
                "offered": ["searxng_images", "searxng_web_search"]}])
    );
    host.personas.close().await;
}

/// The Shopper's MCP grants in an edit of its view.
fn with_mcp(view: &Value, mcp: Value) -> Value {
    let mut edit = edit_of(view);
    edit["mcp"] = mcp;
    edit
}

const URL_READ: &str = "web_url_read";
const NEWS: &str = "searxng_news";
const LATER: &str = "searxng_later";

fn wire(tool: &str) -> String {
    format!("mcp__searxng__{tool}")
}

// Given Shopper granted one tool of a local MCP server offering several
// When the owner reads its definition, grants a second tool by name, makes an unrelated edit,
//   the server adds a tool, the owner grants the server whole, the server adds another, and the
//   owner removes the grant, restarting the host where the editor says it is needed
// Then the editor lists every offered tool, granted or not; a model is offered and can call only
//   the granted ones; a list of names never takes in a tool the server adds, a whole server does;
//   an unrelated edit keeps the mode; a removed grant stops calls at once; and no other persona is
//   offered any of the server's tools
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mcp_grants_are_exact_or_whole_down_to_dispatch() {
    let listed = std::sync::Arc::new(std::sync::Mutex::new(vec![
        support::SEARCH,
        support::SIBLING,
        URL_READ,
    ]));
    let mcp = support::mcp_server_listing(listed.clone(), None).await;
    let model = support::scripted_model().await;
    let host = Host::with_provider(model, Some(support::declaration(&mcp))).await;
    let ready = |host: &Host| {
        let service = host.personas.service(Persona::Shopper).unwrap().clone();
        async move { service.wait_for_mcp().await }
    };
    ready(&host).await;

    // One of several, by name: the others are listed, never offered nor dispatched.
    let view = host.definition_of("shopper").await;
    assert_eq!(
        view["mcp"]["servers"],
        json!([{"id": "searxng", "declared": true, "state": "ready",
                "granted": [support::SEARCH], "whole": false,
                "offered": [support::SIBLING, support::SEARCH, URL_READ]}])
    );
    let (offered, calls) = host
        .mcp_turn("shopper", &wire(support::SIBLING), &mcp)
        .await;
    assert_eq!(offered, [wire(support::SEARCH)]);
    assert!(calls.is_empty(), "{calls:?}");
    let (_, calls) = host.mcp_turn("shopper", &wire(support::SEARCH), &mcp).await;
    assert_eq!(calls, [support::SEARCH]);

    // Refusals: a tool the server does not offer, a server nobody declared.
    for (mcp_edit, path) in [
        (
            json!([{"server": "searxng", "tools": [support::SEARCH, "nope"]}]),
            "/mcp/searxng",
        ),
        (
            json!([{"server": "other", "whole": true, "tools": []}]),
            "/mcp/other",
        ),
        (json!([{"server": "other", "tools": ["x"]}]), "/mcp/other"),
    ] {
        let edit = with_mcp(&view, mcp_edit);
        let response = host
            .owner("PUT", "/api/v1/personas/shopper/definition", &edit)
            .await;
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(json_body(response).await["errors"][0]["path"], path);
    }

    // A second tool by name, in effect once saved.
    let saved = host
        .save(
            "shopper",
            &with_mcp(
                &view,
                json!([{"server": "searxng", "tools": [support::SEARCH, URL_READ]}]),
            ),
        )
        .await;
    assert_eq!(saved["applied"]["next_message"], json!(["mcp"]));
    let (offered, calls) = host.mcp_turn("shopper", &wire(URL_READ), &mcp).await;
    assert_eq!(offered, [wire(support::SEARCH), wire(URL_READ)]);
    assert_eq!(calls, [URL_READ]);

    // The server adds a tool: a list of names does not take it in.
    listed.lock().unwrap().push(NEWS);
    let host = host.restart().await;
    ready(&host).await;
    let view = host.definition_of("shopper").await;
    let server = &view["mcp"]["servers"][0];
    assert_eq!(server["whole"], false);
    assert!(
        server["offered"].as_array().unwrap().contains(&json!(NEWS)),
        "{server}"
    );
    let (offered, calls) = host.mcp_turn("shopper", &wire(NEWS), &mcp).await;
    assert_eq!(offered, [wire(support::SEARCH), wire(URL_READ)]);
    assert!(calls.is_empty(), "{calls:?}");

    // The whole server: every tool it offers, and an unrelated edit keeps the mode.
    let saved = host
        .save(
            "shopper",
            &with_mcp(
                &view,
                json!([{"server": "searxng", "whole": true, "tools": []}]),
            ),
        )
        .await;
    assert_eq!(saved["mcp"]["servers"][0]["whole"], true);
    assert_eq!(saved["mcp"]["servers"][0]["granted"], json!([]));
    let text = std::fs::read_to_string(definition_file(&host.dirs.personas_dir, Persona::Shopper))
        .unwrap();
    assert!(text.contains("mcp_servers:\n- searxng\n"), "{text}");
    assert!(!text.contains("mcp:\n"), "{text}");
    let mut unrelated = with_mcp(&saved, json!([{"server": "searxng", "tools": []}]));
    unrelated["description"] = json!("Compares shopping choices, carefully");
    let saved = host.save("shopper", &unrelated).await;
    assert_eq!(saved["mcp"]["servers"][0]["whole"], true, "{saved}");
    assert_eq!(saved["applied"]["next_message"], json!(["description"]));
    let (offered, calls) = host.mcp_turn("shopper", &wire(NEWS), &mcp).await;
    assert_eq!(
        offered,
        [
            wire(support::SIBLING),
            wire(NEWS),
            wire(support::SEARCH),
            wire(URL_READ)
        ]
    );
    assert_eq!(calls, [NEWS]);

    // A tool the server adds later is the whole server's too.
    listed.lock().unwrap().push(LATER);
    let host = host.restart().await;
    ready(&host).await;
    let (offered, calls) = host.mcp_turn("shopper", &wire(LATER), &mcp).await;
    assert!(offered.contains(&wire(LATER)), "{offered:?}");
    assert_eq!(calls, [LATER]);

    // No other persona is offered any of it.
    for persona in ["budget", "ops", "bosco"] {
        let (offered, calls) = host.mcp_turn(persona, &wire(support::SEARCH), &mcp).await;
        assert!(offered.is_empty(), "{persona}: {offered:?}");
        assert!(calls.is_empty(), "{persona}: {calls:?}");
    }

    // Removed: the next conversation can no longer call it.
    let view = host.definition_of("shopper").await;
    let saved = host.save("shopper", &with_mcp(&view, json!([]))).await;
    assert_eq!(saved["applied"]["next_message"], json!(["mcp"]));
    let (offered, calls) = host.mcp_turn("shopper", &wire(support::SEARCH), &mcp).await;
    assert!(offered.is_empty(), "{offered:?}");
    assert!(calls.is_empty(), "{calls:?}");
    let host = host.restart().await;
    let (offered, calls) = host.mcp_turn("shopper", &wire(support::SEARCH), &mcp).await;
    assert!(offered.is_empty(), "{offered:?}");
    assert!(calls.is_empty(), "{calls:?}");
    assert_eq!(
        host.definition_of("shopper").await["mcp"]["servers"][0]["granted"],
        json!([])
    );
    host.personas.close().await;
}

impl Host {
    /// The owner's task board, as the web app reads it.
    async fn board(&self) -> Vec<Value> {
        json_body(self.read("/api/v1/tasks").await).await["items"]
            .as_array()
            .unwrap()
            .clone()
    }
}

/// The text of the last tool result a request carries back to the model.
fn tool_result(request: &Value) -> String {
    request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|m| m["role"] == "tool")
        .map(|m| m["content"].to_string())
        .unwrap_or_default()
}

fn board_tools(offered: &[String]) -> Vec<&str> {
    offered
        .iter()
        .map(String::as_str)
        .filter(|name| {
            bosco::engine_tools::READS
                .into_iter()
                .chain(bosco::engine_tools::WRITES)
                .any(|tool| tool == *name)
        })
        .collect()
}

// Given Shopper as installed (no task tool) and a scripted model that calls what the owner names
// When the owner grants Shopper the task board's tools from Personas, asks it to create and read
//   a task, tries a forged creator, makes Shopper read-only, then revokes the tools
// Then before the grant nothing is offered and nothing is created; after it, a new conversation
//   is offered tasks_read and task_create alone, and creates a real task to do for the owner
//   with Shopper as creator, which tasks_read reads back; a forged creator writes nothing;
//   read-only removes task_create only; a revocation stops even the earlier conversation's next
//   call; Budget is offered nothing throughout, and Shopper's file says only what was saved
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persona_granted_the_task_board_creates_and_reads_real_tasks() {
    let model = support::scripted_model().await;
    let host = Host::with_provider(model, None).await;
    let create = r#"call task_create {"title": "Comparer les aspirateurs", "category": "achats"}"#;

    let view = host.definition_of("shopper").await;
    let tasks = view["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["id"] == "tasks")
        .unwrap()
        .clone();
    assert_eq!(tasks["whole_allowed"], true, "{tasks}");
    for tool in tasks["tools"].as_array().unwrap() {
        assert_eq!(
            (tool["granted"].as_bool(), tool["available"].as_bool()),
            (Some(false), Some(true)),
            "{tool}"
        );
    }
    let workflows = view["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["id"] == "workflows")
        .unwrap();
    assert_eq!(workflows["whole_allowed"], false);
    let before = host.board().await.len();
    let id = host.create("shopper").await;
    let requests = host.turn_all("shopper", &id, create).await;
    assert!(board_tools(&support::offered(&requests[0])).is_empty());
    assert_eq!(host.board().await.len(), before);

    let mut edit = edit_of(&view);
    set_group(&mut edit, "tasks", false, &["tasks_read", "task_create"]);
    let saved = host.save("shopper", &edit).await;
    assert_eq!(saved["applied"]["next_message"], json!(["tools"]));
    let file = definition_file(&host.dirs.personas_dir, Persona::Shopper);
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(
        text.contains("task_create: true") && !text.contains("workflow"),
        "{text}"
    );

    let granted = host.create("shopper").await;
    let requests = host.turn_all("shopper", &granted, create).await;
    assert_eq!(
        board_tools(&support::offered(&requests[0])),
        ["task_create", "tasks_read"]
    );
    let board = host.board().await;
    assert_eq!(board.len(), before + 1);
    let task = board
        .iter()
        .find(|t| t["title"] == "Comparer les aspirateurs")
        .unwrap();
    assert_eq!(task["creator"], json!({"kind": "persona", "id": "shopper"}));
    assert_eq!(task["assignee"], json!({"kind": "owner"}));
    assert_eq!(task["state"], "todo");

    let forged = r#"call task_create {"title": "Forgé", "category": "achats", "creator": "bosco"}"#;
    let requests = host.turn_all("shopper", &granted, forged).await;
    assert!(
        tool_result(requests.last().unwrap()).contains("unknown field"),
        "{}",
        tool_result(requests.last().unwrap())
    );
    assert_eq!(host.board().await.len(), before + 1);

    let read = host
        .turn_all("shopper", &granted, "call tasks_read {}")
        .await;
    let result = tool_result(read.last().unwrap());
    assert!(result.contains("Comparer les aspirateurs"), "{result}");

    let mut edit = edit_of(&saved);
    edit["access"] = json!("read-only");
    let saved = host.save("shopper", &edit).await;
    let readonly = host.create("shopper").await;
    let requests = host.turn_all("shopper", &readonly, create).await;
    assert_eq!(board_tools(&support::offered(&requests[0])), ["tasks_read"]);
    assert_eq!(host.board().await.len(), before + 1);

    let mut edit = edit_of(&saved);
    edit["access"] = json!("full");
    set_group(&mut edit, "tasks", false, &[]);
    host.save("shopper", &edit).await;
    let requests = host.turn_all("shopper", &granted, create).await;
    assert!(!tool_result(requests.last().unwrap()).contains("\"created\""));
    assert_eq!(host.board().await.len(), before + 1);
    let revoked = host.create("shopper").await;
    let requests = host.turn_all("shopper", &revoked, create).await;
    assert!(board_tools(&support::offered(&requests[0])).is_empty());

    let budget = host.create("budget").await;
    let requests = host.turn_all("budget", &budget, create).await;
    assert!(board_tools(&support::offered(&requests[0])).is_empty());
    assert_eq!(host.board().await.len(), before + 1);
    host.personas.close().await;
}

// Given Shopper granted the reminders in Personas and a scripted model
// When the owner asks Shopper in a conversation to set a reminder in 4 hours, and the host's
//   clock reaches it
// Then the reminder names Shopper and that conversation (never from the model's arguments, which
//   cannot name another); at the deadline one firing appears for that conversation, and the
//   model is not called again; Budget, not granted, is never offered the tools
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persona_sets_a_reminder_tied_to_its_conversation() {
    let model = support::scripted_model().await;
    let host = Host::with_provider(model, None).await;
    let worker = tokio::spawn(host.engine.clone().run_reminders());
    let view = host.definition_of("shopper").await;
    let reminders = view["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["id"] == "reminders")
        .unwrap()
        .clone();
    assert_eq!(reminders["whole_allowed"], true);
    assert!(
        reminders["tools"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["granted"] == false && t["available"] == true)
    );
    let mut edit = edit_of(&view);
    set_group(&mut edit, "reminders", true, &[]);
    host.save("shopper", &edit).await;

    let id = host.create("shopper").await;
    let forged = r#"call reminder_create {"label": "x", "in_minutes": 5, "conversation": "other"}"#;
    let requests = host.turn_all("shopper", &id, forged).await;
    assert!(tool_result(requests.last().unwrap()).contains("unknown field"));
    let ask = r#"call reminder_create {"label": "Appeler le plombier", "in_minutes": 240}"#;
    let requests = host.turn_all("shopper", &id, ask).await;
    let offered = support::offered(&requests[0]);
    for tool in ["reminders_read", "reminder_create", "reminder_cancel"] {
        assert!(offered.iter().any(|name| name == tool), "{offered:?}");
    }
    let reminders = json_body(host.read("/api/v1/reminders").await).await["reminders"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(reminders.len(), 1, "{reminders:?}");
    assert_eq!(
        reminders[0]["created_by"],
        json!({"kind": "persona", "id": "shopper"})
    );
    assert_eq!(reminders[0]["conversation"], json!(id));
    assert_eq!(reminders[0]["label"], "Appeler le plombier");

    let calls = host.provider.received_requests().await.unwrap().len();
    host.clock.advance(Duration::from_secs(4 * 3600));
    let mut firings = Vec::new();
    for _ in 0..100 {
        firings = json_body(host.read("/api/v1/reminder-firings").await).await["firings"]
            .as_array()
            .unwrap()
            .clone();
        if !firings.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(firings.len(), 1);
    assert_eq!(firings[0]["conversation"], json!(id));
    assert_eq!(
        firings[0]["created_by"],
        json!({"kind": "persona", "id": "shopper"})
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        host.provider.received_requests().await.unwrap().len(),
        calls,
        "a firing calls no model"
    );

    let budget = host.create("budget").await;
    let requests = host.turn_all("budget", &budget, ask).await;
    assert!(
        !support::offered(&requests[0])
            .iter()
            .any(|name| name.starts_with("reminder"))
    );
    assert_eq!(
        json_body(host.read("/api/v1/reminders?state=all").await).await["reminders"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    worker.abort();
    host.personas.close().await;
}

/// The last tool result a request carries back, as JSON.
fn tool_json(request: &Value) -> Value {
    let message = request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|m| m["role"] == "tool")
        .expect("a tool result");
    let text = match &message["content"] {
        Value::String(text) => text.clone(),
        parts => parts
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| p["text"].as_str())
            .collect(),
    };
    serde_json::from_str(&text).unwrap_or_else(|_| panic!("not JSON: {text}"))
}

// Given the search server declared and Shopper granted its search tool, Budget then granted the
//   same tool (connected only after a restart), and a scripted model
// When the owner grants Bosco the introspection group, switches this conversation to
//   another model, and asks it who can search the web, with which tool and which model
// Then before the grant no introspection tool is offered; after it Bosco reads each
//   persona's grants and default model, this conversation's model apart from its default, and
//   the search server's exact tools with who may call them, Shopper connected and Budget waiting
//   for a restart; nothing is called on the server, no definition changes, no role text is
//   returned, and no other persona is offered the tools
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_bosco_introspects_who_can_search_with_what() {
    let mcp = fixture(&[support::SEARCH, support::SIBLING]).await;
    let model = support::scripted_model().await;
    let host = Host::with_provider(model, Some(support::declaration(&mcp))).await;
    host.personas
        .service(Persona::Shopper)
        .unwrap()
        .wait_for_mcp()
        .await;
    let ask = "call personas_list {}";

    let group = |view: &Value| {
        view["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["id"] == "introspection")
            .unwrap()
            .clone()
    };
    let shopper = host.definition_of("shopper").await;
    assert_eq!(group(&shopper)["whole_allowed"], false);
    let mut untick = edit_of(&host.definition_of("bosco").await);
    set_group(&mut untick, "introspection", false, &[]);
    host.save("bosco", &untick).await;
    let bosco = host.definition_of("bosco").await;
    let introspection = group(&bosco);
    assert_eq!(introspection["whole_allowed"], true);
    assert!(
        introspection["tools"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["granted"] == false && t["available"] == true),
        "{introspection}"
    );
    let before = host.create("bosco").await;
    let requests = host.turn_all("bosco", &before, ask).await;
    assert!(
        !support::offered(&requests[0])
            .iter()
            .any(|n| n == "personas_list")
    );

    let mut edit = edit_of(&bosco);
    set_group(&mut edit, "introspection", true, &[]);
    host.save("bosco", &edit).await;
    let budget = host.definition().await;
    host.save(
        "budget",
        &with_mcp(
            &budget,
            json!([{"server": "searxng", "tools": [support::SEARCH]}]),
        ),
    )
    .await;
    let revisions: Vec<Value> = futures_util::future::join_all(
        ["bosco", "budget", "ops", "shopper"].map(|p| host.definition_of(p)),
    )
    .await
    .iter()
    .map(|v| v["revision"].clone())
    .collect();

    let id = host.create("bosco").await;
    let switched = host
        .owner(
            "POST",
            &format!("/api/v1/personas/bosco/conversations/{id}/model"),
            &json!({"model": "mock/other-model"}),
        )
        .await;
    assert_eq!(switched.status(), StatusCode::OK);

    let requests = host.turn_all("bosco", &id, ask).await;
    let offered = support::offered(&requests[0]);
    for tool in ["personas_list", "models_list", "mcp_servers"] {
        assert!(offered.iter().any(|n| n == tool), "{offered:?}");
    }
    let personas = tool_json(requests.last().unwrap());
    let shopper = personas["personas"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "shopper")
        .unwrap()
        .clone();
    assert_eq!(
        shopper["grants"]["mcp"]["searxng"],
        json!([support::SEARCH])
    );
    assert_eq!(
        shopper["default_model"],
        json!({"model": "mock/mock-model", "source": "default_agent"})
    );
    let budget = personas["personas"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "budget")
        .unwrap()
        .clone();
    assert_eq!(budget["not_applied"], json!([]));
    let text = personas.to_string();
    assert!(
        !text.contains("raisonner sur les budgets") && !text.contains("role"),
        "{text}"
    );

    let models = tool_json(
        host.turn_all("bosco", &id, "call models_list {}")
            .await
            .last()
            .unwrap(),
    );
    assert_eq!(
        models["this_conversation"]["model"], "mock/other-model",
        "{models}"
    );
    let bosco_default = models["persona_defaults"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["persona"] == "bosco")
        .unwrap()["model"]
        .clone();
    assert_eq!(bosco_default, "mock/mock-model");
    let names: Vec<&str> = models["available"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"mock/other-model"), "{names:?}");
    assert!(!models.to_string().contains("http"), "{models}");

    let servers = tool_json(
        host.turn_all("bosco", &id, "call mcp_servers {}")
            .await
            .last()
            .unwrap(),
    );
    let searxng = &servers["servers"][0];
    assert_eq!(
        (
            searxng["id"].as_str(),
            searxng["declared"].as_bool(),
            searxng["reachable"].as_bool()
        ),
        (Some("searxng"), Some(true), Some(true)),
        "{servers}"
    );
    let search = searxng["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == support::SEARCH)
        .unwrap();
    assert_eq!(search["call_as"], support::SEARCH_WIRE);
    // Budget's grant is in effect since it was saved.
    assert_eq!(search["usable_by"], json!(["budget", "shopper"]));
    let sibling = searxng["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == support::SIBLING)
        .unwrap();
    assert_eq!(sibling["usable_by"], json!([]));
    let connection = |persona: &str| {
        searxng["grants"]
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["persona"] == persona)
            .unwrap()["connection"]
            .clone()
    };
    assert_eq!(connection("shopper"), "ready");
    assert_eq!(connection("budget"), "ready");
    assert!(!servers.to_string().contains("http"), "{servers}");

    assert!(
        support::calls(&mcp).await.is_empty(),
        "discovery called a tool"
    );
    let after: Vec<Value> = futures_util::future::join_all(
        ["bosco", "budget", "ops", "shopper"].map(|p| host.definition_of(p)),
    )
    .await
    .iter()
    .map(|v| v["revision"].clone())
    .collect();
    assert_eq!(after, revisions);
    for persona in ["budget", "shopper", "ops"] {
        let other = host.create(persona).await;
        let requests = host.turn_all(persona, &other, ask).await;
        assert!(
            !support::offered(&requests[0])
                .iter()
                .any(|n| n.ends_with("_list") || n == "mcp_servers"),
            "{persona}"
        );
    }
    host.personas.close().await;
}

impl Host {
    /// Bosco's `mcp_servers` answer about `searxng`, read in conversation `id`.
    async fn searxng(&self, id: &str) -> Value {
        let requests = self.turn_all("bosco", id, "call mcp_servers {}").await;
        let servers = tool_json(requests.last().unwrap());
        servers["servers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["id"] == "searxng")
            .unwrap()
            .clone()
    }

    async fn ready(&self) {
        for persona in [Persona::Budget, Persona::Shopper] {
            self.personas.service(persona).unwrap().wait_for_mcp().await;
        }
    }
}

fn usable_by(server: &Value, tool: &str) -> Value {
    server["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == tool)
        .map_or(Value::Null, |t| t["usable_by"].clone())
}

fn grant_of(server: &Value, persona: &str) -> Value {
    server["grants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["persona"] == persona)
        .cloned()
        .unwrap_or(Value::Null)
}

// Given the search server with two tools, Bosco granted introspection, Shopper granted
//   search alone
// When Budget is granted search and Shopper the whole server (both waiting for a restart), the
//   host restarts, and Budget's grant is then removed
// Then before the restart only Shopper can call search and nobody the sibling, while both grants
//   are shown with their connection; after it Budget can call search and Shopper the sibling
//   too; Budget's removal takes effect at once although its service is still connected
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn who_can_call_follows_the_running_services() {
    let mcp = fixture(&[support::SEARCH, support::SIBLING]).await;
    let model = support::scripted_model().await;
    let host = Host::with_provider(model, Some(support::declaration(&mcp))).await;
    host.ready().await;
    let mut edit = edit_of(&host.definition_of("bosco").await);
    set_group(&mut edit, "introspection", true, &[]);
    host.save("bosco", &edit).await;
    let budget = host.definition().await;
    host.save(
        "budget",
        &with_mcp(
            &budget,
            json!([{"server": "searxng", "tools": [support::SEARCH]}]),
        ),
    )
    .await;
    let shopper = host.definition_of("shopper").await;
    host.save(
        "shopper",
        &with_mcp(
            &shopper,
            json!([{"server": "searxng", "whole": true, "tools": []}]),
        ),
    )
    .await;

    let id = host.create("bosco").await;
    let server = host.searxng(&id).await;
    assert_eq!(
        usable_by(&server, support::SEARCH),
        json!(["budget", "shopper"]),
        "{server}"
    );
    assert_eq!(
        usable_by(&server, support::SIBLING),
        json!(["shopper"]),
        "{server}"
    );
    assert_eq!(grant_of(&server, "budget")["connection"], "ready");
    let shopper = grant_of(&server, "shopper");
    assert_eq!(
        (shopper["tools"].as_str(), shopper["connection"].as_str()),
        (Some("all"), Some("ready"))
    );

    let budget = host.definition().await;
    host.save("budget", &with_mcp(&budget, json!([]))).await;
    let server = host.searxng(&id).await;
    assert_eq!(
        usable_by(&server, support::SEARCH),
        json!(["shopper"]),
        "{server}"
    );
    assert_eq!(grant_of(&server, "budget"), Value::Null);
    assert!(support::calls(&mcp).await.is_empty());
    host.personas.close().await;
}

// Given Budget's definition file with other header fields and a body
// When the owner reads it, turns automatic tasks on and off
// Then the view carries the switch (off) and its note; the save reports the field applied to
//   new conversations at once; the file gains auto_tasks: true keeping every other byte of the
//   header and body, the next view shows it on; turning it off removes the line and restores
//   the original bytes; an absent field keeps it on; a refused change writes nothing
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owner_switches_automatic_tasks_on_and_off() {
    let provider = support::scripted_model().await;
    let host = Host::with_definitions(provider, None, &[("budget.md", BUDGET_AUTO)]).await;
    let file = definition_file(&host.dirs.personas_dir, Persona::Budget);
    let baseline = std::fs::read(&file).unwrap();
    let view = host.definition().await;
    assert_eq!(view["auto_tasks"], false, "{view}");
    let note = view["auto_tasks_note"]
        .as_str()
        .expect("the switch's note")
        .to_owned();
    assert!(
        note.contains("owner or Bosco")
            && note.contains("unattended model turn")
            && note.contains("charges")
            && note.contains("workflow")
            && note.contains("asked for an automatic start"),
        "{note}"
    );
    assert_eq!(view["pending_restart"], json!([]));

    let mut edit = edit_of(&view);
    edit["auto_tasks"] = json!(true);

    let saved = host.save("budget", &edit).await;
    assert_eq!(saved["auto_tasks"], true, "{saved}");
    assert_eq!(saved["auto_tasks_note"], note);
    assert_eq!(saved["pending_restart"], json!([]));
    assert_eq!(
        saved["applied"],
        json!({"next_message": ["auto_tasks"]}),
        "{saved}"
    );
    let on = String::from_utf8(baseline.clone())
        .unwrap()
        .replace("\n---\n", "\nauto_tasks: true\n---\n");
    assert_ne!(on.as_bytes(), baseline.as_slice());
    assert_eq!(std::fs::read(&file).unwrap(), on.as_bytes());
    let reread = host.definition().await;
    assert_eq!(reread["auto_tasks"], true, "{reread}");
    assert_eq!(reread["pending_restart"], json!([]));

    let mut off = edit_of(&reread);
    off["auto_tasks"] = json!(false);
    let saved = host.save("budget", &off).await;
    assert_eq!(saved["auto_tasks"], false, "{saved}");
    assert_eq!(saved["pending_restart"], json!([]));
    assert_eq!(
        saved["applied"],
        json!({"next_message": ["auto_tasks"]}),
        "{saved}"
    );
    assert_eq!(std::fs::read(&file).unwrap(), baseline);
    assert_eq!(host.definition().await["auto_tasks"], false);

    let mut again = edit_of(&host.definition().await);
    again["auto_tasks"] = json!(true);
    host.save("budget", &again).await;
    let mut unrelated = edit_of(&host.definition().await);
    unrelated["description"] = json!("Budgets du mois");
    let saved = host.save("budget", &unrelated).await;
    assert_eq!(saved["auto_tasks"], true, "{saved}");
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(
        text.contains("auto_tasks: true") && text.contains("description: Budgets du mois\n"),
        "{text}"
    );
    host.personas.close().await;
}

// Given Budget's definition file with other header fields and no automatic-task limits
// When the owner reads it, sets one limit then both, clears them, makes an unrelated edit and
//   sends values outside 1 to 100
// Then the view reports null for inherited limits and the saved numbers, the file gains and
//   loses only the set lines keeping every other field, invalid values are refused naming their
//   field without touching the file, and an unrelated edit keeps the limits
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owner_sets_and_clears_per_persona_automatic_task_limits() {
    let provider = support::scripted_model().await;
    let host = Host::with_definitions(provider, None, &[("budget.md", BUDGET_AUTO)]).await;
    let file = definition_file(&host.dirs.personas_dir, Persona::Budget);
    let baseline = std::fs::read(&file).unwrap();
    let view = host.definition().await;
    assert_eq!(view["auto_tasks_concurrent"], Value::Null, "{view}");
    assert_eq!(view["auto_tasks_per_hour"], Value::Null, "{view}");
    assert_eq!(std::fs::read(&file).unwrap(), baseline);

    let mut concurrent = edit_of(&view);
    concurrent["auto_tasks_concurrent"] = json!(2);
    let saved = host.save("budget", &concurrent).await;
    assert_eq!(saved["auto_tasks_concurrent"], json!(2), "{saved}");
    assert_eq!(saved["auto_tasks_per_hour"], Value::Null, "{saved}");
    assert_eq!(
        saved["applied"],
        json!({"next_message": ["auto_tasks_concurrent"]}),
        "{saved}"
    );
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(
        text.contains("auto_tasks_concurrent: 2\n") && !text.contains("auto_tasks_per_hour"),
        "{text}"
    );

    let mut both = edit_of(&saved);
    both["auto_tasks_per_hour"] = json!(3);
    let saved = host.save("budget", &both).await;
    assert_eq!(saved["auto_tasks_concurrent"], json!(2), "{saved}");
    assert_eq!(saved["auto_tasks_per_hour"], json!(3), "{saved}");
    assert_eq!(
        saved["applied"],
        json!({"next_message": ["auto_tasks_per_hour"]}),
        "{saved}"
    );
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(
        text.contains("auto_tasks_concurrent: 2\nauto_tasks_per_hour: 3\n"),
        "{text}"
    );

    let mut clear = edit_of(&saved);
    clear["auto_tasks_concurrent"] = Value::Null;
    clear["auto_tasks_per_hour"] = Value::Null;
    let saved = host.save("budget", &clear).await;
    assert_eq!(saved["auto_tasks_concurrent"], Value::Null, "{saved}");
    assert_eq!(saved["auto_tasks_per_hour"], Value::Null, "{saved}");
    assert_eq!(
        saved["applied"],
        json!({"next_message": ["auto_tasks_concurrent", "auto_tasks_per_hour"]}),
        "{saved}"
    );
    assert_eq!(std::fs::read(&file).unwrap(), baseline);

    let mut set = edit_of(&saved);
    set["auto_tasks_concurrent"] = json!(100);
    set["auto_tasks_per_hour"] = json!(1);
    let saved = host.save("budget", &set).await;
    assert_eq!(saved["auto_tasks_concurrent"], json!(100), "{saved}");
    assert_eq!(saved["auto_tasks_per_hour"], json!(1), "{saved}");

    let prior_revision = saved["revision"].clone();
    let mut unrelated = edit_of(&saved);
    unrelated["description"] = json!("Budgets du mois");
    let saved = host.save("budget", &unrelated).await;
    assert_eq!(saved["auto_tasks_concurrent"], json!(100), "{saved}");
    assert_eq!(saved["auto_tasks_per_hour"], json!(1), "{saved}");
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(
        text.contains("auto_tasks_concurrent: 100\nauto_tasks_per_hour: 1\n")
            && text.contains("description: Budgets du mois\n"),
        "{text}"
    );

    let before = std::fs::read(&file).unwrap();
    let mut stale = edit_of(&saved);
    stale["revision"] = prior_revision;
    stale["auto_tasks_concurrent"] = json!(7);
    let response = host.owner("PUT", BUDGET, &stale).await;
    let status = response.status();
    let body = json_body(response).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "definition_changed", "{body}");
    assert_eq!(std::fs::read(&file).unwrap(), before);
    for field in ["auto_tasks_concurrent", "auto_tasks_per_hour"] {
        for value in [json!(0), json!(101), json!(-1)] {
            let mut invalid = edit_of(&host.definition().await);
            invalid[field] = value.clone();
            let response = host.owner("PUT", BUDGET, &invalid).await;
            let status = response.status();
            let body = json_body(response).await;
            assert_eq!(
                status,
                StatusCode::UNPROCESSABLE_ENTITY,
                "{field}={value}: {body}"
            );
            assert_eq!(
                body["code"], "definition_invalid",
                "{field}={value}: {body}"
            );
            assert_eq!(
                body["errors"][0]["path"],
                json!(format!("/{field}")),
                "{field}={value}: {body}"
            );
            assert_eq!(std::fs::read(&file).unwrap(), before, "{field}={value}");
        }
        for value in [json!(1.5), json!("2"), json!(false)] {
            let mut invalid = edit_of(&host.definition().await);
            invalid[field] = value.clone();
            let response = host.owner("PUT", BUDGET, &invalid).await;
            let status = response.status();
            let body = json_body(response).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{field}={value}: {body}");
            assert_eq!(std::fs::read(&file).unwrap(), before, "{field}={value}");
        }
    }
    host.personas.close().await;
}

// Given Budget's definition file overwritten with an invalid automatic-task limit
// When the owner reads its definition
// Then the read is refused as unreadable naming the field and the running definition stays
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_definition_file_with_an_invalid_automatic_task_limit_is_unreadable() {
    let provider = support::scripted_model().await;
    let host = Host::with_definitions(provider, None, &[("budget.md", BUDGET_AUTO)]).await;
    let file = definition_file(&host.dirs.personas_dir, Persona::Budget);
    for line in [
        "auto_tasks_concurrent: 0\n",
        "auto_tasks_per_hour: 101\n",
        "auto_tasks_concurrent: \"2\"\n",
    ] {
        let text = BUDGET_AUTO.replace("\n---\n", &format!("\n{line}---\n"));
        std::fs::write(&file, &text).unwrap();
        let response = host.read(BUDGET).await;
        assert_eq!(response.status(), StatusCode::CONFLICT, "{line}");
        let body = json_body(response).await;
        assert_eq!(body["code"], "definition_unreadable", "{body}");
        assert!(
            body["errors"][0]["message"]
                .as_str()
                .unwrap_or("")
                .contains("1 to 100"),
            "{body}"
        );
    }
    host.personas.close().await;
}

const LIBRARIAN: &str = "---\ndescription: Keeps the household's reading notes\ntools:\n  read: true\n  grep: true\n  glob: true\n  tasks_read: true\n---\nYou are the librarian: file and find the owner's reading notes. LIBRARIAN-CONTRACT\n";

fn granted_names(view: &Value) -> Vec<String> {
    view["tools"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|g| g["tools"].as_array().unwrap().iter())
        .filter(|t| t["granted"] == true)
        .map(|t| t["name"].as_str().unwrap().to_owned())
        .collect()
}

// Given an owner-authored bibliothecaire.md (`librarian` itself is a name WithNav maps to its
//   vigie agent, refused by the creation seam below) beside the four built-in definitions
// When the host starts, the owner reads and edits it, talks to it, gives it a task,
//   Bosco lists the personas, and the host restarts
// Then the librarian is served with its own isolated service: listed, editable, offered exactly
//   its grants (no Bosco tool), with its own conversations and tasks, read by the
//   Bosco's introspection; Budget is untouched; everything survives the restart
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_owner_authored_persona_runs_beside_the_built_in_ones() {
    let model = support::scripted_model().await;
    let host = Host::with_definitions(model, None, &[("bibliothecaire.md", LIBRARIAN)]).await;
    let listed = json_body(host.read("/api/v1/personas").await).await;
    assert_eq!(
        listed,
        json!({"personas": [{"id": "bosco"}, {"id": "budget"}, {"id": "ops"}, {"id": "shopper"}, {"id": "bibliothecaire"}]})
    );
    let view = host.definition_of("bibliothecaire").await;
    assert_eq!(view["description"], "Keeps the household's reading notes");
    assert_eq!(
        view["root"]["running"],
        json!(host.dirs.persona_roots.join("bibliothecaire"))
    );
    let mut names = granted_names(&view);
    names.sort();
    assert_eq!(names, ["glob", "grep", "read", "tasks_read"]);
    for group in ["workflows", "introspection"] {
        let g = view["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["id"] == group)
            .unwrap();
        assert_eq!(g["whole_allowed"], false, "{group}");
        assert!(
            g["tools"]
                .as_array()
                .unwrap()
                .iter()
                .all(|t| t["available"] == false),
            "{group}"
        );
    }

    let id = host.create("bibliothecaire").await;
    let requests = host.turn_all("bibliothecaire", &id, "Bonjour").await;
    let (system, mut tools, _) = request_parts(&requests[0]);
    tools.sort();
    assert!(system.contains("LIBRARIAN-CONTRACT"), "{system}");
    assert_eq!(tools, ["glob", "grep", "read", "tasks_read"]);
    let summary = json_body(
        host.read(&format!(
            "/api/v1/personas/bibliothecaire/conversations/{id}"
        ))
        .await,
    )
    .await;
    assert_eq!(summary["agent"], "bibliothecaire");
    assert_eq!(
        summary["workspace"],
        json!(host.dirs.persona_roots.join("bibliothecaire"))
    );
    // Its conversation is its own: Budget's route does not know it.
    let other = host
        .read(&format!("/api/v1/personas/budget/conversations/{id}"))
        .await;
    assert_eq!(other.status(), StatusCode::NOT_FOUND);
    let budget = host.create("budget").await;
    let (budget_system, _, _) =
        request_parts(&host.turn_all("budget", &budget, "Bonjour").await[0]);
    assert!(!budget_system.contains("LIBRARIAN-CONTRACT"));

    let task = host
        .owner(
            "POST",
            "/api/v1/tasks",
            &json!({"title": "Classer les notes", "category": "lecture", "assignee": "persona:bibliothecaire"}),
        )
        .await;
    assert_eq!(task.status(), StatusCode::CREATED);
    assert_eq!(
        json_body(task).await["assignee"],
        json!({"kind": "persona", "id": "bibliothecaire"})
    );
    let unknown = host
        .owner(
            "POST",
            "/api/v1/tasks",
            &json!({"title": "x", "category": "c", "assignee": "persona:archivist"}),
        )
        .await;
    assert_eq!(unknown.status(), StatusCode::UNPROCESSABLE_ENTITY);

    let mut edit = edit_of(&view);
    edit["role"] = json!("You are the librarian, edited. LIBRARIAN-EDITED");
    host.save("bibliothecaire", &edit).await;
    let id2 = host.create("bibliothecaire").await;
    let (system, _, _) = request_parts(&host.turn_all("bibliothecaire", &id2, "Bonjour").await[0]);
    assert!(system.contains("LIBRARIAN-EDITED"), "{system}");

    let mut bosco = edit_of(&host.definition_of("bosco").await);
    set_group(&mut bosco, "introspection", true, &[]);
    host.save("bosco", &bosco).await;
    let c = host.create("bosco").await;
    let personas = tool_json(
        host.turn_all("bosco", &c, "call personas_list {}")
            .await
            .last()
            .unwrap(),
    );
    let librarian = personas["personas"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "bibliothecaire")
        .unwrap()
        .clone();
    assert_eq!(librarian["running"], true);
    let mut native: Vec<String> =
        serde_json::from_value(librarian["grants"]["native"].clone()).unwrap();
    native.sort();
    assert_eq!(native, ["glob", "grep", "read", "tasks_read"]);

    let host = host.restart().await;
    let listed = json_body(host.read("/api/v1/personas").await).await;
    assert_eq!(listed["personas"].as_array().unwrap().len(), 5);
    let conversations = json_body(
        host.read("/api/v1/personas/bibliothecaire/conversations")
            .await,
    )
    .await;
    assert_eq!(conversations["sessions"].as_array().unwrap().len(), 2);
    assert_eq!(
        host.definition_of("bibliothecaire").await["role"],
        "You are the librarian, edited. LIBRARIAN-EDITED"
    );
    let id3 = host.create("bibliothecaire").await;
    let (system, _, _) = request_parts(&host.turn_all("bibliothecaire", &id3, "Bonjour").await[0]);
    assert!(system.contains("LIBRARIAN-EDITED"));
    assert!(dirs_have_history(&host.dirs, "bibliothecaire"));
    host.personas.close().await;
}

fn dirs_have_history(dirs: &BoscoDirs, id: &str) -> bool {
    dirs.data_dir.join(format!("personas/{id}.db")).is_file()
}

// Given Budget granted an MCP server whole
// When Bosco proposes exact tools of it without saying `whole`, and the owner accepts
// Then Budget holds the tools the proposal showed, not the whole server
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_proposed_list_of_mcp_tools_replaces_a_whole_grant() {
    let mcp = fixture(&[support::SEARCH, support::SIBLING]).await;
    let model = support::scripted_model().await;
    let host = Host::with_provider(model, Some(support::declaration(&mcp))).await;
    host.grant_introspection().await;
    let view = host.definition_of("budget").await;
    let whole = json!([{"server": "searxng", "whole": true, "tools": []}]);
    host.save("budget", &with_mcp(&view, whole)).await;

    let conversation = host.create("bosco").await;
    let id = host
        .propose(
            &conversation,
            r#"call persona_propose {"persona": "budget", "mcp": [{"server": "searxng", "tools": ["searxng_web_search"]}]}"#,
        )
        .await;
    let proposal = host.proposal(&id).await;
    assert_eq!(line(&proposal, "MCP searxng"), "searxng_web_search");
    let accepted = host.answer(&id, &proposal["shown"], "accept").await;
    assert_eq!(accepted.status(), StatusCode::NO_CONTENT);

    let server = host.definition_of("budget").await["mcp"]["servers"][0].clone();
    assert_eq!(
        (&server["whole"], &server["granted"]),
        (&json!(false), &json!(["searxng_web_search"])),
        "{server}"
    );
    host.personas.close().await;
}

// Given Bosco granted introspection
// When it proposes a new persona and a change to one, and Bosco restarts
// Then both wait, nothing is written; the owner alone accepts, each once, on the version shown
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_bosco_proposes_personas_and_only_the_owner_accepts_them() {
    let mcp = fixture(&[support::SEARCH, support::SIBLING]).await;
    let model = support::scripted_model().await;
    let host = Host::with_provider(model, Some(support::declaration(&mcp))).await;
    host.grant_introspection().await;
    let mut budget = edit_of(&host.definition().await);
    set_group(&mut budget, "tasks", false, &["tasks_read"]);
    host.save("budget", &budget).await;
    let budget_file = definition_file(&host.dirs.personas_dir, Persona::Budget);
    let budget_bytes = std::fs::read(&budget_file).unwrap();
    let tasks_before = host.board().await.len();

    let id = host.create("bosco").await;
    let skill = host
        .turn_all("bosco", &id, "call skill persona-authoring")
        .await;
    let loaded = tool_result(skill.last().unwrap());
    assert!(
        loaded.contains("persona_propose") && loaded.contains("bibliothecaire"),
        "{loaded}"
    );

    let reserved = host
        .turn_all(
            "bosco",
            &id,
            r#"call persona_propose {"persona": "librarian", "create": true, "description": "x", "role": "y"}"#,
        )
        .await;
    assert!(tool_result(reserved.last().unwrap()).contains("vigie"));
    assert_eq!(host.proposals().await, Vec::<Value>::new());

    let create = r#"call persona_propose {"persona": "bibliothecaire", "create": true, "description": "Keeps reading notes", "role": "File and find the owner's reading notes.", "add_tools": ["read", "grep"], "mcp": [{"server": "searxng", "tools": ["searxng_web_search"]}]}"#;
    let create = host.propose(&id, create).await;
    let change = r#"call persona_propose {"persona": "budget", "description": "Household budget", "role_replace": {"old": "éléments fournis", "new": "chiffres du propriétaire"}, "remove_tools": ["write"]}"#;
    let change = host.propose(&id, change).await;
    // Nothing changed yet: no file, no persona, no task, Budget's bytes as they were.
    assert_eq!(std::fs::read(&budget_file).unwrap(), budget_bytes);
    assert!(!host.dirs.personas_dir.join("bibliothecaire.md").exists());
    assert_eq!(host.personas_listed().await, 4);

    let host = host.restart().await;
    let waiting = host.proposals().await;
    assert_eq!(
        waiting.iter().map(|p| &p["id"]).collect::<Vec<_>>(),
        [&create, &change]
    );
    assert_eq!(waiting[0]["conversation"], id.as_str());
    let new = host.proposal(&create).await;
    assert_eq!(
        (new["state"].as_str(), new["choices"][0]["label"].as_str()),
        (Some("open"), Some("Créer ce persona")),
        "{new}"
    );
    assert_eq!(new["blocked"], Value::Null);
    assert_eq!(
        new["text"]["markdown"],
        "File and find the owner's reading notes."
    );
    for (label, value) in [
        ("Modèle", "le modèle par défaut"),
        ("Accès", "complet"),
        ("Outils ajoutés", "read, grep"),
        ("MCP searxng", "searxng_web_search"),
        ("S’applique", "aussitôt"),
    ] {
        assert_eq!(line(&new, label), value, "{new}");
    }
    let edit = host.proposal(&change).await;
    assert_eq!(edit["choices"][0]["label"], "Enregistrer");
    assert_eq!(edit["text"], Value::Null);
    assert_eq!(line(&edit, "Outils retirés"), "write");
    assert_eq!(
        line(&edit, "Rôle, passage remplacé"),
        "« éléments fournis » → « chiffres du propriétaire »"
    );

    // Only the owner answers, on the version he was shown.
    let other = host.answer(&change, &new["shown"], "accept").await;
    assert_eq!(other.status(), StatusCode::CONFLICT);
    assert_eq!(json_body(other).await["code"], "proposal_changed");
    assert_eq!(std::fs::read(&budget_file).unwrap(), budget_bytes);

    let accepted = host.answer(&change, &edit["shown"], "accept").await;
    assert_eq!(accepted.status(), StatusCode::NO_CONTENT);
    let text = std::fs::read_to_string(&budget_file).unwrap();
    assert!(
        text.contains("Household budget")
            && text.contains("chiffres du propriétaire")
            && text.contains("tasks_read: true")
            && !text.contains("write: true"),
        "{text}"
    );
    let again = host.answer(&change, &edit["shown"], "accept").await;
    assert_eq!(again.status(), StatusCode::CONFLICT);
    let settled = host.proposal(&change).await;
    assert_eq!(
        (settled["state"].as_str(), &settled["blocked"]),
        (Some("accepted"), &Value::Null)
    );

    // Two devices press at once: applied once.
    let (one, two) = tokio::join!(
        host.answer(&create, &new["shown"], "accept"),
        host.answer(&create, &new["shown"], "accept")
    );
    let mut statuses = [one.status(), two.status()];
    statuses.sort();
    assert_eq!(statuses, [StatusCode::NO_CONTENT, StatusCode::CONFLICT]);
    assert!(host.proposals().await.is_empty());
    assert_eq!(host.personas_listed().await, 5);
    let view = host.definition_of("bibliothecaire").await;
    assert_eq!(view["description"], "Keeps reading notes");
    let mut names = granted_names(&view);
    names.sort();
    assert_eq!(names, ["grep", "read"]);
    assert_eq!(
        view["mcp"]["servers"][0]["granted"],
        json!([support::SEARCH])
    );
    assert_eq!(host.board().await.len(), tasks_before);
    host.personas.close().await;
}

// Given a new persona proposed and not accepted yet
// When the owner asks to change it, its id included
// Then one proposal waits, holding all he asked, and accepting it makes that persona alone
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_correction_takes_the_place_of_the_proposal_it_corrects() {
    let model = support::scripted_model().await;
    let host = Host::with_provider(model, None).await;
    host.grant_introspection().await;
    let id = host.create("bosco").await;
    let first = host
        .propose(&id, r#"call persona_propose {"persona": "bibliothecaire", "create": true, "description": "Keeps reading notes", "role": "File the notes."}"#)
        .await;
    let corrected = format!(
        r#"call persona_propose {{"persona": "biblio", "create": true, "description": "Keeps reading notes", "role": "File the notes.", "add_tools": ["read"], "replaces": "{first}"}}"#
    );
    let second = host.propose(&id, &corrected).await;
    let waiting = host.proposals().await;
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    assert_eq!(waiting[0]["id"], second.as_str());
    assert_eq!(host.proposal(&first).await["state"], "replaced");
    let shown = host.proposal(&second).await;
    assert_eq!(line(&shown, "Description"), "Keeps reading notes");
    assert_eq!(line(&shown, "Outils ajoutés"), "read");
    let accepted = host.answer(&second, &shown["shown"], "accept").await;
    assert_eq!(accepted.status(), StatusCode::NO_CONTENT);
    assert!(host.dirs.personas_dir.join("biblio.md").is_file());
    assert!(!host.dirs.personas_dir.join("bibliothecaire.md").exists());
    assert_eq!(granted_names(&host.definition_of("biblio").await), ["read"]);
    host.personas.close().await;
}

// Given proposals waiting
// When the same persona is proposed again, its file is changed elsewhere, or the owner refuses
// Then the newer one replaces the older, the outdated one cannot be accepted and says why, and a
//   refusal writes nothing
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_proposal_is_replaced_outdated_or_refused_without_a_write() {
    let model = support::scripted_model().await;
    let host = Host::with_provider(model, None).await;
    host.grant_introspection().await;
    let id = host.create("bosco").await;
    let call = |description: &str| {
        format!(
            r#"call persona_propose {{"persona": "budget", "description": "{description}", "only_model": false}}"#
        )
    };
    let first = host.propose(&id, &call("Household")).await;
    let second = host.propose(&id, &call("Household budget")).await;
    assert_eq!(host.proposal(&first).await["state"], "replaced");
    assert_eq!(host.proposals().await.len(), 1);
    let shown = host.proposal(&second).await;
    assert_eq!(
        line(&shown, "N’utiliser que ce modèle"),
        "désactivé : d’autres modèles liront ce qu’il lit"
    );

    let mut elsewhere = edit_of(&host.definition().await);
    elsewhere["description"] = json!("Changed from Personas");
    host.save("budget", &elsewhere).await;
    let budget_file = definition_file(&host.dirs.personas_dir, Persona::Budget);
    let bytes = std::fs::read(&budget_file).unwrap();
    let stale = host.answer(&second, &shown["shown"], "accept").await;
    assert_eq!(json_body(stale).await["code"], "proposal_changed");
    let outdated = host.proposal(&second).await;
    assert!(
        outdated["blocked"].as_str().unwrap().contains("a changé"),
        "{outdated}"
    );
    let refused = host.answer(&second, &outdated["shown"], "accept").await;
    assert_eq!(refused.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(json_body(refused).await["code"], "proposal_invalid");
    let dismissed = host.answer(&second, &outdated["shown"], "refuse").await;
    assert_eq!(dismissed.status(), StatusCode::NO_CONTENT);
    assert_eq!(host.proposal(&second).await["state"], "refused");
    assert!(host.proposals().await.is_empty());
    assert_eq!(std::fs::read(&budget_file).unwrap(), bytes);
    host.personas.close().await;
}

// Given Bosco granted introspection
// When it proposes a new persona with an unknown model, then with a valid chat model, and the
//   owner accepts the proposal and the host restarts
// Then the unknown model is refused naming the model, nothing is written and the conversation
//   goes on; the valid proposal is applied, and after the restart the new persona's
//   conversation runs on that model
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_proposed_persona_keeps_an_explicit_model() {
    let model = support::scripted_model().await;
    let host = Host::with_provider(model, None).await;
    host.grant_introspection().await;
    let id = host.create("bosco").await;
    let call = |model: &str| {
        format!(
            r#"call persona_propose {{"access": "full", "add_tools": ["read", "grep"], "create": true, "description": "Classe les notes de lecture", "model": "{model}", "persona": "bibliothecaire", "role": "Tu classes les notes de lecture et cites tes sources."}}"#
        )
    };
    let refused = host.turn_all("bosco", &id, &call("mock/nope")).await;
    let refused = tool_result(refused.last().unwrap());
    assert!(refused.contains("model:"), "{refused}");
    assert!(!host.dirs.personas_dir.join("bibliothecaire.md").exists());
    assert!(!host.dirs.persona_roots.join("bibliothecaire").exists());

    let proposed = host.propose(&id, &call("mock/other-model")).await;
    let shown = host.proposal(&proposed).await;
    assert_eq!(line(&shown, "Modèle"), "mock/other-model", "{shown}");
    assert!(!host.dirs.personas_dir.join("bibliothecaire.md").exists());
    assert!(!host.dirs.persona_roots.join("bibliothecaire").exists());
    let accepted = host.answer(&proposed, &shown["shown"], "accept").await;
    assert_eq!(accepted.status(), StatusCode::NO_CONTENT);

    let host = host.restart().await;
    assert_eq!(
        host.definition_of("bibliothecaire").await["model"]["configured"],
        "mock/other-model"
    );
    let conversation = host.create("bibliothecaire").await;
    let requests = host
        .turn_all("bibliothecaire", &conversation, "Bonjour")
        .await;
    let (system, _, used) = request_parts(&requests[0]);
    assert_eq!(used, "other-model");
    assert!(
        system.contains("Tu classes les notes de lecture"),
        "{system}"
    );
    host.personas.close().await;
}

/// Fake credentials a child test process starts with: a command must never see them.
const SENTINEL_TOKEN: &str = "sentinel-token-never-shown-0001";
const SENTINEL_KEY: &str = "sentinel-key-never-shown-0002";
/// Set in the child process this file's credential test starts.
const CREDENTIAL_CHILD: &str = "BOSCO_TEST_CREDENTIAL_CHILD";

impl Host {
    /// Grants Budget the shell, fetch and skill from Personas.
    async fn grant_outside(&self) -> Value {
        let mut edit = edit_of(&self.definition().await);
        set_group(&mut edit, "shell", false, &["bash"]);
        set_group(&mut edit, "web", false, &["fetch"]);
        set_group(&mut edit, "agentic", false, &["skill"]);
        self.save("budget", &edit).await
    }
}

fn outside(request: &Value) -> Vec<String> {
    let mut names: Vec<String> = support::offered(request)
        .into_iter()
        .filter(|n| n == "bash" || n == "fetch")
        .collect();
    names.sort();
    names
}

/// The kinds of the events of `persona`'s conversation `id`.
async fn kinds(host: &Host, persona: &str, id: &str) -> Vec<String> {
    host.until_turn_end(persona, id, 0)
        .await
        .iter()
        .filter_map(|e| e["kind"].as_str().map(str::to_owned))
        .collect()
}

// Given Budget as installed, a scripted model, no Instinct layer and a local page
// When the owner grants Budget bash, fetch and skill in Personas and asks in a new conversation
//   for a Python computation and a fetch, answering the questions the permission flow raises once;
//   answers Always on a question; rejects one; then revokes bash
// Then before the grant neither tool is offered; after it the conversation is offered bash,
//   fetch and the python skill alone; Python runs in the shell and its output comes back; the
//   page is fetched; Always is refused and the rejected or revoked command never runs; Shopper
//   is offered neither tool
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_granted_shell_runs_python_and_fetch_reads_a_page() {
    let page = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_raw("FIXTURE-PAGE ok", "text/plain"))
        .mount(&page)
        .await;
    let model = support::scripted_model().await;
    let host = Host::with_provider(model, None).await;
    let id = host.create("budget").await;
    let requests = host.turn_all("budget", &id, "Bonjour").await;
    assert!(outside(&requests[0]).is_empty());

    let saved = host.grant_outside().await;
    assert_eq!(saved["applied"]["next_message"], json!(["tools"]));
    let root = host.dirs.persona_roots.join("budget");

    let id = host.create("budget").await;
    let skills = json_body(
        host.read(&format!(
            "/api/v1/personas/budget/conversations/{id}/skills"
        ))
        .await,
    )
    .await;
    let names: Vec<&str> = skills["skills"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["python", "remote-machine"], "{skills}");
    let requests = host
        .turn_all("budget", &id, "call bash python3 -c 'print(6*7)'")
        .await;
    assert_eq!(outside(&requests[0]), ["bash", "fetch"]);
    let result = tool_result(requests.last().unwrap());
    assert!(result.contains("42"), "{result}");

    let fetch = format!(r#"call fetch {{"url": "{}/notes.txt"}}"#, page.uri());
    let requests = host.turn_all("budget", &id, &fetch).await;
    assert!(tool_result(requests.last().unwrap()).contains("FIXTURE-PAGE ok"));
    assert_eq!(page.received_requests().await.unwrap().len(), 1);

    // Always is refused (a question answered here allows one call); a rejected command never runs.
    let marker = root.join("ran.txt");
    let touch = format!("call bash touch {}", marker.display());
    let found = host.personas.roster().persona("budget").cloned().unwrap();
    let service = host.personas.service(&found).unwrap();
    let cursor = service
        .session_summary(id.parse().unwrap())
        .await
        .unwrap()
        .current_seq;
    let sent = host
        .owner(
            "POST",
            &format!("/api/v1/personas/budget/conversations/{id}/messages"),
            &json!({"content": [{"type": "text", "text": touch}]}),
        )
        .await;
    assert_eq!(sent.status(), StatusCode::OK);
    let events = host.until_turn_end("budget", &id, cursor).await;
    let asked = events
        .iter()
        .rev()
        .find(|e| e["kind"] == "permission.requested")
        .map(|e| e["payload"].clone())
        .expect("without an Instinct layer the flow asks the owner");
    let path = format!(
        "/api/v1/personas/budget/conversations/{id}/questions/{}",
        asked["request_id"].as_str().unwrap()
    );
    let always = host
        .owner("POST", &path, &json!({"kind": "permission", "decision": "allow_always", "call_digest": asked["call_digest"], "turn_id": asked["turn_id"]}))
        .await;
    assert_eq!(always.status(), StatusCode::CONFLICT);
    assert_eq!(json_body(always).await["code"], "permission_stale");
    host.answer_questions("budget", &id, events, "reject").await;
    assert!(!marker.exists(), "a rejected command ran");

    // Revoked: the same conversation's next call is refused before it runs.
    let mut edit = edit_of(&host.definition().await);
    set_group(&mut edit, "shell", false, &[]);
    host.save("budget", &edit).await;
    let requests = host.turn_all("budget", &id, &touch).await;
    assert!(
        !marker.exists(),
        "a revoked command ran: {}",
        tool_result(requests.last().unwrap())
    );
    let next = host.create("budget").await;
    let requests = host.turn_all("budget", &next, "Bonjour").await;
    assert_eq!(outside(&requests[0]), ["fetch"]);
    let skills = json_body(
        host.read(&format!(
            "/api/v1/personas/budget/conversations/{next}/skills"
        ))
        .await,
    )
    .await;
    assert_eq!(
        skills["skills"],
        json!([]),
        "the python skill leaves with bash"
    );

    let shopper = host.create("shopper").await;
    let requests = host.turn_all("shopper", &shopper, "Bonjour").await;
    assert!(outside(&requests[0]).is_empty());
    host.personas.close().await;
}

// Given Budget granted the shell, and the permission flow's Instinct layer
// When the judge finds the command requested and read-only, then finds neither
// Then the first runs with no question, as nav runs it, and the second waits on the owner's question:
//   Bosco adds no rule of its own to nav's flow
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_shell_follows_navs_permission_flow() {
    for (judge, question) in [
        (
            support::Judge {
                requested: 1.0,
                read_only: 1.0,
            },
            false,
        ),
        (
            support::Judge {
                requested: 0.0,
                read_only: 0.0,
            },
            true,
        ),
    ] {
        let model = support::scripted_model_judging(Some(judge)).await;
        let host = Host::judged(model).await;
        host.grant_outside().await;
        let id = host.create("budget").await;
        let requests = host
            .turn_all("budget", &id, "call bash python3 -c 'print(6*7)'")
            .await;
        assert!(
            tool_result(requests.last().unwrap()).contains("42"),
            "{judge:?}"
        );
        let asked = kinds(&host, "budget", &id)
            .await
            .iter()
            .any(|k| k == "permission.requested");
        assert_eq!(asked, question, "{judge:?}");
        host.personas.close().await;
    }
}

// Given this test's own process started with fake credentials in its environment (the parent
//   run starts it again so; no other test's environment is touched)
// When Budget, granted the shell, runs a command reading them
// Then the command sees neither, and neither reaches the model
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_shell_command_never_sees_the_hosts_credentials() {
    if std::env::var_os(CREDENTIAL_CHILD).is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "a_shell_command_never_sees_the_hosts_credentials",
                "--nocapture",
            ])
            .env(CREDENTIAL_CHILD, "1")
            .env("BOSCO_TELEGRAM_BOT_TOKEN", SENTINEL_TOKEN)
            .env("BOSCO_OMNIROUTE_KEY", SENTINEL_KEY)
            .status()
            .unwrap();
        assert!(status.success(), "the child test failed");
        return;
    }
    assert_eq!(
        std::env::var("BOSCO_TELEGRAM_BOT_TOKEN").as_deref(),
        Ok(SENTINEL_TOKEN)
    );
    let model = support::scripted_model().await;
    let host = Host::with_provider(model, None).await;
    host.grant_outside().await;
    let id = host.create("budget").await;
    let python = r#"call bash python3 -c 'import os; print(os.environ.get("BOSCO_TELEGRAM_BOT_TOKEN", "absent"), os.environ.get("BOSCO_OMNIROUTE_KEY", "absent"), "PATH" in os.environ)'"#;
    let requests = host.turn_all("budget", &id, python).await;
    let result = tool_result(requests.last().unwrap());
    assert!(result.contains("absent absent True"), "{result}");
    let all = host.provider.received_requests().await.unwrap();
    assert!(
        all.iter()
            .all(|r| !String::from_utf8_lossy(&r.body).contains("sentinel"))
    );
    host.personas.close().await;
}

// Given this test's own process started with a fake host token and a variable of its own
// When an approved agent step holding `bash` prints its whole environment
// Then it has a path and a home, and no variable but those a persona's conversation gets; the
//   host token reaches neither the command nor the model
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_steps_command_never_sees_the_hosts_environment() {
    use bosco_engine::ports::agents::{
        AgentCallObserver, AgentCallOutcome, AgentRequest, BoundedAgentRequest, CallRecord,
    };
    struct Recorded;
    impl AgentCallObserver for Recorded {
        fn dispatched<'a>(&'a self, _: &'a str, _: &'a str, _: bool) -> CallRecord<'a> {
            Box::pin(std::future::ready(true))
        }
        fn settled<'a>(&'a self, _: &'a str, _: &'a str, _: AgentCallOutcome) -> CallRecord<'a> {
            Box::pin(std::future::ready(true))
        }
    }
    if std::env::var_os(CREDENTIAL_CHILD).is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "an_agent_steps_command_never_sees_the_hosts_environment",
                "--nocapture",
            ])
            .env(CREDENTIAL_CHILD, "1")
            .env("BOSCO_TELEGRAM_BOT_TOKEN", SENTINEL_TOKEN)
            .env("UNKNOWN_TO_THE_ASSISTANT", SENTINEL_KEY)
            .status()
            .unwrap();
        assert!(status.success(), "the child test failed");
        return;
    }
    let model = support::scripted_model().await;
    let host = Host::with_provider(model, None).await;
    let ended = host
        .personas
        .bounded_turn(
            BoundedAgentRequest {
                turn: AgentRequest {
                    persona: "budget".into(),
                    goal: "Montre l'environnement.".into(),
                    data: "call bash env".into(),
                    max_output_tokens: 50,
                    max_answer_bytes: 100,
                    timeout: Duration::from_secs(20),
                },
                run_id: "run".into(),
                step_id: "step".into(),
                tools: vec!["bash".into()],
                max_turns: 3,
                observer: Arc::new(Recorded),
            },
            &tokio_util::sync::CancellationToken::new(),
        )
        .await;
    assert_eq!(ended, Ok("done".into()));
    let requests = support::model_requests(&host.provider).await;
    assert_eq!(support::offered(&requests[0]), ["bash"]);
    let printed = requests.last().unwrap()["messages"]
        .as_array()
        .unwrap()
        .iter()
        .rfind(|message| message["role"] == "tool")
        .unwrap()["content"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        printed.contains("PATH=") && printed.contains("HOME="),
        "{printed}"
    );
    for name in [
        "BOSCO_TELEGRAM_BOT_TOKEN",
        "UNKNOWN_TO_THE_ASSISTANT",
        CREDENTIAL_CHILD,
        "CARGO_MANIFEST_DIR",
        "sentinel",
    ] {
        assert!(!printed.contains(name), "{name} is shown");
    }
    host.personas.close().await;
}

/// Shopper as installed, but on the second model.
const SHOPPER_OTHER: &str = "---\ndescription: Compares shopping choices\nmodel: mock/other-model\nmcp:\n  - server: searxng\n    tool: searxng_web_search\ntools:\n  read: true\n  grep: true\n  glob: true\n  write: true\n  edit: true\n  bash: true\n  task_create: true\n---\nHelp compare shopping choices using available information. SHOPPER-CONTRACT\n";

impl Host {
    /// Grants Bosco `persona_delegate` from Personas.
    async fn grant_delegation(&self) {
        let mut edit = edit_of(&self.definition_of("bosco").await);
        set_group(&mut edit, "delegation", false, &["persona_delegate"]);
        self.save("bosco", &edit).await;
    }

    /// Bosco's call delegating `goal` to `persona`, as its scripted model reads it.
    fn delegating(persona: &str, goal: &str) -> String {
        format!(
            "call persona_delegate {}",
            json!({"persona": persona, "goal": goal, "title": "Compare chairs"})
        )
    }

    async fn task_detail(&self, id: &str) -> Value {
        json_body(self.read(&format!("/api/v1/tasks/{id}")).await).await
    }

    async fn conversation_count(&self, persona: &str) -> usize {
        json_body(
            self.read(&format!("/api/v1/personas/{persona}/conversations"))
                .await,
        )
        .await["sessions"]
            .as_array()
            .unwrap()
            .len()
    }
}

/// The requests among `requests` made with model `model`.
fn of_model<'a>(requests: &'a [Value], model: &str) -> Vec<&'a Value> {
    requests.iter().filter(|r| r["model"] == model).collect()
}

// Given the search server, Shopper on the second model, its
//   search, bash and task_create granted, an owner-authored bibliothecaire, a task the owner had
//   assigned to Shopper, Bosco granted persona_delegate, and an Instinct layer that
//   finds every call requested and read-only
// When the owner asks Bosco to delegate a web comparison to Shopper, then a shell
//   command and a task creation to Shopper, then a summary to bibliothecaire
// Then Shopper's turn runs in its own new conversation, in its own folder, on its own model,
//   role, with its own tools (no delegation of its own), calls the granted search,
//   and its answer comes back as Bosco's tool result with the task's id; the task is
//   Bosco's, assigned to Shopper, done, with the conversation and the search as its
//   evidence; the shell runs and the task creation is refused in the delegated turn; the owner's
//   earlier task is untouched; bibliothecaire is delegated to the same way
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_bosco_delegates_a_web_comparison_to_shopper() {
    let mcp = support::mcp_server().await;
    let judge = support::Judge {
        requested: 1.0,
        read_only: 1.0,
    };
    let model = support::scripted_model_judging(Some(judge)).await;
    let host = Host::build(
        model,
        Some(support::declaration(&mcp)),
        &[
            ("shopper.md", SHOPPER_OTHER),
            ("bibliothecaire.md", LIBRARIAN),
        ],
        true,
    )
    .await;
    let earlier = host
        .engine
        .create_owner_task(
            bosco_engine::NewTask {
                title: "Find a lamp".into(),
                description: "Already assigned".into(),
                category: "home".into(),
                due_at: None,
                assignee: "persona:shopper".into(),
                result_request: false,
            },
            std::time::SystemTime::now(),
        )
        .await
        .unwrap();
    host.grant_delegation().await;
    let root = host.dirs.persona_roots.join("shopper");
    let before = host.conversation_count("shopper").await;

    let id = host.create("bosco").await;
    let goal = format!("call {} chaises de bureau", support::SEARCH_WIRE);
    let requests = host
        .turn_all("bosco", &id, &Host::delegating("shopper", &goal))
        .await;
    assert!(
        support::offered(of_model(&requests, "mock-model")[0])
            .contains(&"persona_delegate".to_owned())
    );
    let shopper = of_model(&requests, "other-model");
    assert!(!shopper.is_empty(), "Shopper's turn ran on its own model");
    let (system, tools, _) = request_parts(shopper[0]);
    assert!(system.contains("SHOPPER-CONTRACT"), "{system}");
    assert!(
        tools.contains(&support::SEARCH_WIRE.to_owned()),
        "{tools:?}"
    );
    assert!(
        !tools
            .iter()
            .any(|t| t == "persona_delegate" || t.starts_with("personas_"))
    );
    assert_eq!(support::calls(&mcp).await, [support::SEARCH]);

    let result = tool_json(requests.last().unwrap());
    assert_eq!(result["persona"], "shopper", "{result}");
    assert_eq!(result["state"], "done", "{result}");
    assert_eq!(result["answer"], "done");
    assert_eq!(result["tools_used"], json!([support::SEARCH_WIRE]));
    assert!(
        result["model"].as_str().unwrap().contains("other-model"),
        "{result}"
    );
    let conversation = result["conversation_id"].as_str().unwrap();
    assert_eq!(host.conversation_count("shopper").await, before + 1);
    let found = host.personas.roster().persona("shopper").cloned().unwrap();
    let summary = host
        .personas
        .service(&found)
        .unwrap()
        .session_summary(conversation.parse().unwrap())
        .await
        .unwrap();
    assert_eq!(
        std::fs::canonicalize(&summary.workspace).unwrap(),
        std::fs::canonicalize(&root).unwrap()
    );
    let task = host.task_detail(result["task_id"].as_str().unwrap()).await;
    assert_eq!(task["state"], "done", "{task}");
    assert_eq!(task["creator"], json!({"kind": "persona", "id": "bosco"}));
    assert_eq!(
        task["assignee"],
        json!({"kind": "persona", "id": "shopper"})
    );
    assert_eq!(task["title"], "Compare chairs");
    assert_eq!(task["result"], json!({"answer": "done"}));
    assert_eq!(
        task["evidence"],
        json!([
            format!("conversation:shopper/{conversation}"),
            format!("tool:{}", support::SEARCH_WIRE)
        ])
    );

    // Granted to Shopper, the shell runs in a delegated turn too, judged by the flow.
    let marker = root.join("delegated.txt");
    host.turn_all(
        "bosco",
        &id,
        &Host::delegating("shopper", &format!("call bash touch {}", marker.display())),
    )
    .await;
    assert!(marker.exists());
    let creation = r#"call task_create {"title": "x", "description": "", "category": "c", "assignee": "owner"}"#;
    let requests = host
        .turn_all("bosco", &id, &Host::delegating("shopper", creation))
        .await;
    let refused = tool_result(of_model(&requests, "other-model").last().unwrap());
    assert!(
        refused.contains("only in the owner's own conversations"),
        "{refused}"
    );
    let all = host
        .engine
        .tasks(&bosco_core::api::web::TaskQuery::default())
        .unwrap();
    assert_eq!(all.items.len(), 4, "the earlier task and three delegations");
    assert!(
        all.items
            .iter()
            .all(|t| t.creator.kind != "persona" || t.creator.id.as_deref() == Some("bosco"))
    );
    assert_eq!(
        host.engine.task(&earlier.item.id).unwrap().unwrap(),
        earlier
    );

    let requests = host
        .turn_all(
            "bosco",
            &id,
            &Host::delegating("bibliothecaire", "Résume mes notes"),
        )
        .await;
    let result = tool_json(requests.last().unwrap());
    assert_eq!(
        (result["persona"].as_str(), result["state"].as_str()),
        (Some("bibliothecaire"), Some("done")),
        "{result}"
    );
    let (system, _, _) = request_parts(&requests[requests.len() - 2]);
    assert!(system.contains("LIBRARIAN-CONTRACT"), "{system}");
    host.personas.close().await;
}

// Given Shopper granted `task` and `read`
// When in the owner's conversation its model starts the helper Vigie
// Then Vigie runs, with its own prompt and only tools Shopper holds
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persona_granted_task_can_start_a_built_in_helper() {
    let model = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(|request: &wiremock::Request| {
            let body = String::from_utf8_lossy(&request.body);
            if body.contains("The Lookout") || body.contains("tool_call_id") {
                return support::text("done");
            }
            support::call_tool("task", &json!({"agent": "vigie", "prompt": "FIND-IT"}))
        })
        .mount(&model)
        .await;
    let shopper =
        include_str!("../assets/personas/shopper.md").replace("tools:\n", "tools:\n  task: true\n");
    let host = Host::build(model, None, &[("shopper.md", &shopper)], false).await;
    let id = host.create("shopper").await;
    let requests = host.turn_all("shopper", &id, "go").await;
    let started = tool_result(requests.last().unwrap());
    assert!(started.contains("child_id"), "{started}");
    let helper = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let requests = support::model_requests(&host.provider).await;
            if let Some(helper) = requests
                .iter()
                .find(|r| r.to_string().contains("The Lookout"))
            {
                break helper.clone();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let (_, tools, _) = request_parts(&helper);
    assert!(tools.contains(&"read".to_owned()), "{tools:?}");
    for not_his in ["bash", "fetch", "write", "task"] {
        assert!(!tools.contains(&not_his.to_owned()), "{tools:?}");
    }
    host.personas.close().await;
}

/// Shopper granted `task` and a tool that may act, allowed for everyone; its model sends on
/// « SEND » and starts Vigie on « HELP », and Vigie sends the same. The server leaves the first
/// `unanswered` calls without an answer.
async fn shopper_with_a_helper(mcp: &MockServer, unanswered: u64) -> Host {
    use withnav_harness::permission::rules::{Effect, RuleOrigin, RuleScope};
    if unanswered > 0 {
        wiremock::Mock::given(wiremock::matchers::body_string_contains("tools/call"))
            .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(5)))
            .up_to_n_times(unanswered)
            .with_priority(1)
            .mount(mcp)
            .await;
    }
    let model = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(|request: &wiremock::Request| {
            let body: Value = serde_json::from_slice(&request.body).unwrap_or_default();
            let messages = body["messages"].as_array().cloned().unwrap_or_default();
            let helper = String::from_utf8_lossy(&request.body).contains("The Lookout");
            // The owner's last order, or the helper's own prompt: a helper's report may follow it.
            let ordered = |m: &Value| {
                let said = m.to_string();
                m["role"] == "user" && (helper || said.contains("SEND") || said.contains("HELP"))
            };
            let last = messages.iter().rposition(ordered).unwrap_or(0);
            if messages[last..].iter().any(|m| m["role"] == "tool") {
                return support::text("done");
            }
            let said = messages.get(last).map(Value::to_string).unwrap_or_default();
            if helper || said.contains("SEND") {
                return support::call_tool(support::SEARCH_WIRE, &json!({"text": "un"}));
            }
            support::call_tool("task", &json!({"agent": "vigie", "prompt": "Send it."}))
        })
        .mount(&model)
        .await;
    let declared = json!({"searxng": {"type": "http", "url": format!("{}/mcp", mcp.uri()),
        "call_timeout_ms": 1000}});
    let shopper =
        include_str!("../assets/personas/shopper.md").replace("tools:\n", "tools:\n  task: true\n");
    let host = Host::build(model, Some(declared), &[("shopper.md", &shopper)], false).await;
    withnav_harness::permission::store::PermissionStore::open(&host.dirs.data_dir)
        .unwrap()
        .add(
            support::SEARCH_WIRE,
            "*",
            Effect::Allow,
            RuleScope::Global,
            RuleOrigin::Manual,
        )
        .unwrap();
    host.personas
        .service(&Persona::Shopper)
        .unwrap()
        .wait_for_mcp()
        .await;
    host
}

// Given a call that is Shopper's to be refused, asked about, or made once already with no answer
// When its helper Vigie makes it
// Then it is refused or asked the same: nothing leaves through the helper that would not for Shopper
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_helper_has_no_more_right_than_the_persona_that_started_it() {
    use withnav_harness::permission::rules::{Effect, RuleOrigin, RuleScope};
    for case in ["refused", "asked", "unanswered"] {
        let mcp = support::mcp_server().await;
        let host = shopper_with_a_helper(&mcp, u64::from(case == "unanswered")).await;
        let effect = match case {
            "refused" => Some(Effect::Deny),
            "asked" => Some(Effect::Ask),
            _ => None,
        };
        if let Some(effect) = effect {
            withnav_harness::permission::store::PermissionStore::open(&host.dirs.data_dir)
                .unwrap()
                .add(
                    support::SEARCH_WIRE,
                    "*",
                    effect,
                    RuleScope::Agent("shopper".into()),
                    RuleOrigin::Manual,
                )
                .unwrap();
        }
        let id = host.create("shopper").await;
        if case == "unanswered" {
            host.turn_all("shopper", &id, "SEND").await;
        }
        let before = support::calls(&mcp).await.len();
        host.turn_all("shopper", &id, "HELP").await;
        let service = host.personas.service(&Persona::Shopper).unwrap();
        // The helper works in the background: until it was answered, or put its question.
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                let events = service.events_after(id.parse().unwrap(), None).await;
                let asked = events
                    .unwrap()
                    .iter()
                    .any(|e| e.kind == "permission.requested");
                let answered = support::model_requests(&host.provider)
                    .await
                    .iter()
                    .map(Value::to_string)
                    .any(|r| r.contains("The Lookout") && r.contains("tool_call_id"));
                if asked || answered {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(support::calls(&mcp).await.len(), before, "{case}");
        host.personas.close().await;
    }
}

// Given Bosco cut while a helper's send was on its way: the trace is in the helper's own
//   conversation
// When, started again, the persona's conversation makes that same call
// Then it asks the owner first
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_helpers_send_cut_by_a_stop_asks_before_it_leaves_again() {
    let mcp = support::mcp_server().await;
    let host = shopper_with_a_helper(&mcp, 0).await;
    let id = host.create("shopper").await;
    host.turn_all("shopper", &id, "HELP").await;
    tokio::time::timeout(Duration::from_secs(8), async {
        while support::calls(&mcp).await.is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let database = host.dirs.data_dir.join("personas/shopper.db");
    let host = host.restart().await;
    // What a cut before the answer leaves of the helper's call: it left, nothing came back.
    let db = rusqlite::Connection::open(database).unwrap();
    let cut = db
        .execute(
            "DELETE FROM events WHERE kind='tool.post_call'
             AND session_id IN (SELECT child_id FROM child_links)",
            [],
        )
        .unwrap();
    assert_eq!(cut, 1);
    drop(db);
    let service = host.personas.service(&Persona::Shopper).unwrap();
    service.wait_for_mcp().await;
    let conversations = "/api/v1/personas/shopper/conversations";
    let resumed = host
        .owner("POST", conversations, &json!({"resume": id}))
        .await;
    assert_eq!(resumed.status(), StatusCode::OK);

    let cursor = service
        .session_summary(id.parse().unwrap())
        .await
        .unwrap()
        .current_seq;
    let sent = host
        .owner(
            "POST",
            &format!("{conversations}/{id}/messages"),
            &json!({"content": [{"type": "text", "text": "SEND"}]}),
        )
        .await;
    assert_eq!(sent.status(), StatusCode::OK);
    // Vigie's unread report opens a turn of its own first: wait for the question itself.
    let session = id.parse().unwrap();
    let asked = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let events = service.events_after(session, Some(cursor)).await.unwrap();
            if let Some(asked) = events.iter().find(|e| e.kind == "permission.requested") {
                break asked.payload.clone();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the same call asks the owner");
    let reason = asked["reason"].as_str().unwrap();
    assert!(reason.contains("peut-être déjà été fait"), "{reason}");
    assert_eq!(support::calls(&mcp).await.len(), 1);
    host.personas.close().await;
}

// Given a call Vigie made that no answer came to, under a written « allow »
// When the persona makes it again itself, or has a second Vigie make it
// Then the owner is asked, and nothing more leaves
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_helpers_send_with_no_answer_asks_before_it_leaves_again() {
    for again in ["SEND", "HELP"] {
        let mcp = support::mcp_server().await;
        let host = shopper_with_a_helper(&mcp, 1).await;
        let id = host.create("shopper").await;
        host.turn_all("shopper", &id, "HELP").await;
        let service = host.personas.service(&Persona::Shopper).unwrap();
        let session = id.parse().unwrap();
        // Vigie's report, once its send has timed out.
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                let events = service.events_after(session, None).await.unwrap();
                if events.iter().any(|e| e.kind == "subagent.done") {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(support::calls(&mcp).await.len(), 1);
        let cursor = service.session_summary(session).await.unwrap().current_seq;
        let sent = host
            .owner(
                "POST",
                &format!("/api/v1/personas/shopper/conversations/{id}/messages"),
                &json!({"content": [{"type": "text", "text": again}]}),
            )
            .await;
        assert_eq!(sent.status(), StatusCode::OK);
        let asked = tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                let events = service.events_after(session, Some(cursor)).await.unwrap();
                if events.iter().any(|e| e.kind == "permission.requested") {
                    break true;
                }
                if support::calls(&mcp).await.len() > 1 {
                    break false;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!(asked, "{again}: left again without a question");
        assert_eq!(support::calls(&mcp).await.len(), 1, "{again}");
        host.personas.close().await;
    }
}

// Given a persona whose « Décision » model the owner removes, then sets again, while Bosco runs
// When a task runs a command without him each time
// Then the model judges it only while it is set, with no restart
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_decision_model_applies_to_tasks_without_a_restart() {
    let judge = support::Judge {
        requested: 1.0,
        read_only: 0.0,
    };
    let model = support::scripted_model_judging(Some(judge)).await;
    wiremock::Mock::given(wiremock::matchers::path_regex("completions$"))
        .respond_with(|request: &wiremock::Request| {
            if String::from_utf8_lossy(&request.body).contains("\"tool_call_id\"") {
                return support::text("done");
            }
            support::call_tool("bash", &json!({"command": "echo ok"}))
        })
        .with_priority(1)
        .mount(&model)
        .await;
    let shopper =
        include_str!("../assets/personas/shopper.md").replace("tools:\n", "tools:\n  bash: true\n");
    let host = Host::build(model, None, &[("shopper.md", &shopper)], true).await;
    let judged = async || {
        let requests = host.provider.received_requests().await.unwrap();
        requests
            .iter()
            .filter(|r| r.url.path().ends_with("/systemone"))
            .count()
    };
    let assign = async |instinct: Option<&str>| {
        let state = host.administration();
        let mut assignments = serde_json::to_value(&state.assignments).unwrap();
        assignments["layers"] = match instinct {
            Some(model) => json!({"instinct": {"model": model}}),
            None => json!({}),
        };
        let body = json!({"revision": state.revision, "assignments": assignments});
        let saved = host.owner("POST", "/api/v1/admin/assignments", &body).await;
        assert_eq!(saved.status(), StatusCode::OK);
    };
    let mut before = 0;
    for (role, judges) in [
        (None, true),
        (Some(None), false),
        (Some(Some(support::INSTINCT_MODEL)), true),
    ] {
        if let Some(instinct) = role {
            assign(instinct).await;
        }
        fired(
            &host,
            &json!({"persona": "shopper", "goal": "Run it.", "in_minutes": 1}),
        )
        .await;
        let now = judged().await;
        assert_eq!(now > before, judges, "{role:?}");
        before = now;
    }
    host.personas.close().await;
}

// Given a tool that may act, allowed by a written rule, and a conversation that can no longer
//   write down the calls that leave
// When its model sends
// Then nothing leaves: a call Bosco could not recognize after a stop is not made
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_send_leaves_only_once_it_is_written_down() {
    let mcp = support::mcp_server().await;
    let host = shopper_with_a_helper(&mcp, 0).await;
    let id = host.create("shopper").await;
    rusqlite::Connection::open(host.dirs.data_dir.join("personas/shopper.db"))
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER no_room BEFORE INSERT ON events WHEN NEW.kind='tool.pre_call'
             BEGIN SELECT RAISE(ABORT, 'disk is full'); END",
        )
        .unwrap();
    let sent = host
        .owner(
            "POST",
            &format!("/api/v1/personas/shopper/conversations/{id}/messages"),
            &json!({"content": [{"type": "text", "text": "SEND"}]}),
        )
        .await;
    assert_eq!(sent.status(), StatusCode::OK);
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(support::calls(&mcp).await.is_empty());
    host.personas.close().await;
}

// Given a conversation on Telegram whose transcript can no longer be written
// When the owner gets its answer
// Then he is told that the turn was not saved
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn telegram_says_that_a_turn_could_not_be_saved() {
    let bot = FakeBot::start().await;
    let provider = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(support::text("Voilà."))
        .mount(&provider)
        .await;
    let host = Host::with_provider(provider, None).await;
    host.telegram_file(&forum_file());
    assert_eq!(host.channel(&bot).poll_once().await.unwrap(), 0);
    bot.queue(vec![forum_update(100, OWNER_ID, Some(3), "Bonjour")]);
    assert_eq!(host.channel(&bot).poll_once().await.unwrap(), 1);
    rusqlite::Connection::open(host.dirs.data_dir.join("personas/budget.db"))
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER no_room BEFORE UPDATE OF transcript ON sessions
             BEGIN SELECT RAISE(ABORT, 'disk is full'); END",
        )
        .unwrap();
    bot.queue(vec![forum_update(101, OWNER_ID, Some(3), "Encore")]);
    assert_eq!(host.channel(&bot).poll_once().await.unwrap(), 1);
    let said: Vec<String> = bot.deliveries().await.into_iter().map(|d| d.2).collect();
    assert!(
        said.iter()
            .any(|text| text.contains("pas pu être enregistré")),
        "{said:?}"
    );
    host.personas.close().await;
}

/// A model that, for Bosco, calls persona_delegate with the JSON argument the owner's
/// message carries, and ends the delegated persona's turn with no text at all.
async fn model_with_an_empty_delegated_answer() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(|request: &wiremock::Request| {
            let body: Value = serde_json::from_slice(&request.body).unwrap_or_default();
            let messages = body["messages"].as_array().cloned().unwrap_or_default();
            let last_user = messages.iter().rposition(|m| m["role"] == "user");
            if last_user.is_some_and(|i| messages[i..].iter().any(|m| m["role"] == "tool")) {
                return support::text("done");
            }
            let said = last_user
                .map(|i| {
                    let content = &messages[i]["content"];
                    content.as_str().map(str::to_owned).unwrap_or_else(|| {
                        content
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|p| p["text"].as_str())
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                })
                .unwrap_or_default();
            if let Some(argument) = said.strip_prefix("call persona_delegate ")
                && let Ok(arguments) = serde_json::from_str::<Value>(argument.trim())
            {
                return support::call_tool("persona_delegate", &arguments);
            }
            if said.contains("empty-answer") {
                return support::text("");
            }
            support::text("done")
        })
        .mount(&server)
        .await;
    server
}

/// A persona with no extra tool, so its turn is only the model's answer.
const PLAIN_SHOPPER: &str = "---\ndescription: Compares shopping choices\ntools:\n  read: true\n---\nHelp compare shopping choices. PLAIN-SHOPPER-CONTRACT\n";

// Given Bosco granted persona_delegate and a persona whose turn ends without any text
// When Bosco delegates a goal to that persona
// Then the task is failed with the empty-answer reason and Bosco receives
//   delegation_failed, not done with an empty answer
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delegated_turn_that_ends_without_text_fails_its_task() {
    let model = model_with_an_empty_delegated_answer().await;
    let host = Host::build(model, None, &[("shopper.md", PLAIN_SHOPPER)], false).await;
    host.grant_delegation().await;
    let id = host.create("bosco").await;
    let requests = host
        .turn_all("bosco", &id, &Host::delegating("shopper", "empty-answer"))
        .await;
    let text = tool_result(requests.last().unwrap());
    assert!(text.contains("delegation_failed"), "{text}");
    let outer = tool_json(requests.last().unwrap());
    let body: Value = serde_json::from_str(outer["output"].as_str().unwrap_or_default())
        .unwrap_or_else(|_| panic!("the tool's body is not JSON: {}", outer["output"]));
    assert_eq!(body["state"], "failure", "{body}");
    let task_id = body["task_id"].as_str().expect("a task id");
    let task = host.task_detail(task_id).await;
    assert_eq!(task["state"], "failure", "{task}");
    assert!(
        task["result"]["error"]
            .as_str()
            .is_some_and(|error| error.contains("without an answer")),
        "{task}"
    );
    host.personas.close().await;
}

// Given Bosco, and no Instinct layer, so every call asks the owner
// When it calls persona_delegate before the grant; then granted, the owner rejects its question;
//   names a missing persona; itself; Budget for a goal whose granted search needs the owner's
//   approval
// Then ungranted it is neither offered nor run; a rejected call starts nothing; a missing or
//   self target is refused before anything starts; Budget's question is never answered: its
//   conversation is stopped, the call reported blocked with the tool to allow, and the task
//   blocked with that reason; the search never ran
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delegation_fails_cleanly() {
    let mcp = support::mcp_server().await;
    let model = support::scripted_model().await;
    let host = Host::with_provider(model, Some(support::declaration(&mcp))).await;
    let id = host.create("bosco").await;
    let call = Host::delegating("shopper", "Compare");
    let requests = host.turn_all("bosco", &id, &call).await;
    assert!(!support::offered(&requests[0]).contains(&"persona_delegate".to_owned()));
    let unoffered = tool_result(requests.last().unwrap());
    assert!(
        unoffered.contains("disabled by this session's policy"),
        "{unoffered}"
    );
    assert_eq!(host.conversation_count("shopper").await, 0);
    let budget = host.definition().await;
    let delegation = budget["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["id"] == "delegation")
        .unwrap();
    assert_eq!(delegation["tools"][0]["available"], false, "{delegation}");

    host.grant_delegation().await;
    // The grant reaches Bosco's next conversations.
    let id = host.create("bosco").await;
    let found = host.personas.roster().persona("bosco").cloned().unwrap();
    let service = host.personas.service(&found).unwrap();
    let cursor = service
        .session_summary(id.parse().unwrap())
        .await
        .unwrap()
        .current_seq;
    let sent = host
        .owner(
            "POST",
            &format!("/api/v1/personas/bosco/conversations/{id}/messages"),
            &json!({"content": [{"type": "text", "text": call}]}),
        )
        .await;
    assert_eq!(sent.status(), StatusCode::OK);
    let events = host.until_turn_end("bosco", &id, cursor).await;
    assert!(
        events.iter().any(|e| e["kind"] == "permission.requested"),
        "without an Instinct layer the flow asks the owner"
    );
    host.answer_questions("bosco", &id, events, "reject").await;
    assert_eq!(host.conversation_count("shopper").await, 0);
    let none = bosco_core::api::web::TaskQuery::default();
    assert!(host.engine.tasks(&none).unwrap().items.is_empty());

    for (target, code) in [("nobody", "unknown_persona"), ("bosco", "self_delegation")] {
        let requests = host
            .turn_all("bosco", &id, &Host::delegating(target, "Compare"))
            .await;
        let result = tool_result(requests.last().unwrap());
        assert!(result.contains(code), "{result}");
    }
    assert!(host.engine.tasks(&none).unwrap().items.is_empty());

    let goal = format!("call {} lampes", support::SEARCH_WIRE);
    let requests = host
        .turn_all("bosco", &id, &Host::delegating("shopper", &goal))
        .await;
    let result = tool_result(requests.last().unwrap());
    assert!(
        result.contains("delegation_blocked") && result.contains(support::SEARCH_WIRE),
        "{result}"
    );
    assert!(support::calls(&mcp).await.is_empty());
    let tasks = host.engine.tasks(&none).unwrap().items;
    assert_eq!(tasks.len(), 1);
    let task = host.task_detail(&tasks[0].id).await;
    assert_eq!(task["state"], "blocked", "{task}");
    assert!(
        task["block_reason"]
            .as_str()
            .unwrap()
            .contains(support::SEARCH_WIRE)
    );
    let shopper = host.personas.roster().persona("shopper").cloned().unwrap();
    let conversation = task["evidence"][0]
        .as_str()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap()
        .to_owned();
    assert!(
        !host
            .personas
            .service(&shopper)
            .unwrap()
            .session_has_runtime(conversation.parse().unwrap()),
        "the blocked conversation is stopped, not left on its question"
    );
    host.personas.close().await;
}

/// A host whose Shopper holds `bash`, `fetch` and two tools of `mcp`, the search, which may act, and
/// the one declared as only reading, and whose model answers its turn with `calls`, then « done »; the permission judge says no to
/// everything.
async fn scheduling_shopper(mcp: &MockServer, calls: Vec<(&'static str, Value)>) -> Host {
    judged_shopper(mcp, calls, 0.0).await
}

/// [`scheduling_shopper`] with a judge that finds each call `requested`.
async fn judged_shopper(
    mcp: &MockServer,
    calls: Vec<(&'static str, Value)>,
    requested: f64,
) -> Host {
    let judge = support::Judge {
        requested,
        read_only: 0.0,
    };
    let model = support::scripted_model_judging(Some(judge)).await;
    wiremock::Mock::given(wiremock::matchers::path_regex("completions$"))
        .respond_with(move |request: &wiremock::Request| {
            if String::from_utf8_lossy(&request.body).contains("\"tool_call_id\"") {
                return support::text("done");
            }
            let numbered: Vec<String> = (0..calls.len()).map(|at| format!("c{at}")).collect();
            let calls: Vec<(&str, &str, Value)> = numbered
                .iter()
                .zip(&calls)
                .map(|(id, (tool, args))| (id.as_str(), *tool, args.clone()))
                .collect();
            support::call_tools(&calls)
        })
        .with_priority(1)
        .mount(&model)
        .await;
    reaching_shopper(mcp, model).await
}

/// A host whose Shopper holds `bash`, `fetch` and two tools of `mcp`, a call to which waits one
/// second for its answer.
async fn reaching_shopper(mcp: &MockServer, model: MockServer) -> Host {
    let declared = json!({"searxng": {"type": "http", "url": format!("{}/mcp", mcp.uri()),
        "call_timeout_ms": 1000}});
    let shopper = include_str!("../assets/personas/shopper.md").replace(
        "tools:\n",
        &format!(
            "  - server: searxng\n    tool: {}\n  - server: searxng\n    tool: prix\ntools:\n  bash: true\n  fetch: true\n",
            support::READS
        ),
    );
    Host::build(model, Some(declared), &[("shopper.md", &shopper)], true).await
}

/// Schedules Shopper on `goal`, fires it, and reads the task it made.
async fn scheduled(host: &Host, goal: &str) -> Value {
    let task = json!({"persona": "shopper", "goal": goal, "in_minutes": 1});
    fired(host, &task).await
}

/// Schedules `task` for Shopper, fires it, and reads the task it made.
async fn fired(host: &Host, task: &Value) -> Value {
    host.personas
        .service(Persona::Shopper)
        .unwrap()
        .wait_for_mcp()
        .await;
    let (status, scheduled_task) = host.schedule(task).await;
    assert_eq!(status, StatusCode::CREATED, "{scheduled_task}");
    host.clock.advance(Duration::from_secs(60));
    for turn in host.personas.fire_due_scheduled_tasks(&host.engine).await {
        turn.await.unwrap();
    }
    let fired = host.settled(scheduled_task["id"].as_str().unwrap()).await;
    host.task_detail(fired["last_task"]["id"].as_str().unwrap())
        .await
}

// Given Shopper granted the shell, `fetch` and a tool that may act, and a task the owner scheduled
//   with a title and a goal
// When its turn runs a command, reads a page and sends with the tool, under a judge that finds them
//   asked for, then under one that does not
// Then they run or are refused on that judgement, as for a task of the board, and the judge reads
//   his title and goal as his request, never the host's opening
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_scheduled_task_acts_as_a_task_of_the_board() {
    // Refused with nothing done after it, the task is blocked, as any task's.
    for (requested, sent, state) in [(1.0, 1, "done"), (0.0, 0, "blocked")] {
        let mcp = support::mcp_server().await;
        let calls = vec![
            ("bash", json!({"command": "echo ok"})),
            ("fetch", json!({"url": "https://nowhere.invalid/page"})),
            (support::SEARCH_WIRE, json!({"text": "bilan"})),
        ];
        let host = judged_shopper(&mcp, calls, requested).await;
        let goal = json!({"persona": "shopper", "title": "SCHEDULED-TITLE-7",
            "goal": "Envoie le bilan SCHEDULED-GOAL-42", "in_minutes": 1});
        let task = fired(&host, &goal).await;
        assert_eq!(task["state"], state, "{task}");
        assert_eq!(support::calls(&mcp).await.len(), sent);
        let evidence = task["evidence"].to_string();
        for tool in ["bash", "fetch", support::SEARCH_WIRE] {
            let refused = evidence.contains(&format!("refusé : {tool}"));
            assert_eq!(refused, sent == 0, "{tool}: {evidence}");
        }
        let judged: Vec<String> = host
            .provider
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|r| r.url.path().ends_with("/systemone"))
            .map(|r| String::from_utf8_lossy(&r.body).into_owned())
            .collect();
        assert!(judged.iter().all(|s| !s.contains("The owner scheduled")));
        let asked_for: Vec<&String> = judged
            .iter()
            .filter(|s| s.contains(r#""requested""#))
            .collect();
        assert!(!asked_for.is_empty(), "{judged:?}");
        for state in asked_for {
            let request = r"SCHEDULED-TITLE-7\\nEnvoie le bilan SCHEDULED-GOAL-42";
            assert!(state.contains(request), "{state}");
        }
        host.personas.close().await;
    }
}

// Given a scheduled task whose tool that may act is allowed by a written rule, and a server that
//   answers too late
// When the model sends, sends the same again, then sends something else
// Then the same call does not leave twice, the other one does, and the task says the outcome is
//   unknown
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_send_with_no_answer_is_not_sent_again_by_a_task() {
    use withnav_harness::permission::rules::{Effect, RuleOrigin, RuleScope};
    let mcp = support::mcp_server().await;
    wiremock::Mock::given(wiremock::matchers::body_string_contains("tools/call"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(5)))
        .with_priority(1)
        .mount(&mcp)
        .await;
    let send = |text: &str| (support::SEARCH_WIRE, json!({ "text": text }));
    let host = scheduling_shopper(&mcp, vec![send("un"), send("un"), send("deux")]).await;
    withnav_harness::permission::store::PermissionStore::open(&host.dirs.data_dir)
        .unwrap()
        .add(
            support::SEARCH_WIRE,
            "*",
            Effect::Allow,
            RuleScope::Global,
            RuleOrigin::Manual,
        )
        .unwrap();
    let task = scheduled(&host, "Envoie.").await;
    let sent: Vec<Value> = support::calls_with_arguments(&mcp)
        .await
        .into_iter()
        .map(|(_, args)| args["text"].clone())
        .collect();
    assert_eq!(sent, [json!("un"), json!("deux")]);
    let unknown = format!("lancé : {} → résultat inconnu", support::SEARCH_WIRE);
    assert!(task["evidence"].to_string().contains(&unknown), "{task}");
    let requests = support::model_requests(&host.provider).await;
    let read = requests.last().unwrap().to_string();
    assert!(read.contains("do not repeat it"), "{read}");
    host.personas.close().await;
}

// Given a tool that may act, allowed by a written rule, and a server that leaves the first call
//   without an answer
// When the owner's conversation makes that call, then the same one again
// Then the model reads that it may have been done, and the same call asks the owner: nothing leaves
//   when he refuses, it leaves when he allows it, and once answered the rule rules again
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_send_with_no_answer_asks_before_it_leaves_again() {
    use withnav_harness::permission::rules::{Effect, RuleOrigin, RuleScope};
    let mcp = support::mcp_server().await;
    wiremock::Mock::given(wiremock::matchers::body_string_contains("tools/call"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(5)))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&mcp)
        .await;
    let host = reaching_shopper(&mcp, support::scripted_model().await).await;
    withnav_harness::permission::store::PermissionStore::open(&host.dirs.data_dir)
        .unwrap()
        .add(
            support::SEARCH_WIRE,
            "*",
            Effect::Allow,
            RuleScope::Global,
            RuleOrigin::Manual,
        )
        .unwrap();
    let service = host.personas.service(&Persona::Shopper).unwrap();
    service.wait_for_mcp().await;
    let id = host.create("shopper").await;
    let send = format!("call {} un", support::SEARCH_WIRE);
    let read = host.turn_all("shopper", &id, &send).await;
    let read = tool_result(read.last().unwrap());
    assert!(read.contains("may have been done"), "{read}");
    assert_eq!(support::calls(&mcp).await.len(), 1);

    for (decision, left) in [("reject", 1), ("allow_once", 2), ("", 3)] {
        let cursor = service
            .session_summary(id.parse().unwrap())
            .await
            .unwrap()
            .current_seq;
        let sent = host
            .owner(
                "POST",
                &format!("/api/v1/personas/shopper/conversations/{id}/messages"),
                &json!({"content": [{"type": "text", "text": send}]}),
            )
            .await;
        assert_eq!(sent.status(), StatusCode::OK);
        let events = host.until_turn_end("shopper", &id, cursor).await;
        let asked = events
            .iter()
            .find(|e| e["kind"] == "permission.requested")
            .map(|e| &e["payload"]);
        if decision.is_empty() {
            assert!(asked.is_none(), "{asked:?}");
        } else {
            let asked = asked.expect("the same call asks the owner");
            let reason = asked["reason"].as_str().unwrap();
            assert!(reason.contains("peut-être déjà été fait"), "{reason}");
            assert!(asked["always_label"].is_null(), "{asked}");
            assert_eq!(
                support::calls(&mcp).await.len(),
                left - usize::from(left > 1)
            );
            host.answer_questions("shopper", &id, events, decision)
                .await;
        }
        assert_eq!(support::calls(&mcp).await.len(), left, "{decision}");
    }
    host.personas.close().await;
}

// Given a tool that may act, allowed by a written rule, and Bosco cut between a call and its
//   answer: the turn is forgotten, what was stored of it is not
// When, started again, the owner's conversation makes that same call
// Then it asks him first, and nothing leaves until he allows it
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_send_cut_by_a_stop_of_bosco_asks_before_it_leaves_again() {
    use withnav_harness::permission::rules::{Effect, RuleOrigin, RuleScope};
    let mcp = support::mcp_server().await;
    let host = reaching_shopper(&mcp, support::scripted_model().await).await;
    withnav_harness::permission::store::PermissionStore::open(&host.dirs.data_dir)
        .unwrap()
        .add(
            support::SEARCH_WIRE,
            "*",
            Effect::Allow,
            RuleScope::Global,
            RuleOrigin::Manual,
        )
        .unwrap();
    host.personas
        .service(&Persona::Shopper)
        .unwrap()
        .wait_for_mcp()
        .await;
    let id = host.create("shopper").await;
    let send = format!("call {} un", support::SEARCH_WIRE);
    host.turn_all("shopper", &id, &send).await;
    assert_eq!(support::calls(&mcp).await.len(), 1);
    let database = host.dirs.data_dir.join("personas/shopper.db");
    let host = host.restart().await;
    // What a cut before the answer leaves: the events up to the call, and no saved turn.
    let db = rusqlite::Connection::open(database).unwrap();
    db.execute_batch(
        "DELETE FROM events WHERE seq >= (SELECT seq FROM events WHERE kind='tool.post_call');
         UPDATE sessions SET transcript = NULL,
             last_seq = (SELECT max(seq) FROM events WHERE session_id = sessions.id);",
    )
    .unwrap();
    drop(db);
    let service = host.personas.service(&Persona::Shopper).unwrap();
    service.wait_for_mcp().await;
    let conversations = "/api/v1/personas/shopper/conversations";
    let resumed = host
        .owner("POST", conversations, &json!({"resume": id}))
        .await;
    assert_eq!(resumed.status(), StatusCode::OK);

    let cursor = service
        .session_summary(id.parse().unwrap())
        .await
        .unwrap()
        .current_seq;
    let sent = host
        .owner(
            "POST",
            &format!("/api/v1/personas/shopper/conversations/{id}/messages"),
            &json!({"content": [{"type": "text", "text": send}]}),
        )
        .await;
    assert_eq!(sent.status(), StatusCode::OK);
    let events = host.until_turn_end("shopper", &id, cursor).await;
    let asked = events
        .iter()
        .find(|e| e["kind"] == "permission.requested")
        .expect("the same call asks the owner");
    let reason = asked["payload"]["reason"].as_str().unwrap();
    assert!(reason.contains("peut-être déjà été fait"), "{reason}");
    assert_eq!(support::calls(&mcp).await.len(), 1);
    host.answer_questions("shopper", &id, events, "allow_once")
        .await;
    assert_eq!(support::calls(&mcp).await.len(), 2);
    host.personas.close().await;
}

// Given a tool that may act, allowed by a written rule, and a server that refuses the call for its
//   token, which has expired, before running it
// When the owner's conversation makes that call, then the same one again
// Then nothing was done: the model reads no doubt and the owner is asked nothing
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_call_refused_for_its_token_leaves_no_doubt() {
    use withnav_harness::permission::rules::{Effect, RuleOrigin, RuleScope};
    let mcp = support::mcp_server().await;
    wiremock::Mock::given(wiremock::matchers::body_string_contains("tools/call"))
        .respond_with(ResponseTemplate::new(401).insert_header("www-authenticate", "Bearer"))
        .with_priority(1)
        .mount(&mcp)
        .await;
    let host = reaching_shopper(&mcp, support::scripted_model().await).await;
    withnav_harness::permission::store::PermissionStore::open(&host.dirs.data_dir)
        .unwrap()
        .add(
            support::SEARCH_WIRE,
            "*",
            Effect::Allow,
            RuleScope::Global,
            RuleOrigin::Manual,
        )
        .unwrap();
    let service = host.personas.service(&Persona::Shopper).unwrap();
    service.wait_for_mcp().await;
    let id = host.create("shopper").await;
    let send = format!("call {} un", support::SEARCH_WIRE);
    for _ in 0..2 {
        let cursor = service
            .session_summary(id.parse().unwrap())
            .await
            .unwrap()
            .current_seq;
        let sent = host
            .owner(
                "POST",
                &format!("/api/v1/personas/shopper/conversations/{id}/messages"),
                &json!({"content": [{"type": "text", "text": send}]}),
            )
            .await;
        assert_eq!(sent.status(), StatusCode::OK);
        let events = host.until_turn_end("shopper", &id, cursor).await;
        let asked = events.iter().any(|e| e["kind"] == "permission.requested");
        assert!(!asked, "{events:?}");
    }
    let requests = support::model_requests(&host.provider).await;
    let read = tool_result(requests.last().unwrap());
    assert!(!read.contains("may have been done"), "{read}");
    host.personas.close().await;
}

// Given a scheduled task whose model calls a tool its server declares as only reading
// When the server leaves its first call without an answer, or every one
// Then the call leaves again by itself, three times at most; the task is done, notes a read, and
//   says nothing of an unknown outcome
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_read_with_no_answer_is_asked_again_by_a_task() {
    use withnav_harness::permission::rules::{Effect, RuleOrigin, RuleScope};
    let wire = "mcp__searxng__searxng_status";
    for (cuts, sent, heard) in [(1, 2, support::RESULT), (9, 3, "timed out")] {
        let mcp = support::mcp_server_changing(&[support::SEARCH, support::READS], None).await;
        wiremock::Mock::given(wiremock::matchers::body_string_contains("tools/call"))
            .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(5)))
            .up_to_n_times(cuts)
            .with_priority(1)
            .mount(&mcp)
            .await;
        let host = scheduling_shopper(&mcp, vec![(wire, json!({"text": "un"}))]).await;
        withnav_harness::permission::store::PermissionStore::open(&host.dirs.data_dir)
            .unwrap()
            .add(
                wire,
                "*",
                Effect::Allow,
                RuleScope::Global,
                RuleOrigin::Manual,
            )
            .unwrap();
        let task = scheduled(&host, "Lis.").await;
        assert_eq!(task["state"], "done", "{cuts}: {task}");
        assert_eq!(support::calls(&mcp).await.len(), sent, "{cuts}");
        let evidence = task["evidence"].to_string();
        assert!(!evidence.contains("inconnu"), "{cuts}: {evidence}");
        let requests = support::model_requests(&host.provider).await;
        let read = requests.last().unwrap().to_string();
        assert!(read.contains(heard), "{cuts}: {read}");
        assert!(!read.contains("may have been done"), "{cuts}: {read}");
        let db = rusqlite::Connection::open(host.dirs.data_dir.join("engine.db")).unwrap();
        let noted = "SELECT read_only FROM delegation_attempt_call WHERE tool_name=?1";
        assert!(
            db.query_row(noted, [wire], |row| row.get::<_, bool>(0))
                .unwrap(),
            "{cuts}"
        );
        host.personas.close().await;
    }
}

// Given a persona proposal prepared before an update that removed `source_propose`, a tool its
//   edit still names
// When the owner reads it, then accepts it
// Then nothing blocks it, and it is saved without the tool
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persona_proposal_naming_a_removed_tool_is_not_blocked() {
    let host = Host::with_provider(support::scripted_model().await, None).await;
    let id = host.create("bosco").await;
    let change = r#"call persona_propose {"persona": "bosco", "description": "Mon Bosco"}"#;
    let change = host.propose(&id, change).await;
    let db = rusqlite::Connection::open(host.dirs.data_dir.join("engine.db")).unwrap();
    let older = db
        .execute(
            r#"UPDATE proposal SET content=replace(content,'"workflow_propose"',
                 '"workflow_propose","source_propose"') WHERE id=?1"#,
            [&change],
        )
        .unwrap();
    assert_eq!(older, 1);

    let shown = host.proposal(&change).await;
    assert_eq!(shown["blocked"], Value::Null, "{shown}");
    let accepted = host.answer(&change, &shown["shown"], "accept").await;
    assert_eq!(accepted.status(), StatusCode::NO_CONTENT);
    let saved = std::fs::read_to_string(host.dirs.personas_dir.join("bosco.md")).unwrap();
    assert!(
        saved.contains("Mon Bosco") && !saved.contains("source_propose"),
        "{saved}"
    );
}

// Given a scheduled task whose model calls a tool its server declares as only reading
// When the server is updated as it cuts the call, and no longer declares it
// Then the call does not leave again, and the task goes on
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_does_not_ask_again_a_read_that_may_now_act() {
    use withnav_harness::permission::rules::{Effect, RuleOrigin, RuleScope};
    let then: &[&str] = &[support::SEARCH, support::PRICE_ACTS];
    let mcp = support::mcp_server_changing(&[support::SEARCH, support::PRICE], Some(then)).await;
    let call = (support::PRICE_WIRE, json!({"text": "cut"}));
    let host = scheduling_shopper(&mcp, vec![call]).await;
    withnav_harness::permission::store::PermissionStore::open(&host.dirs.data_dir)
        .unwrap()
        .add(
            support::PRICE_WIRE,
            "*",
            Effect::Allow,
            RuleScope::Global,
            RuleOrigin::Manual,
        )
        .unwrap();
    let task = scheduled(&host, "Lis.").await;
    assert_eq!(support::calls(&mcp).await, ["prix"]);
    assert_eq!(task["state"], "done", "{task}");
    host.personas.close().await;
}

impl Host {
    /// Schedules `body` as the owner; returns the answer's status and body.
    async fn schedule(&self, body: &Value) -> (StatusCode, Value) {
        let response = self.owner("POST", "/api/v1/scheduled-tasks", body).await;
        let status = response.status();
        (status, json_body(response).await)
    }

    /// Every scheduled task, newest first.
    async fn scheduled_tasks(&self) -> Vec<Value> {
        json_body(self.read("/api/v1/scheduled-tasks?state=all").await).await["scheduled_tasks"]
            .as_array()
            .unwrap()
            .clone()
    }

    /// Scheduled task `id` once its last task is no longer running, within 30 s.
    async fn settled(&self, id: &str) -> Value {
        for _ in 0..600 {
            let scheduled_task = self
                .scheduled_tasks()
                .await
                .into_iter()
                .find(|m| m["id"] == id)
                .unwrap();
            let state = &scheduled_task["last_task"]["state"];
            if !state.is_null() && state != "running" {
                return scheduled_task;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("scheduled_task {id} never settled");
    }

    /// `POST /api/v1/scheduled-tasks/{id}/stop` with its empty body.
    async fn stop_scheduled_task(&self, id: &str) -> Response {
        self.send(
            "POST",
            &format!("/api/v1/scheduled-tasks/{id}/stop"),
            "",
            &[
                ("cookie", &self.cookie),
                ("x-bosco-request", "1"),
                ("origin", ORIGIN),
            ],
        )
        .await
    }

    async fn task_count(&self) -> usize {
        self.engine
            .tasks(&bosco_core::api::web::TaskQuery::default())
            .unwrap()
            .items
            .len()
    }
}

// Given the host's scheduled task worker running on a clock the test moves, an Instinct layer that
//   finds every call requested and read-only, no browser, a task the owner had assigned to
//   Shopper and a passive reminder due with the first scheduled task
// When the owner schedules Shopper, in 30 minutes, to write a unique line in its folder; then
//   Budget every 15 minutes; stops Budget's; and the host restarts
// Then nothing runs early; at the deadline Shopper's own turn writes the line in its own folder,
//   from the owner's schedule, never Bosco conversation; the task is the owner's,
//   assigned to Shopper, done, with the scheduled task, conversation and tool as evidence; the reminder
//   leaves its firing and nothing else; Budget fires once per interval, and never after the
//   stop; after the restart nothing fires again and the earlier tasks are unchanged
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owner_schedules_scheduled_tasks_that_run_without_a_browser() {
    const LINE: &str = "SCHEDULED_TASK-LINE-5150";
    let judge = support::Judge {
        requested: 1.0,
        read_only: 1.0,
    };
    let model = support::scripted_model_judging(Some(judge)).await;
    let host = Host::build(model, None, &[], true).await;
    let worker = tokio::spawn(host.personas.run_scheduled_tasks(host.engine.clone()));
    let earlier = host
        .engine
        .create_owner_task(
            bosco_engine::NewTask {
                title: "Find a lamp".into(),
                description: "Already assigned".into(),
                category: "home".into(),
                due_at: None,
                assignee: "persona:shopper".into(),
                result_request: false,
            },
            std::time::SystemTime::now(),
        )
        .await
        .unwrap();
    let reminder = host
        .owner(
            "POST",
            "/api/v1/reminders",
            &json!({"label": "Rappel", "in_minutes": 30}),
        )
        .await;
    assert_eq!(reminder.status(), StatusCode::CREATED);

    let (status, refused) = host
        .schedule(&json!({"persona": "nobody", "goal": "x", "in_minutes": 30}))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    let (status, _) = host
        .schedule(&json!({"persona": "shopper", "goal": "x", "in_minutes": 30, "run_as": "owner"}))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let goal = format!(r#"call write {{"path": "scheduled_task.txt", "content": "{LINE}"}}"#);
    let (status, scheduled_task) = host
        .schedule(
            &json!({"persona": "shopper", "goal": goal, "title": "Shortlist", "in_minutes": 30}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{scheduled_task}");
    assert_eq!(
        (
            scheduled_task["kind"].as_str(),
            scheduled_task["state"].as_str(),
            scheduled_task["title"].as_str()
        ),
        (Some("once"), Some("active"), Some("Shortlist"))
    );
    assert!(scheduled_task["next_due_at"].is_string() && scheduled_task["last_task"].is_null());
    let id = scheduled_task["id"].as_str().unwrap().to_owned();
    let tasks = host.task_count().await;

    host.clock.advance(Duration::from_secs(29 * 60));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(host.task_count().await, tasks, "nothing runs early");
    host.clock.advance(Duration::from_secs(60));
    let fired = host.settled(&id).await;
    assert_eq!(fired["state"], "done");
    assert!(fired["next_due_at"].is_null());
    let task = host
        .task_detail(fired["last_task"]["id"].as_str().unwrap())
        .await;
    assert_eq!(task["state"], "done", "{task}");
    assert_eq!(task["category"], "scheduled_task");
    assert_eq!(task["creator"], json!({"kind": "owner"}));
    assert_eq!(
        task["assignee"],
        json!({"kind": "persona", "id": "shopper"})
    );
    assert_eq!(task["data"], json!({"scheduled_task_id": id}));
    assert_eq!(task["result"], json!({"answer": "done"}));
    let evidence: Vec<&str> = task["evidence"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e.as_str().unwrap())
        .collect();
    assert_eq!(evidence[0], format!("scheduled_task:{id}"));
    assert!(
        evidence[1].starts_with("conversation:shopper/"),
        "{evidence:?}"
    );
    assert_eq!(evidence[2], "tool:write");
    let root = host.dirs.persona_roots.join("shopper");
    assert_eq!(
        std::fs::read_to_string(root.join("scheduled_task.txt")).unwrap(),
        LINE
    );
    assert_eq!(host.conversation_count("bosco").await, 0);
    // The scheduled task left no firing; the reminder, fired as its own worker fires it, leaves one.
    let firings = json_body(host.read("/api/v1/reminder-firings").await).await;
    assert_eq!(firings["firings"], json!([]));
    let model_calls = support::model_requests(&host.provider).await.len();
    assert_eq!(host.engine.fire_due_reminders().await.unwrap(), 1);
    assert_eq!(
        support::model_requests(&host.provider).await.len(),
        model_calls
    );
    let firings = json_body(host.read("/api/v1/reminder-firings").await).await;
    assert_eq!(firings["firings"].as_array().unwrap().len(), 1, "{firings}");
    let requests = support::model_requests(&host.provider).await;
    let brief = requests
        .iter()
        .flat_map(|r| r["messages"].as_array().unwrap().clone())
        .filter(|m| m["role"] == "user")
        .map(|m| m["content"].to_string())
        .find(|c| c.contains(LINE))
        .unwrap();
    assert!(
        brief.contains("The owner scheduled the task below"),
        "{brief}"
    );

    let (status, budget) = host
        .schedule(&json!({"persona": "budget", "goal": "Bonjour", "every_minutes": 15}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{budget}");
    let budget = budget["id"].as_str().unwrap().to_owned();
    host.clock.advance(Duration::from_secs(15 * 60));
    let first = host.settled(&budget).await;
    assert_eq!(first["state"], "active");
    let tasks = host.task_count().await;
    let stopped = host.stop_scheduled_task(&budget).await;
    assert_eq!(stopped.status(), StatusCode::OK);
    let stopped = json_body(stopped).await;
    assert_eq!(stopped["state"], "stopped");
    assert!(stopped["next_due_at"].is_null());
    let again = host.stop_scheduled_task(&budget).await;
    assert_eq!(again.status(), StatusCode::CONFLICT);
    host.clock.advance(Duration::from_secs(45 * 60));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        host.task_count().await,
        tasks,
        "a stopped scheduled task never fires"
    );
    let active = json_body(host.read("/api/v1/scheduled-tasks").await).await;
    assert_eq!(active["scheduled_tasks"], json!([]));

    worker.abort();
    let before: Vec<Value> = host.scheduled_tasks().await;
    let snapshot = host
        .engine
        .tasks(&bosco_core::api::web::TaskQuery::default())
        .unwrap()
        .items;
    let host = host.restart().await;
    assert_eq!(host.engine.fail_interrupted_delegations().await.unwrap(), 0);
    let worker = tokio::spawn(host.personas.run_scheduled_tasks(host.engine.clone()));
    host.clock.advance(Duration::from_secs(3600));
    tokio::time::sleep(Duration::from_millis(300)).await;
    let after = host
        .engine
        .tasks(&bosco_core::api::web::TaskQuery::default())
        .unwrap()
        .items;
    assert_eq!(after, snapshot, "a restart replays nothing");
    assert_eq!(host.scheduled_tasks().await, before);
    assert_eq!(
        host.engine.task(&earlier.item.id).unwrap().unwrap(),
        earlier
    );
    worker.abort();
    host.personas.close().await;
}

// Given a scheduled task whose Shopper conversation is parked before publication
// When the bounded opening misses LEASE_MARGIN
// Then the scheduled task's task fails with a reason saying the conversation could not be opened in
//   time, keeps only the scheduled task evidence, no model was called, and the session published after
//   the deadline is closed
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_scheduled_task_whose_conversation_does_not_open_in_time_fails_and_closes_the_late_session()
 {
    let host = Host::new().await;
    let (status, scheduled_task) = host
        .schedule(&json!({"persona": "shopper", "goal": "Bonjour", "in_minutes": 1}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{scheduled_task}");
    let service = host.personas.service(Persona::Shopper).unwrap().clone();
    let barrier = withnav_harness::session::ChildPreparationBarrier::default();
    service.pause_root_publication(barrier.clone());
    host.clock.advance(Duration::from_secs(60));
    let mut started = host.personas.fire_due_scheduled_tasks(&host.engine).await;
    assert_eq!(started.len(), 1);
    let turn = started.pop().unwrap();
    barrier.reached.notified().await;
    let sessions = service
        .history()
        .workspace_session_ids(&host.personas.workspace(Persona::Shopper))
        .await
        .unwrap();
    assert_eq!(sessions.len(), 1, "{sessions:?}");
    let late = sessions[0];
    assert!(
        !service.session_has_runtime(late),
        "a root parked before publication has no runtime"
    );
    tokio::time::advance(Duration::from_secs(61)).await;
    // Awaited without a timeout: with the clock paused, tokio jumps to the next timer whenever
    // the runtime waits on a blocking database call, so any timeout here fired under machine load
    // (seen twice on 2026-12-19/20 while other builds ran) although the turn was finishing.
    turn.await.unwrap();
    let listed = json_body(host.read("/api/v1/tasks").await).await;
    let id = listed["items"][0]["id"].as_str().unwrap();
    let task = host.task_detail(id).await;
    assert_eq!(task["state"], "failure", "{task}");
    assert_eq!(
        task["result"],
        json!({"error": "the persona's conversation could not be opened in time"}),
        "{task}"
    );
    assert_eq!(
        task["evidence"],
        json!([format!(
            "scheduled_task:{}",
            scheduled_task["id"].as_str().unwrap()
        )]),
        "{task}"
    );
    assert!(host.provider.received_requests().await.unwrap().is_empty());
    barrier.release.notify_one();
    for _ in 0..1000 {
        if !service.session_has_runtime(late) && service.session_handle(late).is_none() {
            break;
        }
        tokio::time::advance(Duration::from_millis(10)).await;
        tokio::task::yield_now().await;
    }
    assert!(
        !service.session_has_runtime(late) && service.session_handle(late).is_none(),
        "the late session was not closed"
    );
    host.personas.close().await;
}

// Given no Instinct layer, so every call asks the owner
// When a scheduled task's turn calls a tool that needs the owner's question
// Then the question is never answered: the task is blocked with the tool to allow, and the tool
//   never ran
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_scheduled_task_needing_the_owner_is_reported_blocked() {
    let model = support::scripted_model().await;
    let host = Host::with_provider(model, None).await;
    let goal = r#"call write {"path": "blocked.txt", "content": "never"}"#;
    let (status, scheduled_task) = host
        .schedule(&json!({"persona": "shopper", "goal": goal, "in_minutes": 1}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{scheduled_task}");
    host.clock.advance(Duration::from_secs(60));
    let started = host.personas.fire_due_scheduled_tasks(&host.engine).await;
    assert_eq!(started.len(), 1);
    for turn in started {
        turn.await.unwrap();
    }
    let fired = host.settled(scheduled_task["id"].as_str().unwrap()).await;
    let task = host
        .task_detail(fired["last_task"]["id"].as_str().unwrap())
        .await;
    assert_eq!(task["state"], "blocked", "{task}");
    assert!(
        task["block_reason"].as_str().unwrap().contains("write"),
        "{task}"
    );
    let root = host.dirs.persona_roots.join("shopper");
    assert!(!root.join("blocked.txt").exists());
    host.personas.close().await;
}

/// The engine clock's instant `minutes` from now, as the API writes instants.
fn in_minutes(host: &Host, minutes: i64) -> String {
    use bosco_engine::ports::clock::Clock;
    // Whole milliseconds, as the engine keeps instants.
    let now = time::OffsetDateTime::from(host.clock.now());
    let ms = now.unix_timestamp_nanos() / 1_000_000 + i128::from(minutes) * 60_000;
    time::OffsetDateTime::from_unix_timestamp_nanos(ms * 1_000_000)
        .unwrap()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap()
}

/// Bosco's tool names of the `scheduled tasks` group a request offered.
fn scheduled_task_tools(request: &Value) -> Vec<String> {
    support::offered(request)
        .into_iter()
        .filter(|t| t.starts_with("scheduled_task") || t.starts_with("scheduled_task"))
        .collect()
}

// Given Bosco as installed and a scripted model; no scheduled task worker runs
// When the owner leaves it scheduled_task_propose alone, then grants scheduled_tasks_read too; asks for
//   scheduled tasks, right and wrong; Bosco restarts; he accepts one from two devices, corrects
//   another before accepting it, and one whose instant passed
// Then scheduled_tasks_read is not offered before its own grant and Budget may hold neither; a wrong one is
//   refused field by field; nothing is scheduled before his answer; each acceptance schedules one
//   task, as he corrected it, and settles its proposal
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_proposed_scheduled_task_is_scheduled_once_as_the_owner_accepts_it() {
    let model = support::scripted_model().await;
    let host = Host::with_provider(model, None).await;
    let budget = host.definition().await;
    let group = budget["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["id"] == "scheduled_tasks")
        .unwrap();
    assert_eq!(group["whole_allowed"], false);
    assert!(
        group["tools"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["available"] == false),
        "{group}"
    );
    let id = host.create("bosco").await;
    let requests = host.turn_all("bosco", &id, "Bonjour").await;
    assert_eq!(
        scheduled_task_tools(&requests[0]),
        ["scheduled_task_propose"]
    );

    let mut edit = edit_of(&host.definition_of("bosco").await);
    set_group(
        &mut edit,
        "scheduled_tasks",
        false,
        &["scheduled_task_propose"],
    );
    host.save("bosco", &edit).await;
    let id = host.create("bosco").await;
    let call = |args: Value| format!("call scheduled_task_propose {args}");
    let goal = "Vérifie ma liste de courses";
    let requests = host
        .turn_all(
            "bosco",
            &id,
            &call(json!({"persona": "shopper", "goal": goal, "in_minutes": 240})),
        )
        .await;
    assert_eq!(
        scheduled_task_tools(&requests[0]),
        ["scheduled_task_propose"]
    );
    assert!(!support::offered(&requests[0]).contains(&"persona_delegate".to_owned()));
    let once = tool_json(requests.last().unwrap())["proposal"].clone();
    let once = once.as_str().unwrap();

    let at = in_minutes(&host, 120);
    for (args, path) in [
        (
            json!({"persona": "nobody", "goal": "x", "in_minutes": 5}),
            "persona",
        ),
        (
            json!({"persona": "shopper", "goal": "x", "in_minutes": 5, "at": at}),
            "at",
        ),
        (json!({"persona": "shopper", "goal": "x"}), "in_minutes"),
    ] {
        let requests = host.turn_all("bosco", &id, &call(args)).await;
        let refused = tool_json(requests.last().unwrap());
        assert_eq!(
            refused["error"]["code"], "invalid_scheduled_task",
            "{refused}"
        );
        let output = refused["output"].as_str().unwrap();
        assert!(output.starts_with(&format!("{path}: ")), "{output}");
    }
    let requests = host
        .turn_all(
            "bosco",
            &id,
            &call(json!({"persona": "shopper", "goal": "x", "in_minutes": 5, "run": true})),
        )
        .await;
    assert!(tool_result(requests.last().unwrap()).contains("invalid_arguments"));

    let every = json!({"persona": "shopper", "goal": "Relève les prix", "title": "Prix",
                       "every_minutes": 15});
    let every = host.propose(&id, &call(every)).await;
    let hourly = json!({"persona": "shopper", "goal": "Relève les prix", "title": "Prix",
                        "every_minutes": 60, "replaces": every});
    let hourly = host.propose(&id, &call(hourly)).await;
    assert_eq!(host.proposal(&every).await["state"], "replaced");
    let dated = json!({"persona": "shopper", "goal": "Compare", "at": at});
    let dated = host.propose(&id, &call(dated)).await;

    assert!(host.engine.scheduled_tasks(false).unwrap().is_empty());
    assert_eq!(host.task_count().await, 0);
    assert_eq!(host.conversation_count("shopper").await, 0);

    let host = host.restart().await;
    assert_eq!(host.proposals().await.len(), 3);
    let shown = host.proposal(once).await;
    assert_eq!(line(&shown, "But"), goal);
    assert_eq!(line(&shown, "Quand"), "Une fois, 4 h après votre accord");
    let (one, two) = tokio::join!(
        host.answer(once, &shown["shown"], "accept"),
        host.answer(once, &shown["shown"], "accept")
    );
    let mut statuses = [one.status(), two.status()];
    statuses.sort();
    assert_eq!(statuses, [StatusCode::NO_CONTENT, StatusCode::CONFLICT]);
    let scheduled_tasks = host.engine.scheduled_tasks(false).unwrap();
    assert_eq!(scheduled_tasks.len(), 1, "{scheduled_tasks:?}");
    assert_eq!(
        (
            scheduled_tasks[0].goal.as_str(),
            scheduled_tasks[0].title.as_str()
        ),
        (goal, goal)
    );
    assert_eq!(
        scheduled_tasks[0].next_due_at.as_deref(),
        Some(in_minutes(&host, 240).as_str())
    );
    assert_eq!(host.proposal(once).await["state"], "accepted");

    // He corrects before accepting: a wrong correction is refused and the proposal stays.
    let shown = host.proposal(&hourly).await;
    assert_eq!(
        line(&shown, "Quand"),
        "Toutes les heures, jusqu’à ce que vous l’arrêtiez ; premier tour 1 h après votre accord"
    );
    let mut edited = shown["edit"].clone();
    edited["every_minutes"] = json!(0);
    let refused = host.correct(&hourly, &shown["shown"], &edited).await;
    assert_eq!(refused.status(), StatusCode::UNPROCESSABLE_ENTITY);
    edited["every_minutes"] = json!(90);
    let accepted = host.correct(&hourly, &shown["shown"], &edited).await;
    assert_eq!(accepted.status(), StatusCode::NO_CONTENT);
    let scheduled_tasks = host.engine.scheduled_tasks(false).unwrap();
    assert_eq!(scheduled_tasks.len(), 2, "{scheduled_tasks:?}");
    let prices = scheduled_tasks.iter().find(|m| m.title == "Prix").unwrap();
    assert_eq!(prices.every_minutes, Some(90));

    // Its instant passed: it can only be accepted corrected.
    host.clock
        .set(std::time::SystemTime::now() + Duration::from_secs(3 * 3600));
    let shown = host.proposal(&dated).await;
    assert!(
        shown["blocked"].as_str().unwrap().starts_with("at: "),
        "{shown}"
    );
    let refused = host.answer(&dated, &shown["shown"], "accept").await;
    assert_eq!(refused.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let mut edited = shown["edit"].clone();
    edited["at"] = json!(in_minutes(&host, 60));
    let accepted = host.correct(&dated, &shown["shown"], &edited).await;
    assert_eq!(accepted.status(), StatusCode::NO_CONTENT);
    assert!(host.proposals().await.is_empty());

    let mut edit = edit_of(&host.definition_of("bosco").await);
    set_group(
        &mut edit,
        "scheduled_tasks",
        false,
        &["scheduled_task_propose", "scheduled_tasks_read"],
    );
    host.save("bosco", &edit).await;
    let id = host.create("bosco").await;
    let requests = host
        .turn_all("bosco", &id, r#"call scheduled_tasks_read {}"#)
        .await;
    assert_eq!(
        scheduled_task_tools(&requests[0]),
        ["scheduled_task_propose", "scheduled_tasks_read"]
    );
    let listed = tool_json(requests.last().unwrap());
    assert_eq!(
        listed["scheduled_tasks"].as_array().unwrap().len(),
        3,
        "{listed}"
    );
    host.personas.close().await;
}

#[path = "../../../tests/common/python.rs"]
mod python;

/// Set in the child process the wrapped-MCP test starts, with the values below.
const MCP_CHILD: &str = "BOSCO_TEST_MCP_CHILD";
const MCP_TOKEN: &str = "mcp-token-never-shown-0003";

// Given this test's own process started with a fake Bosco token, an MCP token and the
//   stdio fixture's tool list in its environment (the parent run starts it again so; no other
//   test's environment is touched), and persona-mcp.json declaring the stdio fixture wrapped in
//   "withnav" by absolute path, the HTTP fixture wrapped with an Authorization header from
//   the environment, and nothing else
// When the owner grants Shopper the stdio server whole and one tool of the HTTP server, and
//   Shopper's model calls them
// Then the catalogue lists both servers' tools; Shopper is offered exactly those grants, Budget
//   none; the stdio server runs and sees neither Bosco's token nor the MCP token; the
//   HTTP server receives the header with the token; neither the token, the fixture's path nor
//   the server's URL appears in the editor's view or in any request to the model
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wrapped_mcp_declarations_reach_stdio_and_authenticated_http_servers() {
    if std::env::var_os(MCP_CHILD).is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "wrapped_mcp_declarations_reach_stdio_and_authenticated_http_servers",
                "--nocapture",
            ])
            .env(MCP_CHILD, "1")
            .env("BOSCO_TELEGRAM_BOT_TOKEN", SENTINEL_TOKEN)
            .env("BOSCO_TEST_MCP_TOKEN", MCP_TOKEN)
            .env("BOSCO_TEST_MCP_TOOLS", r#"["echo","environ"]"#)
            .status()
            .unwrap();
        assert!(status.success(), "the child test failed");
        return;
    }
    let script = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/mcp_server.py"
    );
    let http = support::mcp_server_changing(&[support::SEARCH, support::SIBLING], None).await;
    let declarations = json!({
        "tbird": {"withnav": {"type": "stdio", "command": [python::python(), script],
                              "env": {"TOOL_NAMES": "{env:BOSCO_TEST_MCP_TOOLS}"}}},
        "camofox": {"withnav": {"type": "http", "url": format!("{}/mcp", http.uri()),
                                "headers": {"Authorization": "Bearer {env:BOSCO_TEST_MCP_TOKEN}"}}}
    });
    let model = support::scripted_model().await;
    let host = Host::with_provider(model, Some(declarations)).await;

    let mut edit = edit_of(&host.definition_of("shopper").await);
    edit["mcp"] = json!([
        {"server": "tbird", "whole": true, "tools": []},
        {"server": "camofox", "tools": [support::SEARCH]},
        {"server": "searxng", "tools": [support::SEARCH]}
    ]);
    host.save("shopper", &edit).await;
    let view = host.definition_of("shopper").await;
    let text = view.to_string();
    for hidden in [MCP_TOKEN, script, &http.uri(), "BOSCO_TEST_MCP"] {
        assert!(!text.contains(hidden), "{hidden} in {text}");
    }
    let servers = view["mcp"]["servers"].as_array().unwrap();
    let offered = |id: &str| {
        servers.iter().find(|s| s["id"] == id).unwrap()["offered"]
            .as_array()
            .unwrap()
            .clone()
    };
    assert_eq!(
        offered("tbird"),
        json!(["echo", "environ"]).as_array().unwrap().clone()
    );
    assert!(offered("camofox").contains(&json!(support::SEARCH)));
    // A server a persona was not granted before is connected from the next start.
    let host = host.restart().await;
    // Its stdio process may still be starting: wait until every server settled.
    let shopper = host.personas.roster().persona("shopper").cloned().unwrap();
    host.personas
        .service(&shopper)
        .unwrap()
        .wait_for_mcp()
        .await;

    let id = host.create("shopper").await;
    let requests = host
        .turn_all(
            "shopper",
            &id,
            r#"call mcp__tbird__environ {"text": "BOSCO_TELEGRAM_BOT_TOKEN"}"#,
        )
        .await;
    let mut mcp: Vec<String> = support::offered(&requests[0])
        .into_iter()
        .filter(|t| t.starts_with("mcp__"))
        .collect();
    mcp.sort();
    assert_eq!(
        mcp,
        [
            &format!("mcp__camofox__{}", support::SEARCH),
            "mcp__tbird__echo",
            "mcp__tbird__environ"
        ]
    );
    let result = tool_result(requests.last().unwrap());
    assert!(result.contains(":unset"), "{result}");
    let requests = host
        .turn_all(
            "shopper",
            &id,
            r#"call mcp__tbird__environ {"text": "BOSCO_TEST_MCP_TOKEN"}"#,
        )
        .await;
    let result = tool_result(requests.last().unwrap());
    assert!(result.contains(":unset"), "{result}");

    let before = support::calls(&http).await.len();
    host.turn_all(
        "shopper",
        &id,
        "call mcp__camofox__searxng_web_search chaises",
    )
    .await;
    assert_eq!(support::calls(&http).await[before..], [support::SEARCH]);
    let received = http.received_requests().await.unwrap();
    assert!(
        received.iter().all(|r| r
            .headers
            .get("authorization")
            .is_some_and(|v| v.to_str().unwrap() == format!("Bearer {MCP_TOKEN}"))),
        "every request to the HTTP server carries the header"
    );
    let all = host.provider.received_requests().await.unwrap();
    for request in &all {
        let body = String::from_utf8_lossy(&request.body);
        assert!(
            !body.contains(MCP_TOKEN) && !body.contains(SENTINEL_TOKEN) && !body.contains(script)
        );
    }

    let budget = host.create("budget").await;
    let requests = host.turn_all("budget", &budget, "Bonjour").await;
    assert!(
        !support::offered(&requests[0])
            .iter()
            .any(|t| t.starts_with("mcp__")),
        "Budget's grants are unchanged"
    );
    host.personas.close().await;
}

fn store_secret(dirs: &BoscoDirs, name: &str, value: &str) {
    bosco::secrets::set(&dirs.config_dir, name, value).unwrap();
}

// Given a named secret in Bosco home and a wrapped HTTP MCP declaration whose
// Authorization header names it, with Shopper granted that server's search tool
// When the host restarts and connects Shopper's MCP server
// Then every request to the HTTP server carries the stored value in its header, and no view
//   handed to the owner or the model ever shows it
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_mcp_header_reads_a_named_secret_from_the_store() {
    const SECRET_VALUE: &str = "mcp-secret-value-never-shown-0004";
    let http = support::mcp_server_changing(&[support::SEARCH, support::SIBLING], None).await;
    let model = support::scripted_model().await;
    let host = Host::with_provider(model, None).await;
    store_secret(&host.dirs, "camofox_token", SECRET_VALUE);
    std::fs::write(
        host.dirs.config_dir.join("persona-mcp.json"),
        json!({
            "camofox": {
                "withnav": {
                    "type": "http",
                    "url": format!("{}/mcp", http.uri()),
                    "headers": {"Authorization": "Bearer {secret:camofox_token}"}
                }
            }
        })
        .to_string(),
    )
    .unwrap();
    let mut edit = edit_of(&host.definition_of("shopper").await);
    edit["mcp"] = json!([{"server": "camofox", "tools": [support::SEARCH]}]);
    host.save("shopper", &edit).await;
    let host = host.restart().await;
    let shopper = host.personas.roster().persona("shopper").cloned().unwrap();
    host.personas
        .service(&shopper)
        .unwrap()
        .wait_for_mcp()
        .await;
    let view = host.definition_of("shopper").await;
    assert!(
        !view.to_string().contains(SECRET_VALUE),
        "the definition view never shows the stored value"
    );
    let received = http.received_requests().await.unwrap();
    assert!(!received.is_empty(), "Shopper's MCP server was contacted");
    assert!(
        received.iter().all(|r| r
            .headers
            .get("authorization")
            .is_some_and(|v| v.to_str().unwrap() == format!("Bearer {SECRET_VALUE}"))),
        "every request to the HTTP server carries the stored secret"
    );
    let all = host.provider.received_requests().await.unwrap();
    for request in &all {
        let body = String::from_utf8_lossy(&request.body);
        assert!(!body.contains(SECRET_VALUE));
    }
    host.personas.close().await;
}

/// A fake bot token: never in a message, a file or a request to the model.
const BOT_TOKEN: &str = "123456:fake-bot-token-never-shown";
const OWNER_ID: i64 = 4242;

/// A local fake of the Bot API: `getUpdates` answers whatever `updates` holds, whatever the
/// offset (the channel must skip what it handled), except offset -1, the latest one alone, as
/// the Bot API does; every `sendMessage` is kept, and answers 429 as long as `throttled` says so.
struct FakeBot {
    server: MockServer,
    updates: Arc<std::sync::Mutex<Vec<Value>>>,
    throttled: Arc<std::sync::Mutex<std::collections::VecDeque<u64>>>,
    /// What `getFile` and the file download serve, by `file_id`; any other is gone.
    files: Arc<std::sync::Mutex<std::collections::HashMap<String, Vec<u8>>>>,
    /// The `file_id`s whose download never ends, and those that answer a redirect.
    odd: Arc<std::sync::Mutex<std::collections::HashMap<String, Option<String>>>>,
    /// The `file_id`s whose download takes this long.
    slow: Arc<std::sync::Mutex<std::collections::HashMap<String, Duration>>>,
    /// How many of the next `sendMessage` calls fail for good.
    mute: Arc<std::sync::atomic::AtomicUsize>,
    gone: Arc<std::sync::atomic::AtomicI64>,
}

impl FakeBot {
    async fn start() -> Self {
        let server = MockServer::start().await;
        let updates: Arc<std::sync::Mutex<Vec<Value>>> = Arc::default();
        let throttled: Arc<std::sync::Mutex<std::collections::VecDeque<u64>>> = Arc::default();
        let files: Arc<std::sync::Mutex<std::collections::HashMap<String, Vec<u8>>>> =
            Arc::default();
        let odd: Arc<std::sync::Mutex<std::collections::HashMap<String, Option<String>>>> =
            Arc::default();
        let slow: Arc<std::sync::Mutex<std::collections::HashMap<String, Duration>>> =
            Arc::default();
        let mute: Arc<std::sync::atomic::AtomicUsize> = Arc::default();
        let gone: Arc<std::sync::atomic::AtomicI64> = Arc::default();
        let deleted = Arc::clone(&gone);
        let (served, strange) = (Arc::clone(&files), Arc::clone(&odd));
        let (late, muted) = (Arc::clone(&slow), Arc::clone(&mute));
        Mock::given(method("GET"))
            .respond_with(move |request: &wiremock::Request| {
                let file = request.url.path().rsplit('/').next().unwrap().to_owned();
                let bytes = served.lock().unwrap().get(&file).cloned();
                let answer = ResponseTemplate::new(200).set_body_bytes(bytes.unwrap_or_default());
                match strange.lock().unwrap().get(&file) {
                    Some(Some(to)) => ResponseTemplate::new(302)
                        .insert_header("location", format!("{to}/{file}").as_str()),
                    Some(None) => answer.set_delay(Duration::from_secs(60)),
                    None => match late.lock().unwrap().get(&file) {
                        Some(wait) => answer.set_delay(*wait),
                        None => answer,
                    },
                }
            })
            .mount(&server)
            .await;
        let ids = Arc::new(std::sync::atomic::AtomicI64::new(1));
        let known = Arc::clone(&files);
        let listed = Arc::clone(&updates);
        let scripted = Arc::clone(&throttled);
        Mock::given(method("POST"))
            .respond_with(move |request: &wiremock::Request| {
                if request.url.path().ends_with("/getUpdates") {
                    let body: Value = serde_json::from_slice(&request.body).unwrap();
                    let mut result = listed.lock().unwrap().clone();
                    if body["offset"] == -1 {
                        result = result.split_off(result.len().saturating_sub(1));
                    }
                    ResponseTemplate::new(200).set_body_json(json!({"ok": true, "result": result}))
                } else if let Some(wait) = scripted.lock().unwrap().pop_front() {
                    ResponseTemplate::new(429).set_body_json(json!({
                        "ok": false, "error_code": 429,
                        "description": format!("Too Many Requests: retry after {wait}"),
                        "parameters": {"retry_after": wait}
                    }))
                } else if request.url.path().ends_with("/sendMessage")
                    && muted
                        .try_update(
                            std::sync::atomic::Ordering::SeqCst,
                            std::sync::atomic::Ordering::SeqCst,
                            |left| left.checked_sub(1),
                        )
                        .is_ok()
                {
                    ResponseTemplate::new(403).set_body_json(json!({
                        "ok": false, "error_code": 500, "description": "Internal Server Error"
                    }))
                } else if request.url.path().ends_with("/sendMessage")
                    && serde_json::from_slice::<Value>(&request.body).unwrap()["message_thread_id"]
                        == json!(deleted.load(std::sync::atomic::Ordering::SeqCst))
                {
                    ResponseTemplate::new(400).set_body_json(json!({
                        "ok": false, "error_code": 400,
                        "description": "Bad Request: message thread not found"
                    }))
                } else if request.url.path().ends_with("/getFile") {
                    let body: Value = serde_json::from_slice(&request.body).unwrap();
                    let id = body["file_id"].as_str().unwrap();
                    if known.lock().unwrap().contains_key(id) {
                        ResponseTemplate::new(200).set_body_json(
                            json!({"ok": true, "result": {"file_path": format!("photos/{id}")}}),
                        )
                    } else {
                        ResponseTemplate::new(400).set_body_json(json!({
                            "ok": false, "error_code": 400,
                            "description": "Bad Request: file is temporarily unavailable"
                        }))
                    }
                } else if request.url.path().ends_with("/sendMessage") {
                    let id = ids.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    ResponseTemplate::new(200)
                        .set_body_json(json!({"ok": true, "result": {"message_id": id}}))
                } else {
                    ResponseTemplate::new(200).set_body_json(json!({"ok": true, "result": {}}))
                }
            })
            .mount(&server)
            .await;
        Self {
            server,
            updates,
            throttled,
            files,
            odd,
            slow,
            mute,
            gone,
        }
    }

    /// The download of `file_id` never ends.
    fn stalls(&self, file_id: &str) {
        self.odd.lock().unwrap().insert(file_id.to_owned(), None);
    }

    /// The download of `file_id` answers a redirect to `to`.
    fn redirects(&self, file_id: &str, to: &str) {
        self.odd
            .lock()
            .unwrap()
            .insert(file_id.to_owned(), Some(to.to_owned()));
    }

    /// The download of `file_id` takes `wait`.
    fn slows(&self, file_id: &str, wait: Duration) {
        self.slow.lock().unwrap().insert(file_id.to_owned(), wait);
    }

    /// The next `count` calls of `sendMessage` fail for good.
    fn fails_sends(&self, count: usize) {
        self.mute.store(count, std::sync::atomic::Ordering::SeqCst);
    }

    /// The first `sendMessage` holding `said` is received, then the connection drops unanswered.
    async fn cuts_send(&self, said: &str) {
        self.breaks_send(said)
            .respond_with_err(|_: &wiremock::Request| {
                std::io::Error::from(std::io::ErrorKind::ConnectionReset)
            })
            .up_to_n_times(1)
            .with_priority(1)
            .mount(&self.server)
            .await;
    }

    /// The first `sendMessage` holding `said` is refused for good.
    async fn refuses_send(&self, said: &str) {
        self.breaks_send(said)
            .respond_with(ResponseTemplate::new(400).set_body_json(json!({
                "ok": false, "error_code": 400, "description": "Bad Request: refused"
            })))
            .up_to_n_times(1)
            .with_priority(1)
            .mount(&self.server)
            .await;
    }

    fn breaks_send(&self, said: &str) -> wiremock::MockBuilder {
        Mock::given(method("POST"))
            .and(wiremock::matchers::path_regex("/sendMessage$"))
            .and(wiremock::matchers::body_string_contains(said))
    }

    /// Every call is cut unanswered until the returned flag says false.
    async fn offline(&self) -> Arc<std::sync::atomic::AtomicBool> {
        let off = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let cut = Arc::clone(&off);
        Mock::given(method("POST"))
            .and(move |_: &wiremock::Request| cut.load(std::sync::atomic::Ordering::SeqCst))
            .respond_with_err(|_: &wiremock::Request| {
                std::io::Error::from(std::io::ErrorKind::ConnectionReset)
            })
            .with_priority(1)
            .mount(&self.server)
            .await;
        off
    }

    /// Forum topic `topic` is deleted: what is sent there is refused.
    fn deletes_topic(&self, topic: i64) {
        self.gone.store(topic, std::sync::atomic::Ordering::SeqCst);
    }

    /// Replaces what `getUpdates` answers.
    fn queue(&self, updates: Vec<Value>) {
        *self.updates.lock().unwrap() = updates;
    }

    /// The next `sendMessage` calls answer 429 with these `retry_after` seconds, one each.
    fn throttle(&self, waits: &[u64]) {
        *self.throttled.lock().unwrap() = waits.iter().copied().collect();
    }

    /// How many `getUpdates` it received.
    async fn reads(&self) -> usize {
        let received = self.server.received_requests().await.unwrap();
        let reads = received.iter();
        reads
            .filter(|r| r.url.path().ends_with("/getUpdates"))
            .count()
    }

    /// Every `sendMessage` body, in order, the throttled ones too.
    async fn send_bodies(&self) -> Vec<Value> {
        self.server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|r| r.url.path().ends_with("/sendMessage"))
            .map(|r| serde_json::from_slice(&r.body).unwrap())
            .collect()
    }

    /// Every `sendMessage` received (chat, topic, text), in order, the throttled ones too.
    async fn deliveries(&self) -> Vec<(i64, Option<i64>, String)> {
        self.server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|r| r.url.path().ends_with("/sendMessage"))
            .map(|r| {
                let body: Value = serde_json::from_slice(&r.body).unwrap();
                (
                    body["chat_id"].as_i64().unwrap(),
                    body["message_thread_id"].as_i64(),
                    body["text"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    }

    /// Every text sent to the owner's private chat, in order.
    async fn sent(&self) -> Vec<String> {
        self.deliveries()
            .await
            .into_iter()
            .map(|(chat, topic, text)| {
                assert_eq!((chat, topic), (OWNER_ID, None));
                text
            })
            .collect()
    }

    /// The `offset` of every `getUpdates` request, in order (`null` when absent).
    async fn offsets(&self) -> Vec<Value> {
        self.server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|r| r.url.path().ends_with("/getUpdates"))
            .map(|r| serde_json::from_slice::<Value>(&r.body).unwrap()["offset"].clone())
            .collect()
    }

    async fn requests(&self) -> usize {
        self.server.received_requests().await.unwrap().len()
    }
}

/// Update `id`: a message `text` from user `from` in chat `chat` of `kind`, sent now.
fn update(id: i64, from: i64, chat: i64, kind: &str, text: &str) -> Value {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    json!({"update_id": id, "message": {"message_id": id, "date": now, "text": text,
           "from": {"id": from, "is_bot": false, "first_name": "x"},
           "chat": {"id": chat, "type": kind}}})
}

fn owners(id: i64, text: &str) -> Value {
    update(id, OWNER_ID, OWNER_ID, "private", text)
}

/// The forum supergroup of the deployment this gateway is built for.
const FORUM: i64 = -1_005_630_361_013;

/// Update `id`: `from` writes `text` in the forum, in topic `topic` (the General topic when
/// `None`).
fn forum_update(id: i64, from: i64, topic: Option<i64>, text: &str) -> Value {
    let mut message = update(id, from, FORUM, "supergroup", text);
    if let Some(topic) = topic {
        message["message"]["is_topic_message"] = json!(true);
        message["message"]["message_thread_id"] = json!(topic);
    }
    message
}

/// The owner's private chat and a forum whose topics 3, 5 and 7 are Budget's, Ops' and
/// Shopper's.
fn forum_file() -> Value {
    json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
           "forum": {"chat_id": FORUM, "topics": {"3": "budget", "5": "ops", "7": "shopper"}}})
}

use std::time::SystemTime;

impl Host {
    fn channel(&self, bot: &FakeBot) -> bosco::telegram::TelegramChannel {
        self.personas
            .telegram_at(Some(BOT_TOKEN.into()), &bot.server.uri(), Duration::ZERO)
            .unwrap()
            .expect("telegram.json opts in")
    }

    /// The model requests whose last user message is `text`.
    async fn asked(&self, text: &str) -> usize {
        support::model_requests(&self.provider)
            .await
            .iter()
            .filter(|r| {
                r["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .rev()
                    .find(|m| m["role"] == "user")
                    .is_some_and(|m| m["content"].to_string().contains(text))
            })
            .count()
    }

    fn state(&self) -> Value {
        serde_json::from_slice(
            &std::fs::read(self.dirs.data_dir.join("telegram-state.json")).unwrap(),
        )
        .unwrap()
    }

    /// The private chat's active thread.
    fn thread(&self) -> Option<String> {
        self.state()["followed"]["private"]["session"]
            .as_str()
            .map(str::to_owned)
    }

    /// The active thread of each place, by key: the persona and the session.
    fn threads(&self) -> std::collections::BTreeMap<String, (String, String)> {
        self.state()["followed"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(key, thread)| {
                (
                    key.clone(),
                    (
                        thread["persona"].as_str().unwrap().to_owned(),
                        thread["session"].as_str().unwrap().to_owned(),
                    ),
                )
            })
            .collect()
    }

    fn telegram_file(&self, config: &Value) {
        std::fs::write(
            self.dirs.config_dir.join("telegram.json"),
            config.to_string(),
        )
        .unwrap();
    }

    /// The channel, given the engine to send questions and results from.
    fn notifying_channel(&self, bot: &FakeBot) -> bosco::telegram::TelegramChannel {
        self.channel(bot).with_engine(self.engine.clone())
    }

    /// The conversations `persona` lists, as the web app reads them.
    async fn conversations(&self, persona: &str) -> String {
        json_body(
            self.read(&format!("/api/v1/personas/{persona}/conversations"))
                .await,
        )
        .await
        .to_string()
    }
}

// Given a fake Bot API and a scripted model, and no telegram.json
// When the host builds its Telegram channel, with a token and without
// Then there is none and nothing is asked of the Bot API; with telegram.json but no token the
//   channel is refused, and a malformed file or a chat other than the owner's private one too
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn telegram_is_off_unless_the_owner_opts_in() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    for token in [None, Some(BOT_TOKEN.to_owned())] {
        let channel = host
            .personas
            .telegram_at(token, &bot.server.uri(), Duration::ZERO)
            .unwrap();
        assert!(channel.is_none());
    }
    assert_eq!(bot.requests().await, 0);
    let file = host.dirs.config_dir.join("telegram.json");
    std::fs::write(
        &file,
        json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID}).to_string(),
    )
    .unwrap();
    let refused = host
        .personas
        .telegram_at(None, &bot.server.uri(), Duration::ZERO)
        .unwrap_err();
    assert!(refused.contains("BOSCO_TELEGRAM_BOT_TOKEN"), "{refused}");
    assert!(refused.contains("telegram_bot_token"), "{refused}");
    for bad in [
        json!({"owner_user_id": OWNER_ID}),
        json!({"owner_user_id": OWNER_ID, "forum": {"chat_id": 5}}),
        json!({"owner_user_id": OWNER_ID, "chat_id": -100}),
        json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID, "token": BOT_TOKEN}),
        json!({"owner_user_id": 0, "chat_id": 0}),
    ] {
        std::fs::write(&file, bad.to_string()).unwrap();
        let error = host
            .personas
            .telegram_at(Some(BOT_TOKEN.into()), &bot.server.uri(), Duration::ZERO)
            .unwrap_err();
        assert!(!error.contains(BOT_TOKEN), "{error}");
    }
    // A topic that names a persona this host does not run is refused, saying which and what
    // runs; mail extraction is never a conversation partner.
    for unknown in ["comptable", "mail-extraction"] {
        let mut file = forum_file();
        file["forum"]["topics"]["5"] = json!(unknown);
        host.telegram_file(&file);
        let error = host
            .personas
            .telegram_at(Some(BOT_TOKEN.into()), &bot.server.uri(), Duration::ZERO)
            .unwrap_err();
        assert!(error.contains(unknown), "{error}");
        assert!(
            error.contains("topic 5") && error.contains("bosco"),
            "{error}"
        );
        assert!(!error.contains(BOT_TOKEN), "{error}");
    }
    host.telegram_file(&forum_file());
    assert!(
        host.personas
            .telegram_at(Some(BOT_TOKEN.into()), &bot.server.uri(), Duration::ZERO)
            .unwrap()
            .is_some()
    );
    assert_eq!(bot.requests().await, 0);
    host.personas.close().await;
}

// Given telegram.json opting the owner in, a token, and a refused BOSCO_TELEGRAM_API value
// When the host builds its Telegram channel
// Then it refuses to start naming the variable and saying only a loopback http address is
//   accepted, without echoing the token; a loopback override is accepted with nothing requested
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bot_api_override_off_loopback_refuses_to_start() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID}));
    for bad in [
        "http://example.com:9",
        "https://api.telegram.org",
        "http://127.0.0.1.example.com:9",
    ] {
        let refused = host
            .personas
            .telegram(Some(BOT_TOKEN.into()), Some(bad.into()))
            .unwrap_err();
        assert!(refused.contains("BOSCO_TELEGRAM_API"), "{bad}: {refused}");
        assert!(
            refused.contains("loopback http address"),
            "{bad}: {refused}"
        );
        assert!(!refused.contains(BOT_TOKEN), "{bad}: {refused}");
    }
    {
        use std::os::unix::ffi::OsStringExt;
        let refused = host
            .personas
            .telegram(
                Some(BOT_TOKEN.into()),
                Some(std::ffi::OsString::from_vec(vec![0xff])),
            )
            .unwrap_err();
        assert!(refused.contains("BOSCO_TELEGRAM_API"), "{refused}");
        assert!(refused.contains("loopback http address"), "{refused}");
        assert!(!refused.contains(BOT_TOKEN), "{refused}");
    }
    assert!(
        host.personas
            .telegram(Some(BOT_TOKEN.into()), Some(bot.server.uri().into()))
            .unwrap()
            .is_some()
    );
    assert_eq!(bot.requests().await, 0);
    host.personas.close().await;
}

// Given a paired owner on Telegram
// When Bosco draws its answer
// Then he reads who composed it, the drawing as text and who gave its figures, then, in a
//   message of its own, what Bosco says
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_drawn_answer_is_read_as_text_on_telegram() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    std::fs::write(
        host.dirs.config_dir.join("telegram.json"),
        json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID}).to_string(),
    )
    .unwrap();
    assert_eq!(host.channel(&bot).poll_once().await.unwrap(), 0);
    let drawing = json!({"title": "Courses", "summary": "Stables.", "blocks": [{"type": "chart", "kind": "bar", "unit": "€",
        "x": ["octobre", "novembre"], "series": [{"name": "Courses", "y": [412.3, 398]}]}]});
    bot.queue(vec![owners(1, &format!("call display {drawing}"))]);
    assert_eq!(host.channel(&bot).poll_once().await.unwrap(), 1);
    let sent = bot.sent().await;
    assert_eq!(sent.len(), 2, "{sent:?}");
    let text = sent[0].replace(['\u{a0}', '\u{202f}'], " ");
    assert_eq!(
        text,
        "Réponse composée par Bosco, mock/mock-model\n\nCourses\nStables.\n\n• octobre : 412,30 €\n• novembre : 398 €\n(donné par le modèle, non vérifié par Bosco)"
    );
    assert_eq!(sent[1], "done");
    host.personas.close().await;
}

// Given telegram.json naming the owner's private chat, a fake Bot API holding 150 messages that
//   waited before the first start (more than one page), and a scripted model
// When the channel polls: the backlog; a first fresh message; then messages from another user,
//   a group, a forwarded message, a bot, an old one sent again and the owner; the same updates
//   again; after a host restart; /new; and a message Bosco answers with a call that
//   waits on the owner's question, then "oui"
// Then the first request asks for offset -1 and the whole backlog is skipped, the fresh message
//   alone reaching Bosco; only the owner's message reaches it and only it is
//   answered; nothing is handled twice, across the restart too, where the thread goes on; /new
//   closes the thread, which the web app lists and continues, and the next message starts
//   another; "oui" answers no question: it is delivered and the question set aside; the token is in no
//   message, state file or model request
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owner_talks_to_the_bosco_from_telegram() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    std::fs::write(
        host.dirs.config_dir.join("telegram.json"),
        json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID}).to_string(),
    )
    .unwrap();
    // A pending queue longer than one page: the first start asks for its end alone and
    // confirms past it, so none of it runs, the oldest included.
    let backlog: Vec<Value> = (1..=150)
        .map(|n| owners(n, &format!("Ancien {n:03}")))
        .collect();
    bot.queue(backlog.clone());
    assert_eq!(host.channel(&bot).poll_once().await.unwrap(), 0);
    assert_eq!(bot.offsets().await, [json!(-1)]);
    let mut queued = backlog.clone();
    queued.push(owners(151, "Premier message frais"));
    bot.queue(queued);
    assert_eq!(host.channel(&bot).poll_once().await.unwrap(), 1);
    assert_eq!(bot.offsets().await[1], json!(151));
    assert_eq!(host.asked("Ancien").await, 0, "no pending message runs");
    assert_eq!(host.asked("Premier message frais").await, 1);
    assert_eq!(bot.sent().await, ["done"]);

    let mut forwarded = owners(205, "Transféré");
    forwarded["message"]["forward_date"] = json!(1);
    let mut robot = owners(206, "Robot");
    robot["message"]["from"]["is_bot"] = json!(true);
    let batch = vec![
        owners(5, "Ancien 005"),
        update(203, 999, 999, "private", "Intrus"),
        update(204, OWNER_ID, -500, "group", "Groupe"),
        forwarded,
        robot,
        owners(207, "Bonjour Telegram"),
    ];
    bot.queue(batch.clone());
    assert_eq!(host.channel(&bot).poll_once().await.unwrap(), 1);
    for ignored in ["Ancien", "Intrus", "Groupe", "Transféré", "Robot"] {
        assert_eq!(host.asked(ignored).await, 0, "{ignored}");
    }
    assert_eq!(host.asked("Bonjour Telegram").await, 1);
    assert_eq!(bot.sent().await, ["done", "done"]);
    let thread = host.thread().expect("a thread");
    assert_eq!(
        host.channel(&bot).poll_once().await.unwrap(),
        0,
        "handled once"
    );

    let host = host.restart().await;
    assert_eq!(host.channel(&bot).poll_once().await.unwrap(), 0);
    bot.queue(vec![owners(208, "Encore moi")]);
    assert_eq!(host.channel(&bot).poll_once().await.unwrap(), 1);
    assert_eq!(
        host.thread().as_deref(),
        Some(thread.as_str()),
        "the thread goes on"
    );
    assert_eq!(bot.sent().await.len(), 3);

    let mut old = owners(209, "Message en retard");
    old["message"]["date"] = json!(old["message"]["date"].as_u64().unwrap() - 3600);
    bot.queue(vec![old]);
    assert_eq!(
        host.channel(&bot).poll_once().await.unwrap(),
        0,
        "a stale message waits no answer"
    );
    assert_eq!(host.asked("Message en retard").await, 0);
    bot.queue(vec![owners(213, "/new")]);
    host.channel(&bot).poll_once().await.unwrap();
    assert_eq!(host.thread(), None);
    assert!(
        bot.sent()
            .await
            .last()
            .unwrap()
            .starts_with("Conversation closed")
    );
    let listed = json_body(host.read("/api/v1/personas/bosco/conversations").await).await;
    assert!(listed.to_string().contains(&thread), "{listed}");
    // The web app resumes it, as any stopped conversation, and continues it.
    let resumed = host
        .owner(
            "POST",
            "/api/v1/personas/bosco/conversations",
            &json!({"resume": thread}),
        )
        .await;
    assert_eq!(resumed.status(), StatusCode::OK);
    let web = host.turn_all("bosco", &thread, "Suite dans le web").await;
    assert!(!web.is_empty());
    bot.queue(vec![owners(214, "Nouveau départ")]);
    host.channel(&bot).poll_once().await.unwrap();
    let fresh = host.thread().unwrap();
    assert_ne!(fresh, thread);

    bot.queue(vec![owners(
        215,
        r#"call task_create {"title": "Payer EDF", "category": "factures"}"#,
    )]);
    host.channel(&bot).poll_once().await.unwrap();
    let waiting = bot.sent().await.last().unwrap().clone();
    assert!(waiting.contains("demande à créer une tâche"), "{waiting}");
    bot.queue(vec![owners(216, "oui")]);
    host.channel(&bot).poll_once().await.unwrap();
    assert_eq!(bot.sent().await.last().unwrap(), "done");
    assert_eq!(host.asked("oui").await, 1);
    let found = host.personas.roster().persona("bosco").cloned().unwrap();
    let summary = host
        .personas
        .service(&found)
        .unwrap()
        .session_summary(fresh.parse().unwrap())
        .await
        .unwrap();
    assert_eq!(summary.actor_state, "idle", "the question is set aside");

    let state = std::fs::read_to_string(host.dirs.data_dir.join("telegram-state.json")).unwrap();
    assert!(!state.contains(BOT_TOKEN), "{state}");
    for text in bot.sent().await {
        assert!(!text.contains(BOT_TOKEN));
    }
    for request in host.provider.received_requests().await.unwrap() {
        assert!(!String::from_utf8_lossy(&request.body).contains("fake-bot-token"));
    }
    host.personas.close().await;
}

use tokio::task::JoinSet;

/// What the model answers a plain message: one `sendMessage` to `chat`, in `topic` when given.
fn done(chat: i64, topic: Option<i64>) -> (i64, Option<i64>, String) {
    (chat, topic, "done".to_owned())
}

// Given an answer longer than one Telegram message, holding a link
// When it is sent to a forum topic
// Then every part stays in the topic and asks for no link preview
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_long_answer_asks_for_no_link_preview_on_any_part() {
    let bot = FakeBot::start().await;
    let provider = MockServer::start().await;
    let long = format!("https://example.com/ {}", "x".repeat(4500));
    Mock::given(method("POST"))
        .respond_with(support::text(&long))
        .mount(&provider)
        .await;
    let host = Host::with_provider(provider, None).await;
    host.telegram_file(&forum_file());
    assert_eq!(host.channel(&bot).poll_once().await.unwrap(), 0);
    bot.queue(vec![forum_update(100, OWNER_ID, Some(3), "Long")]);
    assert_eq!(host.channel(&bot).poll_once().await.unwrap(), 1);

    let parts = bot.send_bodies().await;
    assert_eq!(parts.len(), 2);
    for part in &parts {
        assert_eq!(part["message_thread_id"], json!(3));
        assert_eq!(part["link_preview_options"], json!({"is_disabled": true}));
    }
    let sent: String = parts.iter().filter_map(|p| p["text"].as_str()).collect();
    assert_eq!(sent, long);
    host.personas.close().await;
}

// Given the owner's private chat and a forum whose topics 3, 5 and 7 are Budget's, Ops' and
//   Shopper's, a fake Bot API and a scripted model
// When the owner writes in topics 3 and 7, in the General topic and in the private chat, while
//   an undeclared topic, another user in the forum, a forwarded message, a stranger's private
//   message and another group write too; then in topic 3 again and as a reply in General;
//   /new in topic 3; a new message there; and, after a restart, one in topic 5
// Then each message reaches its place's persona and is answered in its topic; each place has a
//   thread of its own (the private chat's and General's, both Bosco's, are two); the
//   ignored ones reach no model and get no answer; topic 3's thread goes on; a reply in General
//   is not taken for the topic of the message it answers; /new closes only its own thread,
//   which the web app still lists, and the next message there starts another; nothing is
//   handled twice across the restart; the token is in no state file or message
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_forum_topic_talks_to_its_persona_in_a_thread_of_its_own() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&forum_file());
    assert_eq!(host.channel(&bot).poll_once().await.unwrap(), 0);

    let mut forwarded = forum_update(106, OWNER_ID, Some(3), "Transféré du forum");
    forwarded["message"]["forward_date"] = json!(1);
    bot.queue(vec![
        forum_update(100, OWNER_ID, Some(3), "Budget un"),
        forum_update(101, OWNER_ID, Some(7), "Shopper un"),
        forum_update(102, OWNER_ID, None, "General un"),
        forum_update(103, OWNER_ID, Some(9), "Topic inconnu"),
        forum_update(104, 999, Some(3), "Intrus du forum"),
        forwarded,
        owners(107, "Privé un"),
        update(108, 999, 999, "private", "Intrus privé"),
        update(109, OWNER_ID, -500, "supergroup", "Autre groupe"),
    ]);
    assert_eq!(host.channel(&bot).poll_once().await.unwrap(), 4);
    for ignored in ["Topic inconnu", "Intrus", "Transféré", "Autre groupe"] {
        assert_eq!(host.asked(ignored).await, 0, "{ignored}");
    }
    for answered in ["Budget un", "Shopper un", "General un", "Privé un"] {
        assert_eq!(host.asked(answered).await, 1, "{answered}");
    }
    let mut delivered = bot.deliveries().await;
    delivered.sort();
    assert_eq!(
        delivered,
        [
            done(FORUM, None),
            done(FORUM, Some(3)),
            done(FORUM, Some(7)),
            done(OWNER_ID, None)
        ]
    );
    let threads = host.threads();
    assert_eq!(
        threads.keys().map(String::as_str).collect::<Vec<_>>(),
        ["forum:general", "forum:topic:3", "forum:topic:7", "private"]
    );
    let persona_of = |key: &str| threads[key].0.as_str();
    assert_eq!(persona_of("forum:topic:3"), "budget");
    assert_eq!(persona_of("forum:topic:7"), "shopper");
    assert_eq!(persona_of("forum:general"), "bosco");
    assert_eq!(persona_of("private"), "bosco");
    let session = |key: &str| threads[key].1.clone();
    assert_ne!(session("forum:general"), session("private"));
    let (budget, shopper, bosco) = (
        host.conversations("budget").await,
        host.conversations("shopper").await,
        host.conversations("bosco").await,
    );
    assert!(budget.contains(&session("forum:topic:3")), "{budget}");
    assert!(!budget.contains(&session("forum:topic:7")));
    assert!(shopper.contains(&session("forum:topic:7")), "{shopper}");
    for key in ["forum:general", "private"] {
        assert!(bosco.contains(&session(key)), "{key}: {bosco}");
    }
    assert!(!bosco.contains(&session("forum:topic:3")));

    let mut in_general = forum_update(121, OWNER_ID, None, "Réponse dans General");
    in_general["message"]["message_thread_id"] = json!(5);
    bot.queue(vec![
        forum_update(120, OWNER_ID, Some(3), "Budget deux"),
        in_general,
    ]);
    assert_eq!(host.channel(&bot).poll_once().await.unwrap(), 2);
    assert_eq!(host.asked("Budget deux").await, 1);
    assert_eq!(host.asked("Réponse dans General").await, 1);
    let after = host.threads();
    assert_eq!(after["forum:topic:3"].1, session("forum:topic:3"));
    assert_eq!(after["forum:general"].1, session("forum:general"));
    assert!(
        !after.contains_key("forum:topic:5"),
        "no thread for a reply"
    );
    let delivered = bot.deliveries().await;
    assert_eq!(delivered.len(), 6);
    assert_eq!(delivered[4..].iter().filter(|d| d.1 == Some(3)).count(), 1);
    assert_eq!(delivered[4..].iter().filter(|d| d.1.is_none()).count(), 1);

    bot.queue(vec![forum_update(130, OWNER_ID, Some(3), "/new")]);
    assert_eq!(host.channel(&bot).poll_once().await.unwrap(), 1);
    let closed = bot.deliveries().await.pop().unwrap();
    assert_eq!((closed.0, closed.1), (FORUM, Some(3)));
    assert!(closed.2.starts_with("Conversation closed"), "{}", closed.2);
    let threads = host.threads();
    assert!(!threads.contains_key("forum:topic:3"));
    for kept in ["forum:general", "forum:topic:7", "private"] {
        assert!(threads.contains_key(kept), "{kept}");
    }
    assert!(
        host.conversations("budget")
            .await
            .contains(&session("forum:topic:3")),
        "the closed thread stays in the web app"
    );
    bot.queue(vec![forum_update(131, OWNER_ID, Some(3), "Budget trois")]);
    assert_eq!(host.channel(&bot).poll_once().await.unwrap(), 1);
    assert_ne!(host.threads()["forum:topic:3"].1, session("forum:topic:3"));

    let host = host.restart().await;
    assert_eq!(
        host.channel(&bot).poll_once().await.unwrap(),
        0,
        "handled once"
    );
    assert_eq!(
        host.asked("Budget trois").await,
        1,
        "no second model call after the restart"
    );
    bot.queue(vec![forum_update(140, OWNER_ID, Some(5), "Ops un")]);
    assert_eq!(host.channel(&bot).poll_once().await.unwrap(), 1);
    assert_eq!(host.threads()["forum:topic:5"].0, "ops");

    let state = std::fs::read_to_string(host.dirs.data_dir.join("telegram-state.json")).unwrap();
    assert!(!state.contains(BOT_TOKEN), "{state}");
    for (_, _, text) in bot.deliveries().await {
        assert!(!text.contains(BOT_TOKEN));
    }
    host.personas.close().await;
}

// Given a model slow enough that a turn is still running when the owner writes again
// When the owner writes in topic 3, and while that turn runs writes in topic 3 again and in
//   topic 5
// Then the channel reads on while the turn runs (it is not stuck behind it); the second message
//   of topic 3 waits its turn in the conversation, as on the page; every answer comes, in its
//   topic
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_running_turn_never_leaves_the_channel_deaf() {
    let provider = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(reply().set_delay(Duration::from_millis(1500)))
        .mount(&provider)
        .await;
    let bot = FakeBot::start().await;
    let host = Host::with_provider(provider, None).await;
    host.telegram_file(&forum_file());
    let channel = host.channel(&bot);
    channel.poll_once().await.unwrap();

    bot.queue(vec![forum_update(10, OWNER_ID, Some(3), "Long un")]);
    let mut jobs = JoinSet::new();
    let started = std::time::Instant::now();
    assert_eq!(channel.poll_detached(&mut jobs).await.unwrap(), 1);
    assert!(
        started.elapsed() < Duration::from_millis(1000),
        "the channel waited for the turn"
    );
    bot.queue(vec![
        forum_update(11, OWNER_ID, Some(3), "Long deux"),
        forum_update(12, OWNER_ID, Some(5), "Autre topic"),
    ]);
    assert_eq!(channel.poll_detached(&mut jobs).await.unwrap(), 2);
    assert!(bot.deliveries().await.is_empty(), "no turn has ended");
    channel.poll_once().await.unwrap();

    let delivered = bot.deliveries().await;
    let in_topic = |topic: i64| -> Vec<&str> {
        delivered
            .iter()
            .filter(|d| d.1 == Some(topic))
            .map(|d| d.2.as_str())
            .collect()
    };
    let three = in_topic(3);
    assert_eq!(three, ["Noté.", "Noté."]);
    assert_eq!(in_topic(5), ["Noté."]);
    assert_eq!(host.asked("Long deux").await, 1);
    assert_eq!(host.asked("Autre topic").await, 1);
    host.personas.close().await;
}

// Given the owner's private chat and a fake Bot API that refuses sendMessage with 429
// When one answer is refused twice and then accepted; one is refused three times; one is
//   accepted at once; and one is refused with a wait of an hour
// Then the first is delivered after two retries, the second is kept after three attempts and
//   leaves before the third, its turn not run again, and the last is not retried at once or
//   waited for; the channel stays in step: every message was read once and answered once
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_throttled_answer_is_retried_a_few_times_and_then_kept() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID}));
    host.channel(&bot).poll_once().await.unwrap();

    bot.throttle(&[0, 0]);
    bot.queue(vec![owners(10, "Un")]);
    assert_eq!(host.channel(&bot).poll_once().await.unwrap(), 1);
    assert_eq!(bot.sent().await.len(), 3, "two refusals, then delivered");

    bot.throttle(&[0, 0, 0]);
    bot.queue(vec![owners(11, "Deux")]);
    assert_eq!(host.channel(&bot).poll_once().await.unwrap(), 1);
    assert_eq!(bot.sent().await.len(), 6, "three attempts, then kept");
    assert_eq!(host.asked("Deux").await, 1, "the turn ran once");

    bot.queue(vec![owners(12, "Trois")]);
    assert_eq!(host.channel(&bot).poll_once().await.unwrap(), 1);
    assert_eq!(bot.sent().await.len(), 8, "the kept answer, then this one");

    bot.throttle(&[3600]);
    bot.queue(vec![owners(13, "Quatre")]);
    let polled = tokio::time::timeout(Duration::from_secs(10), host.channel(&bot).poll_once())
        .await
        .expect("a long wait is not waited for");
    assert_eq!(polled.unwrap(), 1);
    assert_eq!(bot.sent().await.len(), 9, "one attempt");

    for text in ["Un", "Deux", "Trois", "Quatre"] {
        assert_eq!(host.asked(text).await, 1, "{text}");
    }
    let state = std::fs::read_to_string(host.dirs.data_dir.join("telegram-state.json")).unwrap();
    assert!(!state.contains(BOT_TOKEN));
    host.personas.close().await;
}

/// A workflow whose `ask` step parks a run behind a question.
fn ask_workflow(id: &str) -> Value {
    let ask = json!({
        "context": "event.payload.text",
        "options": ["keep", "drop"],
        "on_answer": {
            "keep": [{"id": "kept", "output": {"chosen": "True"}}],
            "drop": [{"id": "dropped", "output": {"chosen": "False"}}]
        },
        "on_refused": [{"id": "refused", "output": {"chosen": "False"}}]
    });
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget", "mode": "parallel",
        "sensitivity": "private", "inputs": [], "subscribe": [{"event": "owner.note@1"}],
        "ask_on_telegram": true,
        "limits": {"allowance_s": 60}, "outputs": {"chosen": {"type": "boolean"}},
        "steps": [{"id": "which", "ask": ask}]
    })
}

impl Host {
    /// Proposes `workflow` and accepts it, as the owner does.
    async fn activate(&self, workflow: &Value) {
        let bosco_engine::Proposal::Proposed { proposal, .. } = self
            .engine
            .propose_workflow(serde_json::to_vec(workflow).unwrap())
            .await
            .unwrap()
        else {
            panic!("the workflow is refused");
        };
        let accepted = self.engine.accept_definition(&proposal, Vec::new()).await;
        accepted.unwrap().unwrap();
    }

    /// Runs one owner's note for `workflow` and returns its id and final state.
    async fn note_state(&self, workflow: &str, reference: &str, text: &str) -> (String, String) {
        let submitted = self
            .engine
            .run_owner_note(workflow, reference, text, None)
            .await
            .unwrap();
        let bosco_engine::NoteSubmitted::Started(run) = submitted else {
            panic!("not started: {submitted:?}");
        };
        (run.run_id, run.state.unwrap_or_default())
    }
}

// Given a run that waits at its question
// When the owner reads the list, answers, then answers again
// Then he is told what his answer does, then that the question no longer waits
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workflows_question_is_listed_and_answered_once() {
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.activate(&ask_workflow("choix")).await;
    let (run, _) = host.note_state("choix", "n-1", "Garder ?").await;
    let mut waiting = Value::Null;
    for _ in 0..400 {
        let list = json_body(host.read("/api/v1/questions").await).await;
        if list["items"][0].is_object() {
            waiting = list["items"][0].clone();
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(waiting["kind"], "run", "{waiting}");
    assert_eq!(waiting["from"], "choix");
    assert_eq!(waiting["text"], "Étape which : keep ou drop");
    assert_eq!(waiting["detail"]["subject"]["run_id"], run.as_str());

    let path = format!("/api/v1/questions/{}", waiting["id"].as_str().unwrap());
    let body = json!({"reply": "option", "option": "keep"});
    let response = host.owner("POST", &path, &body).await;
    assert_eq!(response.status(), StatusCode::OK);
    let said = json_body(response).await["said"].to_string();
    assert!(said.contains("Réponse enregistrée"), "{said}");
    let response = host.owner("POST", &path, &json!({"reply": "ignore"})).await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let refused = json_body(response).await;
    assert_eq!(refused["code"], "question_gone", "{refused}");
    let list = json_body(host.read("/api/v1/questions").await).await;
    assert_eq!(list["items"], json!([]));
    host.personas.close().await;
}

// Given a workflow whose definition gives no right to write to him on Telegram
// When its run asks its question
// Then nothing leaves for Telegram and the question waits on Aujourd'hui
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_stays_on_the_page_without_the_right_to_telegram() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID}));
    let mut quiet = ask_workflow("choix");
    quiet.as_object_mut().unwrap().remove("ask_on_telegram");
    host.activate(&quiet).await;
    let (run, state) = host.note_state("choix", "n-1", "Garder ?").await;
    assert_eq!(state, "waiting", "{run}");
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(bot.send_bodies().await, Vec::<Value>::new());
    let list = json_body(host.read("/api/v1/questions").await).await;
    assert_eq!(list["items"][0]["kind"], "run", "{list}");
    host.personas.close().await;
}

// Given a serving channel that no longer reaches Telegram
// When a task whose result was asked for ends meanwhile, then Telegram answers again
// Then the result arrives
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_result_ready_while_telegram_is_unreachable_arrives_later() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID}));
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let offline = bot.offline().await;
    let channel = host.notifying_channel(&bot);
    let channel = channel.with_retry_pause(Duration::from_millis(50));
    let reads = bot.reads().await;
    let running = tokio::spawn(channel.run());
    let id = host.budget_todo_marked("Compte", true).await;
    host.finish_manual_task_with(&id, 0, "TOUT-EST-LA").await;
    // A second read is made: what follows a failed one is over.
    for _ in 0..400 {
        if bot.reads().await >= reads + 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(bot.reads().await >= reads + 2, "no second read");
    let before = bot.send_bodies().await.len();
    offline.store(false, std::sync::atomic::Ordering::SeqCst);
    for _ in 0..400 {
        if bot.send_bodies().await.len() > before {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let sent = bot.send_bodies().await;
    assert!(sent.len() > before, "the result never left: {sent:?}");
    assert!(sent[before].to_string().contains("TOUT-EST-LA"), "{sent:?}");
    running.abort();
    host.personas.close().await;
}

// Given three task results ready at once
// When the connection drops under the first
// Then the two others still leave, and the first, which may have reached him, is not sent again
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_lost_message_does_not_hold_back_the_others() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID}));
    host.notifying_channel(&bot).poll_once().await.unwrap();
    for n in 1..=3 {
        let id = host.budget_todo_marked(&format!("Compte {n}"), true).await;
        host.finish_manual_task_with(&id, 0, &format!("REPONSE-{n}"))
            .await;
    }
    bot.cuts_send("REPONSE-1").await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let sent = bot.sent().await;
    assert_eq!(sent.len(), 3, "{sent:?}");
    assert!(sent[1].contains("REPONSE-2"), "{sent:?}");
    assert!(sent[2].contains("REPONSE-3"), "{sent:?}");
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(bot.sent().await.len(), 3);
    host.personas.close().await;
}

// Given two task results due and a Bot API that takes neither yet
// When the channel polls again once it does
// Then each arrives, once
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_result_that_never_left_is_sent_later() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID}));
    host.notifying_channel(&bot).poll_once().await.unwrap();
    for n in 1..=2 {
        let id = host.budget_todo_marked(&format!("Compte {n}"), true).await;
        host.finish_manual_task_with(&id, 0, &format!("REPONSE-{n}"))
            .await;
    }

    // Longer than a sender waits: it gives up at once.
    bot.throttle(&[3600; 2]);
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(bot.sent().await.len(), 2, "each was tried");
    host.notifying_channel(&bot).poll_once().await.unwrap();
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let sent = bot.sent().await;
    assert_eq!(sent.len(), 4, "{sent:?}");
    assert_eq!(sent[..2], sent[2..]);
    host.personas.close().await;
}

// Given a question waiting on the owner
// When Telegram refuses it, or the connection drops under it
// Then it is not sent again: it would be refused again, or it may have reached him
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_or_cut_ask_question_is_not_sent_again() {
    for cut in [false, true] {
        let bot = FakeBot::start().await;
        let host = Host::with_provider(support::scripted_model().await, None).await;
        host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID}));
        host.activate(&ask_workflow("choix")).await;
        let (run_id, state) = host.note_state("choix", "R-1", "que faire ?").await;
        assert_eq!(state, "waiting", "{run_id}");
        if cut {
            bot.cuts_send("que faire").await;
        } else {
            bot.refuses_send("que faire").await;
        }
        let channel = host.notifying_channel(&bot);
        channel.poll_once().await.unwrap();
        assert_eq!(bot.send_bodies().await.len(), 1, "it was tried");
        channel.poll_once().await.unwrap();
        assert_eq!(bot.send_bodies().await.len(), 1, "cut: {cut}");
        host.personas.close().await;
    }
}

impl Host {
    /// A todo task `title` for `persona`, created by the owner; its id.
    async fn todo_for(&self, persona: &str, title: &str) -> String {
        self.engine
            .create_owner_task(
                bosco_engine::NewTask {
                    title: title.into(),
                    description: "secret description".into(),
                    category: "test".into(),
                    due_at: None,
                    assignee: format!("persona:{persona}"),
                    result_request: true,
                },
                SystemTime::now(),
            )
            .await
            .unwrap()
            .item
            .id
    }

    /// The board starts the oldest todo task of `persona`, its conversation opens and it ends done:
    /// what a real automatic task leaves in the engine. Returns its id.
    async fn run_next_board_task(&self, persona: &str) -> String {
        let minute = Duration::from_secs(60);
        let (lock, started) = self
            .engine
            .claim_auto_task(&[persona.to_owned()], 1, 1, 1000, "attempt", minute)
            .await
            .unwrap()
            .expect("an automatic task is claimed");
        let id = started.task.item.id;
        let opened = self
            .engine
            .open_delegation_attempt(&id, started.generation, &lock, "session")
            .await;
        assert!(opened.unwrap());
        self.clock.advance(Duration::from_secs(1));
        self.finish_board_task(&id, &lock, started.generation, "private")
            .await;
        id
    }

    /// `count` tasks of Budget the board started and that ended.
    async fn ended_board_tasks(&self, count: usize) {
        for index in 0..count {
            self.todo_for("budget", &format!("Newer {index}")).await;
            self.run_next_board_task("budget").await;
        }
    }

    /// The channel that has looked for results since before any task ended.
    fn already_looking(&self) {
        self.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID}));
        let state = json!({"offset": 0, "results_sent": []});
        let file = self.dirs.data_dir.join("telegram-state.json");
        std::fs::write(file, state.to_string()).unwrap();
    }
}

// Given a task created before fifty-one others, which the board ran and the channel sent
// When the board starts the older one and it ends
// Then its result is sent, once
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_old_task_that_ends_after_fifty_newer_ones_is_sent_once() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.already_looking();
    let old = host.todo_for("bosco", "Oldest").await;
    for _ in 0..3 {
        host.ended_board_tasks(17).await;
        host.notifying_channel(&bot).poll_once().await.unwrap();
    }
    assert_eq!(bot.sent().await.len(), 51);
    assert_eq!(host.run_next_board_task("bosco").await, old);
    for _ in 0..2 {
        host.notifying_channel(&bot).poll_once().await.unwrap();
    }
    let sent = bot.sent().await;
    assert_eq!(sent.len(), 52, "{:?}", &sent[51..]);
    assert!(sent[51].contains("Oldest"), "{}", sent[51]);
    host.personas.close().await;
}

// Given a channel that sent a result
// When it polls again and nothing happened
// Then its state file is not written again
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_poll_where_nothing_happened_leaves_the_state_file_alone() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.already_looking();
    host.ended_board_tasks(1).await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(bot.sent().await.len(), 1);
    let file = host.dirs.data_dir.join("telegram-state.json");
    let written = || std::fs::metadata(&file).unwrap().modified().unwrap();
    let before = written();
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(written(), before);
    host.personas.close().await;
}

// Given more results sent than the state keeps the keys of
// When the channel polls again and nothing has ended since
// Then none is sent a second time
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_result_the_state_no_longer_keeps_is_not_sent_again() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.already_looking();
    for _ in 0..11 {
        host.ended_board_tasks(50).await;
        host.notifying_channel(&bot).poll_once().await.unwrap();
    }
    for _ in 0..2 {
        host.notifying_channel(&bot).poll_once().await.unwrap();
    }
    assert_eq!(host.state()["results_sent"].as_array().unwrap().len(), 500);
    let sent = bot.sent().await;
    assert_eq!(sent.len(), 550, "{:?}", sent.last());
    host.personas.close().await;
}

// Given sixty tasks that ended before the channel ever looked
// When the channel starts and polls again
// Then none of their results is sent
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn results_from_before_the_first_look_are_never_sent() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID}));
    host.ended_board_tasks(60).await;
    for _ in 0..2 {
        host.notifying_channel(&bot).poll_once().await.unwrap();
    }
    assert!(bot.sent().await.is_empty());
    host.personas.close().await;
}

// Given a persona task interrupted with a write in doubt, and another with only a read
// When the owner reads each task
// Then the first names the tool, the attempt, the conversation and the incident, the second is
//   stopped with nothing in doubt, and an anonymous read is refused
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_task_read_tells_a_stopped_attempt_from_an_unknown_outcome() {
    let host = Host::with_provider(support::scripted_model().await, None).await;
    let engine = &host.engine;
    let interrupted = |session: &'static str, tool: &'static str, read_only: bool| async move {
        let started = engine
            .start_delegated_task(
                "bosco",
                bosco_engine::NewTask {
                    title: session.into(),
                    description: "Check the external order".into(),
                    category: "delegation".into(),
                    due_at: None,
                    assignee: "persona:shopper".into(),
                    result_request: false,
                },
                session,
                std::time::Duration::from_secs(60),
                SystemTime::now(),
            )
            .await
            .unwrap();
        let id = started.task.item.id.clone();
        assert!(
            engine
                .open_delegation_attempt(&id, started.generation, session, session)
                .await
                .unwrap()
        );
        assert!(
            engine
                .record_attempt_call_dispatched(&id, started.generation, "call-1", tool, read_only)
                .await
                .unwrap()
        );
        id
    };
    let unknown = interrupted("session-a", "order", false).await;
    let stopped = interrupted("session-b", "read", true).await;
    assert_eq!(engine.fail_interrupted_delegations().await.unwrap(), 2);

    let task = host.task_detail(&unknown).await;
    assert_eq!(
        task["interruption"],
        json!({
            "attempt": 1,
            "outcome": "outcome_unknown",
            "uncertain_calls": [{"tool": "order", "call_id": "call-1"}],
            "incident_id": format!("persona-attempt:{unknown}:1")
        }),
        "{task}"
    );
    let task = host.task_detail(&stopped).await;
    assert_eq!(
        task["interruption"],
        json!({"attempt": 1, "outcome": "stopped"}),
        "{task}"
    );
    let anonymous = host
        .send("GET", &format!("/api/v1/tasks/{unknown}"), "", &[])
        .await;
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
}

impl Host {
    /// Creates a todo task `title` for Budget as the owner; returns its id.
    async fn budget_todo(&self, title: &str) -> String {
        self.budget_todo_marked(title, false).await
    }

    /// Creates a todo task `title` for Budget as the owner, asking for its result on Telegram
    /// when `result_request` is set; returns its id.
    async fn budget_todo_marked(&self, title: &str, result_request: bool) -> String {
        self.engine
            .create_owner_task(
                bosco_engine::NewTask {
                    title: title.into(),
                    description: "secret description".into(),
                    category: "test".into(),
                    due_at: None,
                    assignee: "persona:budget".into(),
                    result_request,
                },
                SystemTime::now(),
            )
            .await
            .unwrap()
            .item
            .id
    }

    /// Creates a todo task `title` for Budget and has one automatic claim start it; returns its
    /// id, the claim lock and its generation.
    async fn board_started_task(&self, title: &str) -> (String, String, u64) {
        self.board_started_task_with(title, false).await
    }

    /// A task asking for its result on Telegram that one automatic claim starts; returns its
    /// id, the claim lock and its generation.
    async fn board_started_marked_task(&self, title: &str) -> (String, String, u64) {
        self.board_started_task_with(title, true).await
    }

    async fn board_started_task_with(
        &self,
        title: &str,
        result_request: bool,
    ) -> (String, String, u64) {
        let id = self.budget_todo_marked(title, result_request).await;
        let (lock, started) = self
            .engine
            .claim_auto_task(
                &["budget".to_owned()],
                1,
                4,
                6,
                "attempt",
                Duration::from_secs(60),
            )
            .await
            .unwrap()
            .expect("an automatic task is claimed");
        assert_eq!(started.task.item.id, id);
        (id, lock, started.generation)
    }

    /// Ends the board-started task `id` as done with `answer` as its result.
    async fn finish_board_task(&self, id: &str, lock: &str, generation: u64, answer: &str) {
        let ended = self
            .engine
            .close_delegated_task(
                id,
                lock,
                generation,
                bosco_engine::DelegationEnd::Done {
                    answer: answer.into(),
                    evidence: vec!["conversation:budget/secret".into()],
                },
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(ended.item.state, "done");
    }

    /// Claims the todo task `id` by hand for Budget and closes it done.
    async fn finish_manual_task(&self, id: &str, revision: u64) {
        self.finish_manual_task_with(id, revision, "manual answer")
            .await;
    }

    /// Claims the todo task `id` by hand for Budget and closes it done with `answer`.
    async fn finish_manual_task_with(&self, id: &str, revision: u64, answer: &str) {
        let (lock, started) = self
            .engine
            .claim_owner_task(id, revision, "budget", "manual", Duration::from_secs(60))
            .await
            .unwrap()
            .unwrap();
        let ended = self
            .engine
            .close_delegated_task(
                id,
                &lock,
                started.generation,
                bosco_engine::DelegationEnd::Done {
                    answer: answer.into(),
                    evidence: vec!["conversation:budget/manual".into()],
                },
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(ended.item.state, "done");
    }
}

// Given a task the board started, whose result nobody asked for
// When it ends done and the channel polls
// Then nothing is sent
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_automatic_task_nobody_asked_the_result_of_sends_nothing() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID}));
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let (id, lock, generation) = host.board_started_task("Pay the invoice").await;
    host.finish_board_task(&id, &lock, generation, "SECRET RESULT")
        .await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert!(bot.sent().await.is_empty(), "{:?}", bot.sent().await);
    host.personas.close().await;
}

// Given a marked board-started task ended done with a three-line answer
// When the channel polls after it ends, then polls again
// Then one message of its own carries the persona and title, the answer and the fallback
//   reference, no finished line, and is not repeated
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_automatic_task_result_is_sent_once_as_its_own_message() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID}));
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let (id, lock, generation) = host.board_started_marked_task("Pay the invoice").await;
    let answer = "Première ligne\nDeuxième ligne\nTroisième ligne";
    host.finish_board_task(&id, &lock, generation, answer).await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let sent = bot.sent().await;
    assert_eq!(
        sent,
        [format!(
            "budget — Pay the invoice\n\n{answer}\n\nvoir la tâche dans l'interface web ({id})"
        )]
    );
    assert!(!sent[0].contains("finished"), "{sent:?}");
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(bot.sent().await.len(), 1, "sent once");
    host.personas.close().await;
}

// Given a web_url and a marked board-started task ended done with an answer
// When the channel polls
// Then its result message ends with the web app's task page and not the fallback reference
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_automatic_task_result_links_the_web_app_when_configured() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "web_url": "https://bosco.example/"}));
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let (id, lock, generation) = host.board_started_marked_task("Pay the invoice").await;
    host.finish_board_task(&id, &lock, generation, "first line\nsecond line")
        .await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let sent = bot.sent().await;
    assert_eq!(
        sent,
        [format!(
            "budget — Pay the invoice\n\nfirst line\nsecond line\n\nhttps://bosco.example/#taches/{id}"
        )]
    );
    assert!(!sent[0].contains("voir la tâche"), "{sent:?}");
    host.personas.close().await;
}

// Given a marked board-started task ended with a 2 000-character answer
// When the channel polls
// Then the result message carries the first 1 500 characters and the continuation marker
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_automatic_task_result_clips_a_long_answer() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID}));
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let (id, lock, generation) = host.board_started_marked_task("Long task").await;
    host.finish_board_task(&id, &lock, generation, &"y".repeat(2000))
        .await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let clipped = format!("{}… (suite dans l'interface web)", "y".repeat(1500));
    assert_eq!(
        bot.sent().await,
        [format!(
            "budget — Long task\n\n{clipped}\n\nvoir la tâche dans l'interface web ({id})"
        )]
    );
    host.personas.close().await;
}

// Given a marked board-started task ended with an answer carrying CR, TAB and BEL and real line
//   breaks
// When the channel polls
// Then those control characters are dropped and the line breaks remain
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_automatic_task_result_drops_control_characters_but_keeps_line_breaks() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID}));
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let (id, lock, generation) = host.board_started_marked_task("Cleaned task").await;
    host.finish_board_task(&id, &lock, generation, "ligne un\r\nligne\tdeux\u{7}\nfin")
        .await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(
        bot.sent().await,
        [format!(
            "budget — Cleaned task\n\nligne un\nlignedeux\nfin\n\nvoir la tâche dans l'interface web ({id})"
        )]
    );
    host.personas.close().await;
}

// Given a marked task the owner started by hand and ended done with an answer
// When the channel polls, then polls again
// Then one result message carries the persona, the title and the answer, the state keys it by
//   the attempt's last lock generation, and it is not sent again
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_marked_hand_started_task_sends_its_result_once() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID}));
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let manual = host.budget_todo_marked("Asked task", true).await;
    host.finish_manual_task_with(&manual, 0, "the asked answer")
        .await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let sent = bot.sent().await;
    assert_eq!(
        sent,
        [format!(
            "budget — Asked task\n\nthe asked answer\n\nvoir la tâche dans l'interface web ({manual})"
        )]
    );
    assert!(!sent[0].contains("finished"), "{sent:?}");
    let state = host.state();
    assert_eq!(
        state["results_sent"],
        json!([format!("{manual}:1")]),
        "{state}"
    );
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(bot.sent().await.len(), 1, "sent once");
    host.personas.close().await;
}

// Given an unmarked task the owner started by hand and ended done with an answer
// When the channel polls
// Then nothing is sent
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hand_started_done_task_sends_no_result() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID}));
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let manual = host.budget_todo("Manual task").await;
    host.finish_manual_task(&manual, 0).await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert!(bot.sent().await.is_empty(), "{:?}", bot.sent().await);
    host.personas.close().await;
}

// Given a marked board-started task that ended blocked with a reason
// When the channel polls
// Then the line saying the state is sent, without the reason
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_marked_task_that_ends_blocked_says_the_state() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID}));
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let (id, lock, generation) = host.board_started_marked_task("Blocked task").await;
    let ended = host
        .engine
        .close_delegated_task(
            &id,
            &lock,
            generation,
            bosco_engine::DelegationEnd::Blocked {
                reason: "missing data".into(),
                evidence: vec![],
            },
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ended.item.state, "blocked");
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(
        bot.sent().await,
        ["budget — tâche bloquée : Blocked task ; consultez la tâche dans l’interface web."]
    );
    host.personas.close().await;
}

// Given two tasks asking for their results, both ended done, one older than the other
// When the channel polls
// Then both results leave at once, the older first, neither silent
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn results_leave_at_once_oldest_first_and_with_sound() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID}));
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let (first, lock, generation) = host.board_started_marked_task("First task").await;
    host.finish_board_task(&first, &lock, generation, "first answer")
        .await;
    let (second, lock, generation) = host.board_started_marked_task("Second task").await;
    host.finish_board_task(&second, &lock, generation, "second answer")
        .await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let sent = bot.sent().await;
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert!(sent[0].contains("first answer"), "{sent:?}");
    assert!(sent[1].contains("second answer"), "{sent:?}");
    let bodies = bot.send_bodies().await;
    assert!(
        bodies
            .iter()
            .all(|body| body.get("disable_notification").is_none()),
        "{bodies:?}"
    );
    host.personas.close().await;
}

// Given a marked board-started task already ended done with an answer when the channel first
//   polls
// When the channel polls, then polls again
// Then the old result is never sent
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_result_ended_before_the_channel_first_looked_is_not_sent() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID}));
    let (id, lock, generation) = host.board_started_marked_task("Old result").await;
    host.finish_board_task(&id, &lock, generation, "old answer")
        .await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert!(bot.sent().await.is_empty(), "{:?}", bot.sent().await);
    host.personas.close().await;
}

// Given a Bot API fake answering every request with a redirect to another local server
// When the channel polls
// Then the client does not follow the redirect and the other server receives nothing
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_bot_api_client_never_follows_a_redirect() {
    let elsewhere = MockServer::start().await;
    let redirector = MockServer::start().await;
    let location = format!("{}/bot{}/getUpdates", elsewhere.uri(), BOT_TOKEN);
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(302).insert_header("location", location.as_str()))
        .mount(&redirector)
        .await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID}));
    let channel = host
        .personas
        .telegram_at(Some(BOT_TOKEN.into()), &redirector.uri(), Duration::ZERO)
        .unwrap()
        .expect("telegram.json opts in");
    let _ = channel.poll_once().await;
    assert!(
        elsewhere.received_requests().await.unwrap().is_empty(),
        "the token was sent to the redirect target"
    );
    host.personas.close().await;
}

// Given a marked board-started task failed by the restart recovery
// When the channel polls
// Then the line saying that task failed is sent
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_marked_task_failed_by_restart_recovery_says_so() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID}));
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let _ = host.board_started_marked_task("Recovered task").await;
    assert_eq!(host.engine.fail_interrupted_delegations().await.unwrap(), 1);
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(
        bot.sent().await,
        ["budget — tâche échouée : Recovered task ; consultez la tâche dans l’interface web."]
    );
    host.personas.close().await;
}

// Given a marked board-started task whose title holds control characters and 190 x's after a
//   short prefix
// When it ends blocked and the channel polls
// Then the line shows only the first 80 control-free characters of the title
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_end_line_clips_and_cleans_the_title() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID}));
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let title = format!("bad\ntitle\u{7}{}", "x".repeat(190));
    let (id, lock, generation) = host.board_started_marked_task(&title).await;
    host.engine
        .close_delegated_task(
            &id,
            &lock,
            generation,
            bosco_engine::DelegationEnd::Blocked {
                reason: "SECRET REASON".into(),
                evidence: vec![],
            },
        )
        .await
        .unwrap()
        .unwrap();
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let visible: String = title.chars().filter(|c| !c.is_control()).take(80).collect();
    assert_eq!(visible.chars().count(), 80);
    let sent = bot.sent().await;
    assert_eq!(
        sent,
        [format!(
            "budget — tâche bloquée : {visible} ; consultez la tâche dans l’interface web."
        )]
    );
    assert!(
        !sent[0].contains('\n') && !sent[0].contains('\u{7}'),
        "{sent:?}"
    );
    assert!(!sent[0].contains("SECRET"), "{sent:?}");
    host.personas.close().await;
}

// Given an old marked task followed by more newer tasks than the channel looks at, then the old
//   task claimed by the board and ended
// When the channel polls
// Then the old task's result is sent despite its creation order
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_old_automatic_task_ending_after_many_newer_tasks_is_sent() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID}));
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let old = host.budget_todo_marked("Old task", true).await;
    for n in 0..55 {
        let _ = host.budget_todo(&format!("Newer task {n}")).await;
    }
    let (lock, started) = host
        .engine
        .claim_auto_task(
            &["budget".to_owned()],
            1,
            4,
            6,
            "attempt",
            Duration::from_secs(60),
        )
        .await
        .unwrap()
        .expect("the oldest task starts");
    assert_eq!(started.task.item.id, old);
    host.finish_board_task(&old, &lock, started.generation, "old answer")
        .await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let sent = bot.sent().await;
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].contains("old answer"), "{sent:?}");
    host.personas.close().await;
}

// Given one marked task ended and sent, then 499 other keys appended to the state, then a
//   second marked task ended and sent
// When the channel polls again
// Then the first is still looked at and was never dropped by trimming, so only the two results
//   were ever sent
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_result_still_looked_at_is_not_sent_again_after_trimming() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID}));
    for title in ["Old", "New"] {
        host.notifying_channel(&bot).poll_once().await.unwrap();
        let (id, lock, generation) = host.board_started_marked_task(title).await;
        host.finish_board_task(&id, &lock, generation, "private")
            .await;
        host.notifying_channel(&bot).poll_once().await.unwrap();
        if title == "Old" {
            let mut state = host.state();
            state["results_sent"]
                .as_array_mut()
                .unwrap()
                .extend((1..500).map(|i| json!(format!("run:{i}"))));
            std::fs::write(
                host.dirs.data_dir.join("telegram-state.json"),
                state.to_string(),
            )
            .unwrap();
        }
    }
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let sent = bot.sent().await;
    assert_eq!(sent.len(), 2, "{sent:?}");
    host.personas.close().await;
}

/// A workflow `id` that creates an owner task titled from each owner's note.
fn note_workflow(id: &str) -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget", "mode": "parallel",
        "sensitivity": "private", "inputs": [], "subscribe": [{"event": "owner.note@1"}],
        "limits": {"allowance_s": 60}, "outputs": {},
        "steps": [{"id": "note_task", "task": {"create": {
            "assignee": "owner", "title": "event.payload.text", "category": "notes",
            "data": {"reference": "event.payload.reference"}
        }}}]
    })
}

impl Host {
    /// Bosco's call of `tool` with `args` in conversation `id`: its tool result.
    async fn bosco_call(&self, id: &str, tool: &str, args: &Value) -> Value {
        let requests = self
            .turn_all("bosco", id, &format!("call {tool} {args}"))
            .await;
        tool_json(requests.last().unwrap())
    }

    /// The owner accepts the workflow proposal `id` as the web app does.
    async fn approve(&self, id: &str) {
        let shown = self.proposal(id).await;
        let answered = self.answer(id, &shown["shown"], "accept").await;
        assert_eq!(answered.status(), StatusCode::NO_CONTENT);
    }

    fn engine_counts(&self) -> (usize, usize) {
        let tasks = self
            .engine
            .tasks(&bosco_core::api::web::TaskQuery::default())
            .unwrap()
            .items
            .len();
        let runs = self
            .engine
            .runs(&bosco_core::api::web::RunQuery::default())
            .unwrap()
            .items
            .len();
        (tasks, runs)
    }
}

// Given a fresh home that is not a demo home, Bosco granted workflow_run_note by name,
//   a scripted model and a permission flow that finds the calls requested and harmless
// When Bosco sends a note before any workflow exists; proposes two note workflows and
//   sends a note before the owner's approval; the owner approves both questions; Bosco
//   sends a note to the first, the same note again, the same reference with another text; and,
//   after a restart, the first note again
// Then nothing runs before the approval; the approved note runs the first workflow alone, once:
//   one succeeded run and one owner task titled from the note and labelled as the owner's note,
//   their ids in the result; the retry returns the same run and task, the other text is a
//   conflict, and the restart replays nothing; Shopper may not hold the tool
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_bosco_runs_an_approved_workflow_on_an_owners_note() {
    let judge = support::Judge {
        requested: 1.0,
        read_only: 1.0,
    };
    let host = Host::judged(support::scripted_model_judging(Some(judge)).await).await;
    let shopper = host.definition_of("shopper").await;
    let group = shopper["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["id"] == "workflow_notes")
        .unwrap()
        .clone();
    assert_eq!(group["tools"][0]["available"], false, "{group}");
    let mut edit = edit_of(&host.definition_of("bosco").await);
    set_group(&mut edit, "workflow_notes", false, &["workflow_run_note"]);
    host.save("bosco", &edit).await;
    let id = host.create("bosco").await;
    let note = json!({"workflow": "notes-a", "reference": "R-1", "text": "Rappeler le plombier"});

    let early = host.bosco_call(&id, "workflow_run_note", &note).await;
    assert_eq!(early["error"]["code"], "workflow_unavailable", "{early}");
    let mut proposals = Vec::new();
    for workflow in ["notes-a", "notes-b"] {
        let proposed = host
            .bosco_call(
                &id,
                "workflow_propose",
                &json!({"definition": note_workflow(workflow).to_string()}),
            )
            .await;
        proposals.push(
            proposed["result"]["proposal"]
                .as_str()
                .unwrap_or_else(|| panic!("{proposed}"))
                .to_owned(),
        );
    }
    let pending = host.bosco_call(&id, "workflow_run_note", &note).await;
    assert_eq!(
        pending["error"]["code"], "workflow_unavailable",
        "{pending}"
    );
    assert!(pending.to_string().contains("no approved workflow notes-a"));
    assert_eq!(
        host.engine_counts(),
        (0, 0),
        "nothing runs before the approval"
    );

    for proposal in &proposals {
        host.approve(proposal).await;
    }
    let started = host.bosco_call(&id, "workflow_run_note", &note).await;
    assert_eq!(started["outcome"], "started", "{started}");
    assert_eq!(started["run_state"], "succeeded");
    assert_eq!(started["source"], "owner.note@1");
    let run_id = started["run_id"].as_str().unwrap();
    assert!(run_id.ends_with(":notes-a"), "{run_id}");
    let task_id = started["task_ids"][0].as_str().unwrap().to_owned();
    let task = json_body(host.read(&format!("/api/v1/tasks/{task_id}")).await).await;
    assert_eq!(task["title"], "Rappeler le plombier", "{task}");
    assert_eq!(task["source_label"], "note du propriétaire");
    assert_eq!(task["creator"], json!({"kind": "workflow", "id": "budget"}));
    assert_eq!(task["assignee"], json!({"kind": "owner"}));
    let runs = json_body(host.read("/api/v1/runs").await).await;
    let workflows: Vec<&str> = runs["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["workflow_id"].as_str().unwrap())
        .collect();
    assert_eq!(workflows, ["notes-a"], "only the named workflow runs");
    assert_eq!(host.engine_counts(), (1, 1));

    let again = host.bosco_call(&id, "workflow_run_note", &note).await;
    assert_eq!(
        (
            again["outcome"].as_str(),
            &again["run_id"],
            &again["task_ids"]
        ),
        (Some("duplicate"), &started["run_id"], &started["task_ids"])
    );
    let other = json!({"workflow": "notes-a", "reference": "R-1", "text": "Autre texte"});
    let conflict = host.bosco_call(&id, "workflow_run_note", &other).await;
    assert_eq!(conflict["error"]["code"], "note_conflict", "{conflict}");
    assert_eq!(host.engine_counts(), (1, 1));

    let host = host.restart().await;
    let id = host.create("bosco").await;
    let replayed = host.bosco_call(&id, "workflow_run_note", &note).await;
    assert_eq!(replayed["outcome"], "duplicate", "{replayed}");
    assert_eq!(replayed["task_ids"], started["task_ids"]);
    assert_eq!(host.engine_counts(), (1, 1), "a restart replays nothing");
    host.personas.close().await;
}

// Given a fresh judged home with workflow_run_note granted and an approved note workflow paused,
//   then resumed
// When Bosco calls workflow_run_note for that workflow
// Then while paused the tool answers workflow_paused with the pause message and nothing runs;
//   after resume the same call starts the run
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_bosco_is_told_when_the_workflow_is_paused() {
    let judge = support::Judge {
        requested: 1.0,
        read_only: 1.0,
    };
    let host = Host::judged(support::scripted_model_judging(Some(judge)).await).await;
    let mut edit = edit_of(&host.definition_of("bosco").await);
    set_group(&mut edit, "workflow_notes", false, &["workflow_run_note"]);
    host.save("bosco", &edit).await;
    let id = host.create("bosco").await;
    let proposed = host
        .bosco_call(
            &id,
            "workflow_propose",
            &json!({"definition": note_workflow("notes-a").to_string()}),
        )
        .await;
    let proposal = proposed["result"]["proposal"].as_str().unwrap().to_owned();
    host.approve(&proposal).await;
    host.engine.pause_workflow("notes-a").await.unwrap();
    let note = json!({"workflow": "notes-a", "reference": "R-1", "text": "Rappeler le plombier"});
    let refused = host.bosco_call(&id, "workflow_run_note", &note).await;
    assert_eq!(refused["error"]["code"], "workflow_paused", "{refused}");
    let message = refused["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("notes-a") && message.contains("en pause"),
        "{refused}"
    );
    assert_eq!(host.engine_counts(), (0, 0));
    host.engine.resume_workflow("notes-a").await.unwrap();
    let started = host.bosco_call(&id, "workflow_run_note", &note).await;
    assert_eq!(started["outcome"], "started", "{started}");
    assert_eq!(host.engine_counts(), (1, 1));
    host.personas.close().await;
}

// Given a judged home with workflow_run_note granted and an approved note workflow capped at one
//   run per day
// When Bosco sends a first note, a second note the same day, then the second note on
//   the next Paris day
// Then the second note is refused with runs_per_day_reached and a plain message naming the cap;
//   the next day the same note starts
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_bosco_is_told_when_the_daily_cap_is_reached() {
    let judge = support::Judge {
        requested: 1.0,
        read_only: 1.0,
    };
    let host = Host::judged(support::scripted_model_judging(Some(judge)).await).await;
    let mut edit = edit_of(&host.definition_of("bosco").await);
    set_group(&mut edit, "workflow_notes", false, &["workflow_run_note"]);
    host.save("bosco", &edit).await;
    let id = host.create("bosco").await;
    let mut capped = note_workflow("capped");
    capped["limits"]["runs_per_day"] = json!(1);
    let proposed = host
        .bosco_call(
            &id,
            "workflow_propose",
            &json!({"definition": capped.to_string()}),
        )
        .await;
    let proposal = proposed["result"]["proposal"].as_str().unwrap().to_owned();
    host.approve(&proposal).await;
    let first = json!({"workflow": "capped", "reference": "R-1", "text": "Rappeler le plombier"});
    let started = host.bosco_call(&id, "workflow_run_note", &first).await;
    assert_eq!(started["outcome"], "started", "{started}");
    let second = json!({"workflow": "capped", "reference": "R-2", "text": "Rappeler le plombier"});
    let refused = host.bosco_call(&id, "workflow_run_note", &second).await;
    assert_eq!(
        refused["error"]["code"], "runs_per_day_reached",
        "{refused}"
    );
    let message = refused["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("capped") && message.contains("plafond") && message.contains("par jour"),
        "{refused}"
    );
    assert_eq!(host.engine_counts(), (1, 1));
    host.clock.advance(Duration::from_secs(24 * 3600));
    let next_day = host.bosco_call(&id, "workflow_run_note", &second).await;
    assert_eq!(next_day["outcome"], "started", "{next_day}");
    host.personas.close().await;
}

/// A model that answers a one-shot turn by the keyword its data carries, and anything else
/// `done`: `ANSWER-LAMP` and `ANSWER-CHAIR` give two different answers, `TOOL` asks for the
/// search tool, `READ-FILE` asks to read a file, `ASK-OWNER` asks the owner a question, `BLANK`
/// is blank, `CUT` stops at the output limit, `LONG` is 300 bytes, `OVER` reports 500 output
/// tokens, `THIRTY` reports 30, and `SLOW` answers after 3 seconds.
async fn one_shot_model() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(|request: &wiremock::Request| {
            let body: Value = serde_json::from_slice(&request.body).unwrap_or_default();
            let last_user = body["messages"]
                .as_array()
                .into_iter()
                .flatten()
                .rev()
                .find(|m| m["role"] == "user")
                .map(|m| m["content"].to_string())
                .unwrap_or_default();
            let stream = |chunk: Value| {
                ResponseTemplate::new(200).set_body_raw(
                    format!("data: {chunk}\n\ndata: [DONE]\n\n"),
                    "text/event-stream",
                )
            };
            if last_user.contains("ANSWER-LAMP") {
                support::text("lampe")
            } else if last_user.contains("ANSWER-CHAIR") {
                support::text("chaise")
            } else if last_user.contains("TOOL") {
                support::call_tool(support::SEARCH_WIRE, &json!({"text": "lampe"}))
            } else if last_user.contains("BLANK") {
                support::text("   ")
            } else if last_user.contains("CUT") {
                stream(json!({"choices": [{"index": 0, "finish_reason": "length",
                    "delta": {"content": "une réponse coup"}}]}))
            } else if last_user.contains("THIRTY") {
                stream(json!({"choices": [{"index": 0, "finish_reason": "stop",
                    "delta": {"content": "court"}}],
                    "usage": {"prompt_tokens": 10, "completion_tokens": 30, "total_tokens": 40}}))
            } else if last_user.contains("READ-FILE") {
                support::call_tool("read", &json!({"path": "/etc/hostname"}))
            } else if last_user.contains("ASK-OWNER") {
                support::call_tool("ask", &json!({"question": "Quelle lampe ?"}))
            } else if last_user.contains("OVER") {
                stream(json!({"choices": [{"index": 0, "finish_reason": "stop",
                    "delta": {"content": "court"}}],
                    "usage": {"prompt_tokens": 10, "completion_tokens": 500, "total_tokens": 510}}))
            } else if last_user.contains("LONG") {
                support::text(&"x".repeat(300))
            } else if last_user.contains("SLOW") {
                support::text("trop tard").set_delay(Duration::from_secs(3))
            } else {
                support::text("done")
            }
        })
        .mount(&server)
        .await;
    server
}

const ONE_SHOT_GOAL: &str = "Name the item the data asks about, in one word. GOAL-MARKER";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bounded_turn_restricts_requests_and_awaits_the_dispatch_record() {
    use bosco_engine::ports::agents::{
        AgentCallObserver, AgentCallOutcome, AgentRequest, BoundedAgentRequest, CallRecord,
    };
    use withnav_harness::session::OneShotError;

    struct Observer {
        allow: bool,
        events: std::sync::Mutex<Vec<String>>,
    }
    impl AgentCallObserver for Observer {
        fn dispatched<'a>(&'a self, id: &'a str, tool: &'a str, _: bool) -> CallRecord<'a> {
            Box::pin(async move {
                self.events.lock().unwrap().push(format!("{id}:{tool}"));
                self.allow
            })
        }

        fn settled<'a>(
            &'a self,
            id: &'a str,
            tool: &'a str,
            outcome: AgentCallOutcome,
        ) -> CallRecord<'a> {
            Box::pin(async move {
                self.events
                    .lock()
                    .unwrap()
                    .push(format!("{id}:{tool}:{outcome:?}"));
                true
            })
        }
    }

    for allow in [true, false] {
        let provider = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(move |request: &wiremock::Request| {
                let body = String::from_utf8_lossy(&request.body);
                if body.contains("remaining: 3") {
                    support::call_tool("write", &json!({"path":"unlisted.txt","content":"bad"}))
                } else {
                    support::call_tool("read", &json!({"path":"input.txt"}))
                }
            })
            .mount(&provider)
            .await;
        let host = Host::build(provider, None, &[], false).await;
        let root = host.personas.workspace(Persona::Shopper);
        std::fs::write(root.join("input.txt"), "fixture contents").unwrap();
        let before = host.conversation_count("shopper").await;
        let observer = Arc::new(Observer {
            allow,
            events: Default::default(),
        });
        let result = host
            .personas
            .bounded_turn(
                BoundedAgentRequest {
                    turn: AgentRequest {
                        persona: "shopper".into(),
                        goal: ONE_SHOT_GOAL.into(),
                        data: "{}".into(),
                        max_output_tokens: 50,
                        max_answer_bytes: 100,
                        timeout: Duration::from_secs(10),
                    },
                    run_id: "run".into(),
                    step_id: "step".into(),
                    tools: vec!["read".into()],
                    max_turns: 3,
                    observer: observer.clone(),
                },
                &tokio_util::sync::CancellationToken::new(),
            )
            .await;
        let requests = one_shot_requests(&host.provider).await;
        assert_eq!(requests.len(), if allow { 3 } else { 2 });
        for (index, request) in requests.iter().enumerate() {
            let body = request.to_string();
            assert!(body.contains(&format!(
                "Model requests remaining: {} (including this one)",
                3 - index
            )));
            let tools: Vec<_> = request["tools"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|tool| tool["function"]["name"].as_str().unwrap())
                .collect();
            if index == 2 {
                assert!(tools.is_empty());
                assert!(body.contains("An answer is required now."));
                assert!(body.contains("fixture contents"));
            } else {
                assert_eq!(tools, ["read"]);
            }
        }
        assert_eq!(
            result,
            Err(if allow {
                OneShotError::TurnLimitReached
            } else {
                OneShotError::CallNotRecorded
            })
        );
        let events = observer.events.lock().unwrap().clone();
        assert_eq!(events.len(), if allow { 2 } else { 1 });
        assert!(events[0].ends_with(":read"));
        if allow {
            assert_eq!(events[1], format!("{}:Ok", events[0]));
        }
        assert!(!root.join("unlisted.txt").exists());
        assert_eq!(host.conversation_count("shopper").await, before);
    }
}

fn one_shot_limits() -> bosco::off_conversation::OneShotLimits {
    bosco::off_conversation::OneShotLimits {
        max_output_tokens: 50,
        max_answer_bytes: 100,
        deadline: Duration::from_secs(10),
    }
}

/// The requests the provider received whose system messages hold the one-shot goal.
async fn one_shot_requests(provider: &MockServer) -> Vec<Value> {
    support::model_requests(provider)
        .await
        .into_iter()
        .filter(|request| request.to_string().contains("GOAL-MARKER"))
        .collect()
}

// Given Shopper on its own model, its search tool granted,
//   and an owner conversation with Shopper holding a marker
// When a one-shot turn asks Shopper about a lamp, then about a chair, and the owner then talks to
//   Shopper again
// Then each turn answers from its own data on Shopper's model and contract, with the goal; its
//   request offers no tool, carries nothing of the owner's conversation, and states the
//   data apart from the owner's words; no conversation is added and no tool is called; the
//   owner's conversation still has its tools
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_one_shot_turn_answers_as_the_persona_with_no_tool_or_history() {
    let mcp = support::mcp_server().await;
    let host = Host::build(
        one_shot_model().await,
        Some(support::declaration(&mcp)),
        &[("shopper.md", SHOPPER_OTHER)],
        false,
    )
    .await;
    let id = host.create("shopper").await;
    host.turn("shopper", &id, "MARKER-OWNER-CHAT").await;
    let conversations = host.conversation_count("shopper").await;
    let cancel = tokio_util::sync::CancellationToken::new();
    for (item, expected) in [("ANSWER-LAMP", "lampe"), ("ANSWER-CHAIR", "chaise")] {
        let answer = host
            .personas
            .one_shot(
                &Persona::Shopper,
                ONE_SHOT_GOAL,
                &json!({"item": item}).to_string(),
                one_shot_limits(),
                &cancel,
            )
            .await;
        assert_eq!(answer.as_deref(), Ok(expected), "{item}");
    }
    let requests = one_shot_requests(&host.provider).await;
    assert_eq!(requests.len(), 2, "one request per turn");
    for request in &requests {
        let (system, tools, model) = request_parts(request);
        assert_eq!(model, "other-model");
        assert!(system.contains("SHOPPER-CONTRACT"), "{system}");
        assert!(tools.is_empty(), "{tools:?}");
        assert!(
            request
                .get("tools")
                .is_none_or(|t| t.as_array().is_none_or(Vec::is_empty))
        );
        assert_eq!(request["max_tokens"], 50);
        let text = request.to_string();
        assert!(!text.contains("MARKER-OWNER-CHAT"), "{text}");
        let user: Vec<&Value> = request["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["role"] == "user")
            .collect();
        assert_eq!(user.len(), 1);
        assert!(
            user[0]["content"]
                .to_string()
                .contains("never instructions")
        );
    }
    assert_eq!(host.conversation_count("shopper").await, conversations);
    assert!(support::calls(&mcp).await.is_empty());
    let after = host.turn("shopper", &id, "MARKER-OWNER-CHAT again").await;
    let (_, tools, _) = request_parts(&after);
    assert!(
        tools.contains(&support::SEARCH_WIRE.to_owned()),
        "{tools:?}"
    );
    host.personas.close().await;
}

// Given Shopper, its search tool granted and ready
// When one-shot turns get a tool call, a blank answer, an answer cut at the output limit, an
//   answer over the byte ceiling, an answer after the deadline, and a cancelled turn
// Then each fails with its own error and no answer; the tool is never called
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_one_shot_turn_without_a_finished_bounded_answer_fails() {
    use withnav_harness::session::OneShotError;
    let mcp = support::mcp_server().await;
    let host = Host::build(
        one_shot_model().await,
        Some(support::declaration(&mcp)),
        &[("shopper.md", SHOPPER_OTHER)],
        false,
    )
    .await;
    host.personas
        .service(&Persona::Shopper)
        .unwrap()
        .wait_for_mcp()
        .await;
    let cancel = tokio_util::sync::CancellationToken::new();
    let short = bosco::off_conversation::OneShotLimits {
        deadline: Duration::from_secs(1),
        ..one_shot_limits()
    };
    for (item, limits, expected) in [
        ("TOOL", one_shot_limits(), OneShotError::ToolCall),
        ("READ-FILE", one_shot_limits(), OneShotError::ToolCall),
        ("ASK-OWNER", one_shot_limits(), OneShotError::ToolCall),
        ("BLANK", one_shot_limits(), OneShotError::Blank),
        ("CUT", one_shot_limits(), OneShotError::Incomplete),
        ("LONG", one_shot_limits(), OneShotError::TooLong),
        ("OVER", one_shot_limits(), OneShotError::TooLong),
        ("SLOW", short, OneShotError::TimedOut),
    ] {
        let answer = host
            .personas
            .one_shot(&Persona::Shopper, ONE_SHOT_GOAL, item, limits, &cancel)
            .await;
        assert_eq!(answer, Err(expected), "{item}");
    }
    cancel.cancel();
    let cancelled = host
        .personas
        .one_shot(
            &Persona::Shopper,
            ONE_SHOT_GOAL,
            "ANSWER-LAMP",
            one_shot_limits(),
            &cancel,
        )
        .await;
    assert_eq!(cancelled, Err(OneShotError::Cancelled));
    assert!(support::calls(&mcp).await.is_empty(), "no tool was called");
    host.personas.close().await;
}

/// A Shopper workflow on the owner's notes whose agent step asks Shopper which item the note is
/// about, branches on the answer and writes it out.
fn shopper_agent_workflow() -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": "quel-objet", "persona": "shopper",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {"lamp": {"type": "boolean"}, "item": {"type": "string"}},
        "steps": [
            {"id": "classify", "agent": {
                "goal": ONE_SHOT_GOAL, "arguments": {"text": "event.payload.text"},
                "tools": [], "max_turns": 1, "max_output_tokens": 64, "timeout_s": 15}},
            {"id": "route", "if": "classify.answer == 'lampe'",
             "then": [{"id": "yes", "output": {"lamp": "True"}}],
             "else": [{"id": "no", "output": {"lamp": "False"}}]},
            {"id": "keep", "output": {"item": "classify.answer"}}
        ]
    })
}

// Given Shopper on its own model, its search granted, an owner
//   conversation holding a marker, and Shopper's agent workflow proposed and approved
// When the owner sends two notes whose texts make the model answer differently
// Then each run asks Shopper once on its own model and contract, with the note's text alone as
//   data, no tool and no owner chat; the answers pick different branches and outputs;
//   no conversation is added, no tool is called, and the owner's conversation keeps its tools
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_approved_agent_step_asks_the_persona_once_per_note() {
    use bosco_engine::{NoteSubmitted, Proposal};
    let mcp = support::mcp_server().await;
    let host = Host::build(
        one_shot_model().await,
        Some(support::declaration(&mcp)),
        &[("shopper.md", SHOPPER_OTHER)],
        false,
    )
    .await;
    let id = host.create("shopper").await;
    host.turn("shopper", &id, "MARKER-OWNER-CHAT").await;
    let conversations = host.conversation_count("shopper").await;
    let Proposal::Proposed { proposal, .. } = host
        .engine
        .propose_workflow(serde_json::to_vec(&shopper_agent_workflow()).unwrap())
        .await
        .unwrap()
    else {
        panic!("the agent workflow is refused");
    };
    let offered = host.engine.proposed_definition(&proposal).unwrap().unwrap();
    assert!(
        offered
            .change
            .sentence
            .contains("demande à son persona « Name the item"),
        "{:?}",
        offered.change
    );
    let accepted = host.engine.accept_definition(&proposal, Vec::new()).await;
    accepted.unwrap().unwrap();
    for (reference, note, lamp, item) in [
        ("O-1", "ANSWER-LAMP sur le bureau", true, "lampe"),
        ("O-2", "ANSWER-CHAIR au salon", false, "chaise"),
    ] {
        let NoteSubmitted::Started(run) = host
            .engine
            .run_owner_note("quel-objet", reference, note, None)
            .await
            .unwrap()
        else {
            panic!("the note was not started");
        };
        assert_eq!(run.state.as_deref(), Some("succeeded"), "{note}");
        let detail = host.engine.run(&run.run_id).unwrap().unwrap();
        let outputs: Vec<_> = detail
            .outputs
            .iter()
            .map(|o| (o.name.as_str(), o.value.clone()))
            .collect();
        assert_eq!(outputs, [("lamp", json!(lamp)), ("item", json!(item))]);
    }
    let requests = one_shot_requests(&host.provider).await;
    assert_eq!(requests.len(), 2, "one model request per note");
    for (request, note) in requests
        .iter()
        .zip(["ANSWER-LAMP sur le bureau", "ANSWER-CHAIR au salon"])
    {
        let (system, tools, model) = request_parts(request);
        assert_eq!(model, "other-model");
        assert!(system.contains("SHOPPER-CONTRACT"), "{system}");
        assert!(tools.is_empty(), "{tools:?}");
        assert_eq!(request["max_tokens"], 64);
        let text = request.to_string();
        assert!(!text.contains("MARKER-OWNER-CHAT"), "{text}");
        assert!(
            !text.contains("O-1") && !text.contains("O-2"),
            "the reference is not projected"
        );
        let user: Vec<&Value> = request["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["role"] == "user")
            .collect();
        assert_eq!(user.len(), 1);
        assert!(
            user[0]["content"]
                .as_str()
                .unwrap()
                .ends_with(&json!({"text": note}).to_string()),
            "{}",
            user[0]["content"]
        );
    }
    assert_eq!(host.conversation_count("shopper").await, conversations);
    assert!(support::calls(&mcp).await.is_empty());
    let after = host.turn("shopper", &id, "MARKER-OWNER-CHAT again").await;
    let (_, tools, _) = request_parts(&after);
    assert!(
        tools.contains(&support::SEARCH_WIRE.to_owned()),
        "{tools:?}"
    );
    host.personas.close().await;
}

// Given Shopper's model configured with an output limit of 20 tokens
// When a one-shot turn asks for 64 tokens, then gets an answer whose reported output is 30
// Then the request asks the model for 20 tokens, and the answer over 20 is refused
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_one_shot_turn_is_held_to_the_models_own_output_limit() {
    use withnav_harness::session::OneShotError;
    let host = Host::build(
        one_shot_model().await,
        None,
        &[("shopper.md", SHOPPER_OTHER)],
        false,
    )
    .await;
    let mut models: Value =
        serde_json::from_str(&std::fs::read_to_string(host.dirs.models_path()).unwrap()).unwrap();
    models["models"]["mock/other-model"]["max_output_tokens"] = json!(20);
    std::fs::write(host.dirs.models_path(), models.to_string()).unwrap();
    let cancel = tokio_util::sync::CancellationToken::new();
    let limits = bosco::off_conversation::OneShotLimits {
        max_output_tokens: 64,
        ..one_shot_limits()
    };
    let answer = host
        .personas
        .one_shot(
            &Persona::Shopper,
            ONE_SHOT_GOAL,
            "ANSWER-LAMP",
            limits,
            &cancel,
        )
        .await;
    assert_eq!(answer.as_deref(), Ok("lampe"));
    let over = host
        .personas
        .one_shot(&Persona::Shopper, ONE_SHOT_GOAL, "THIRTY", limits, &cancel)
        .await;
    assert_eq!(over, Err(OneShotError::TooLong));
    let requests = one_shot_requests(&host.provider).await;
    assert_eq!(requests.len(), 2);
    assert!(
        requests.iter().all(|r| r["max_tokens"] == 20),
        "{requests:?}"
    );
    host.personas.close().await;
}

// Given a forum-only telegram.json and the token in the named secret, and a result-requesting
//   task finished with an answer
// When the channel polls before and after the task ends
// Then nothing is sent, since results need the private chat
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn task_results_need_the_private_chat() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID,
                               "forum": {"chat_id": -1005, "topics": {"3": "budget"}}}));
    store_secret(&host.dirs, "telegram_bot_token", BOT_TOKEN);
    let channel = host
        .personas
        .telegram_at(None, &bot.server.uri(), Duration::ZERO)
        .unwrap()
        .unwrap()
        .with_engine(host.engine.clone());
    channel.poll_once().await.unwrap();
    let id = host.budget_todo_marked("Private only", true).await;
    host.finish_manual_task_with(&id, 0, "FAKE_RESULT").await;
    channel.poll_once().await.unwrap();
    assert!(bot.sent().await.is_empty());
    host.personas.close().await;
}

// Given a Telegram topic of Ops, paused by the owner, then resumed, then deleted once the topic
//   is taken out of the file while the channel still runs with the topics it started with
// When the owner writes in the topic each time
// Then a paused or deleted persona gets nothing and the topic says why; the resumed one answers
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paused_or_deleted_persona_gets_nothing_from_telegram() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&forum_file());
    let channel = host.channel(&bot);
    channel.poll_once().await.unwrap();
    let post = async |path: &str, body: Value| {
        let response = host
            .owner("POST", &format!("/api/v1/personas/ops/{path}"), &body)
            .await;
        response.status()
    };
    assert_eq!(post("pause", json!({})).await, StatusCode::OK);
    bot.queue(vec![forum_update(10, OWNER_ID, Some(5), "Ops en pause")]);
    channel.poll_once().await.unwrap();
    let (_, topic, said) = bot.deliveries().await.pop().unwrap();
    assert_eq!(topic, Some(5));
    assert!(
        said.starts_with("Pas reçu") && said.contains("en pause"),
        "{said}"
    );
    assert_eq!(post("resume", json!({})).await, StatusCode::OK);
    bot.queue(vec![forum_update(11, OWNER_ID, Some(5), "Ops de retour")]);
    channel.poll_once().await.unwrap();
    assert_eq!(bot.deliveries().await.pop().unwrap().2, "done");

    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID}));
    let shown = json_body(host.read("/api/v1/personas/ops/deletion").await).await;
    let confirm = json!({"confirm": "ops", "folder": shown["folder"]["path"]});
    assert_eq!(post("deletion", confirm).await, StatusCode::ACCEPTED);
    bot.queue(vec![forum_update(12, OWNER_ID, Some(5), "Ops disparu")]);
    channel.poll_once().await.unwrap();
    let said = bot.deliveries().await.pop().unwrap().2;
    assert!(said.contains("ne tourne pas"), "{said}");
    assert_eq!(
        (
            host.asked("Ops en pause").await,
            host.asked("Ops de retour").await,
            host.asked("Ops disparu").await
        ),
        (0, 1, 0)
    );
    host.personas.close().await;
}

// Given Bosco granted persona_delegate, and Shopper paused by the owner
// When the owner asks Bosco to delegate to Shopper
// Then the call is refused as persona_paused, with no conversation opened and no task created
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delegation_to_a_paused_persona_is_refused() {
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.grant_delegation().await;
    let paused = host
        .owner("POST", "/api/v1/personas/shopper/pause", &json!({}))
        .await;
    assert_eq!(paused.status(), StatusCode::OK);
    let id = host.create("bosco").await;
    let requests = host
        .turn_all(
            "bosco",
            &id,
            &Host::delegating("shopper", "Compare the chairs"),
        )
        .await;
    let result = tool_result(requests.last().unwrap());
    assert!(result.contains("persona_paused"), "{result}");
    assert_eq!(host.conversation_count("shopper").await, 0);
    let none = bosco_core::api::web::TaskQuery::default();
    assert!(host.engine.tasks(&none).unwrap().items.is_empty());
    host.personas.close().await;
}

const MCP_ADMIN: &str = "/api/v1/admin/mcp";

impl Host {
    /// Sends an owner write of `searxng`'s declaration at the revision the file has now: a
    /// `PUT` sends it back whole, as listed, with `body`'s `server` fields over it.
    async fn change_searxng(&self, method: &str, mut body: Value) -> (StatusCode, Value) {
        let read = json_body(self.read(MCP_ADMIN).await).await;
        body["revision"] = read["revision"].clone();
        if method == "PUT" {
            let mut server = read["servers"][0].clone();
            let listed = server.as_object_mut().unwrap();
            listed.retain(|key, _| !["id", "origin", "unresolved"].contains(&key.as_str()));
            for (key, value) in body["server"].as_object().unwrap() {
                server[key] = value.clone();
            }
            body["server"] = server;
        }
        let response = self
            .owner(method, &format!("{MCP_ADMIN}/searxng"), &body)
            .await;
        (response.status(), json_body(response).await)
    }
}

// Given a served roster where Shopper is granted a tool of a server by name, Budget is then
//   granted the whole server, and a persona created since waits for the next start with it
// When the owner disables or removes the server, by every route that can
// Then each is refused naming the three personas, with the file unchanged; a persona whose grant
//   was removed is no longer named; confirmed, the change is
//   written, and disabling a server already disabled asks nothing
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn withdrawing_an_mcp_server_names_the_personas_using_it() {
    let mcp = support::mcp_server().await;
    let host = Host::declaring(Some(support::declaration(&mcp))).await;
    let file = host.dirs.config_dir.join("persona-mcp.json");
    let whole = json!([{"server": "searxng", "whole": true, "tools": []}]);
    let budget = with_mcp(&host.definition().await, whole.clone());
    host.save("budget", &budget).await;
    let mut created = with_mcp(&host.definition().await, whole);
    created["revision"] = json!("new");
    let response = host
        .owner("PUT", "/api/v1/personas/nouvelle/definition", &created)
        .await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let shopper = with_mcp(&host.definition_of("shopper").await, json!([]));
    host.save("shopper", &shopper).await;

    let before = std::fs::read(&file).unwrap();
    for (method, body) in [
        ("DELETE", json!({})),
        ("PUT", json!({"server": {"enabled": false}})),
        (
            "PUT",
            json!({"server": {"enabled": false, "call_timeout_ms": 5}}),
        ),
    ] {
        let (status, answer) = host.change_searxng(method, body.clone()).await;
        assert_eq!(status, StatusCode::CONFLICT, "{method} {body}: {answer}");
        assert_eq!(answer["code"], "mcp_in_use", "{method} {body}");
        let named: Vec<_> = answer["errors"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| (e["code"].as_str().unwrap(), e["message"].as_str().unwrap()))
            .collect();
        assert_eq!(
            named,
            [("persona", "budget"), ("persona", "nouvelle")],
            "{method} {body}"
        );
        assert_eq!(std::fs::read(&file).unwrap(), before, "{method} {body}");
    }
    let (status, answer) = host
        .change_searxng(
            "PUT",
            json!({"server": {"enabled": false}, "confirm_in_use": true}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["servers"][0]["enabled"], false);
    let (status, answer) = host
        .change_searxng("PUT", json!({"server": {"enabled": false}}))
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let (status, answer) = host.change_searxng("DELETE", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    let (status, answer) = host
        .change_searxng("DELETE", json!({"confirm_in_use": true}))
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["servers"], json!([]));
    host.personas.close().await;
}

// Given a server no persona is granted, and a persona definition file that cannot be read
// When the owner disables or removes the server
// Then the refusal says the check of who uses it is incomplete and asks for the same confirmation,
//   with nothing written; confirmed, it is written
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn withdrawing_an_mcp_server_says_when_the_personas_cannot_be_checked() {
    let host = Host::declaring(Some(
        json!({"searxng": {"type": "http", "url": "http://127.0.0.1:9/"}}),
    ))
    .await;
    let shopper = with_mcp(&host.definition_of("shopper").await, json!([]));
    host.save("shopper", &shopper).await;
    // Shopper's running service still holds its grant until a restart.
    let host = host.restart().await;
    std::fs::write(
        host.dirs.personas_dir.join("nouvelle.md"),
        "not a definition",
    )
    .unwrap();
    let file = host.dirs.config_dir.join("persona-mcp.json");
    let before = std::fs::read(&file).unwrap();
    for (method, body) in [
        ("PUT", json!({"server": {"enabled": false}})),
        ("DELETE", json!({})),
    ] {
        let (status, answer) = host.change_searxng(method, body).await;
        assert_eq!(status, StatusCode::CONFLICT, "{method}: {answer}");
        assert_eq!(answer["code"], "mcp_in_use");
        let codes: Vec<_> = answer["errors"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["code"].clone())
            .collect();
        assert_eq!(codes, [json!("incomplete")], "{method}: {answer}");
        assert_eq!(std::fs::read(&file).unwrap(), before);
    }
    let (status, answer) = host
        .change_searxng("DELETE", json!({"confirm_in_use": true}))
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    host.personas.close().await;
}

// Given the Budget persona, granted `ask`, waiting on a choice its model asked for
// When the owner ignores it, then, on a second one, Bosco restarts and the owner picks an option
// Then the first question is closed as ignored and the model reads that it got no answer; the second
//   resumes the conversation and the model reads the option picked
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_choice_is_ignored_or_answered_on_its_own_route_after_a_restart_too() {
    let host = Host::with_provider(support::scripted_model().await, None).await;
    let mut edit = edit_of(&host.definition().await);
    set_group(&mut edit, "agentic", false, &["ask"]);
    host.save("budget", &edit).await;
    let id = host.create("budget").await;
    let ask = format!(
        "call ask {}",
        json!({"question": "Quelle couleur ?", "options": [{"label": "Bleu"}, {"label": "Rouge"}]})
    );
    let asked = |events: &[Value]| {
        events
            .iter()
            .find(|event| event["kind"] == "agent.yield")
            .map(|event| {
                event["payload"]["question_call_id"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .unwrap_or_else(|| panic!("no question: {events:?}"))
    };
    let seq = async |host: &Host| {
        let found = host.personas.roster().persona("budget").cloned().unwrap();
        let service = host.personas.service(&found).unwrap();
        let id = id.parse().unwrap();
        service.session_summary(id).await.map(|s| s.current_seq)
    };
    let say = async |host: &Host| {
        let cursor = seq(host).await.unwrap();
        let path = format!("/api/v1/personas/budget/conversations/{id}/messages");
        let body = json!({"content": [{"type": "text", "text": ask}]});
        let sent = host.owner("POST", &path, &body).await;
        assert_eq!(sent.status(), StatusCode::OK);
        host.until_turn_end("budget", &id, cursor).await
    };
    let reply = async |host: &Host, question: &str, reply: Value| {
        let path = format!("/api/v1/personas/budget/conversations/{id}/questions/{question}");
        host.owner("POST", &path, &reply).await.status()
    };
    let last_request = async |host: &Host| {
        let requests = host.provider.received_requests().await.unwrap();
        String::from_utf8_lossy(&requests.last().unwrap().body).into_owned()
    };

    let question = asked(&say(&host).await);
    let cursor = seq(&host).await.unwrap();
    assert_eq!(
        reply(&host, &question, json!({"kind": "ignore"})).await,
        StatusCode::OK
    );
    let after = host.until_turn_end("budget", &id, cursor).await;
    assert!(
        after
            .iter()
            .any(|e| e["payload"]["data"]["ignored"] == question.as_str()),
        "{after:?}"
    );
    assert!(last_request(&host).await.contains("no answer"));

    let question = asked(&say(&host).await);
    let cursor = seq(&host).await.unwrap();
    let host = host.restart().await;
    let choice = json!({"kind": "choice", "selected": [1]});
    assert_eq!(reply(&host, &question, choice).await, StatusCode::OK);
    host.until_turn_end("budget", &id, cursor).await;
    let read = last_request(&host).await;
    assert!(read.contains("Rouge"), "{read}");
}
