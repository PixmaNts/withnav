//! The owner's persona definition editor through the web host's router: Budget's definition read
//! and saved over its real file, checked field by field, installed for Budget's next
//! conversations without restarting the host, and kept after a restart. What a conversation
//! actually runs with is read from the requests a scripted local provider receives; every
//! directory is temporary and no port is opened.

use std::time::Duration;

use assistant::AssistantDirs;
use assistant::admin::HostAdmin;
use assistant::grants::Presence;
use assistant::pairing::PairingStore;
use assistant::persona_host::PersonaHost;
use assistant::personas::{Persona, Roster, definition_file};
use assistant::profile;
use assistant::web::{Conversations, HostConfig, HostState, router};
use assistant_engine::Engine;
use assistant_engine::ports::admin::AdminEnvironment;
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
/// Budget's definition in the editor's canonical output shape, carrying other header fields.
const BUDGET_AUTO: &str = "---\ndescription: \"Budgets du foyer\"\nmodel: \"mock/mock-model\"\naccess: full\ntools:\n  \"grep\": true\n  \"read\": true\nmemory: true\n---\nTiens les comptes du foyer.\n";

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
    host.engine
        .set_admin_environment(host.personas.admin_environment());
    host.engine.import_admin_documents().await.unwrap();
    let revision = host.engine.admin_state().unwrap().revision;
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
    let revision = host.engine.admin_state().unwrap().revision;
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
    assert_eq!(host.engine.admin_state().unwrap().revision, revision + 1);
    host.clock.advance(Duration::from_secs(600));
    assert_eq!(
        host.owner("POST", &undo, &json!(null)).await.status(),
        StatusCode::NOT_FOUND
    );
}

/// A second persona, on the same model as Budget, to show a persona failure leaves its sibling's
/// file alone.
const SHOPPER_ON_MODEL: &str = "---\ndescription: Compares shopping choices\nmodel: mock/mock-model\naccess: full\nmemory: true\n---\nHelp compare shopping choices. SHOPPER-CONTRACT\n";

/// A host whose administration screen has adopted its files, serving `definitions`.
async fn administered(definitions: &[(&str, &str)]) -> Host {
    let host = Host::with_definitions(MockServer::start().await, None, definitions).await;
    host.engine
        .set_admin_environment(host.personas.admin_environment());
    host.engine.import_admin_documents().await.unwrap();
    host
}

impl Host {
    /// Every file an administration save may write, by name: the runtime files, the save journal
    /// when one exists, and each persona definition.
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
            ["models.json", "config.json", ".admin-save.json"]
                .map(str::to_owned)
                .to_vec(),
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
        let revision = self.engine.admin_state().unwrap().revision;
        self.owner(
            "POST",
            "/api/v1/admin/models/mock%2Fmock-model/replace",
            &json!({"to": to, "revision": revision}),
        )
        .await
    }

    fn json_file(&self, dir: &std::path::Path, name: &str) -> Value {
        serde_json::from_slice(&std::fs::read(dir.join(name)).unwrap()).unwrap()
    }
}

// Given a replacement whose journal and files were written, and a crash before the database took it
// When the host starts again
// Then the persona and runtime files are exactly what they were before, the journal is gone, and
//   Budget still runs on its old model: nothing of the replacement is half applied
#[tokio::test]
async fn a_replacement_interrupted_before_the_database_commit_is_undone_at_start() {
    let host = administered(&[("budget.md", BUDGET_AUTO)]).await;
    let revision = host.engine.admin_state().unwrap().revision;
    let before = host.administered_files();
    let moved = BUDGET_AUTO
        .replace("mock/mock-model", "mock/other-model")
        .into_bytes();
    let models = host.json_file(&host.dirs.config_dir, "models.json");
    let mut config = host.json_file(&host.dirs.config_dir, "config.json");
    config["agents"][profile::AGENT]["model"] = json!("mock/other-model");

    // The crash: the journal and every file are written, then the process dies before the commit.
    host.personas
        .admin_environment()
        .install_replacement(
            &models,
            &config,
            revision,
            &[(
                "budget".to_owned(),
                (BUDGET_AUTO.as_bytes().to_vec(), moved.clone()),
            )]
            .into(),
        )
        .unwrap();
    let crashed = host.administered_files();
    assert_eq!(crashed["budget.md"], moved);
    assert!(crashed.contains_key(".admin-save.json"));
    assert_ne!(crashed["config.json"], before["config.json"]);

    // Repaired by the start itself, before the screen reads anything.
    let host = host.restart_recovering().await;
    assert_eq!(host.administered_files(), before);
    host.engine
        .set_admin_environment(host.personas.admin_environment());
    host.engine.import_admin_documents().await.unwrap();

    assert_eq!(host.administered_files(), before);
    let state = host.engine.admin_state().unwrap();
    assert_eq!(state.revision, revision);
    assert!(state.files_in_sync);
    assert_eq!(
        host.definition().await["model"]["configured"],
        "mock/mock-model"
    );
}

// Given a replacement the database committed, and a crash before its files were all renamed
// When the host starts again
// Then the persona and runtime files all hold what the database says, and the journal is gone
#[tokio::test]
async fn a_replacement_interrupted_after_the_database_commit_is_completed_at_start() {
    let host = administered(&[("budget.md", BUDGET_AUTO)]).await;
    let revision = host.engine.admin_state().unwrap().revision;
    let before = host.administered_files();
    assert_eq!(
        host.replace_mock_model("mock/other-model").await.status(),
        StatusCode::OK
    );
    let committed = host.administered_files();
    assert_ne!(committed["budget.md"], before["budget.md"]);
    assert_ne!(committed["config.json"], before["config.json"]);

    // The crash: the journal is as the replacement wrote it, but the files did not all land.
    for name in ["models.json", "config.json"] {
        std::fs::write(host.dirs.config_dir.join(name), &before[name]).unwrap();
    }
    std::fs::write(
        host.dirs.personas_dir.join("budget.md"),
        &before["budget.md"],
    )
    .unwrap();
    let models = host.json_file(&host.dirs.config_dir, "models.json");
    let mut config = host.json_file(&host.dirs.config_dir, "config.json");
    config["agents"][profile::AGENT]["model"] = json!("mock/other-model");
    host.personas
        .admin_environment()
        .install_replacement(
            &models,
            &config,
            revision,
            &[(
                "budget".to_owned(),
                (before["budget.md"].clone(), committed["budget.md"].clone()),
            )]
            .into(),
        )
        .unwrap();
    std::fs::write(
        host.dirs.personas_dir.join("budget.md"),
        &before["budget.md"],
    )
    .unwrap();
    std::fs::write(
        host.dirs.config_dir.join("config.json"),
        &before["config.json"],
    )
    .unwrap();
    let crashed = host.administered_files();
    assert!(crashed.contains_key(".admin-save.json"));
    assert_eq!(crashed["budget.md"], before["budget.md"]);

    // Repaired by the start itself, before the screen reads anything.
    let host = host.restart_recovering().await;
    assert_eq!(host.administered_files(), committed);
    host.engine
        .set_admin_environment(host.personas.admin_environment());
    host.engine.import_admin_documents().await.unwrap();

    assert_eq!(host.administered_files(), committed);
    let state = host.engine.admin_state().unwrap();
    assert_eq!(state.revision, revision + 1);
    assert!(state.files_in_sync);
    assert_eq!(
        host.definition().await["model"]["configured"],
        "mock/other-model"
    );
}

// Given two personas on one model, and a destination model the runtime's own catalogue file does
//   not hold
// When the owner replaces the model
// Then the persona editor refuses it as 422 `persona_refused`, and no assignment, runtime file,
//   persona file or card changed
#[tokio::test]
async fn a_persona_the_editor_refuses_stops_the_replacement_with_nothing_written() {
    let host = administered(&[("budget.md", BUDGET_AUTO), ("shopper.md", SHOPPER_ON_MODEL)]).await;
    let mut models = host.json_file(&host.dirs.config_dir, "models.json");
    models["models"]
        .as_object_mut()
        .unwrap()
        .remove("mock/other-model");
    std::fs::write(host.dirs.models_path(), models.to_string()).unwrap();
    let state = host.engine.admin_state().unwrap();
    let files = host.administered_files();

    let response = host.replace_mock_model("mock/other-model").await;

    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let answer = json_body(response).await;
    assert_eq!(answer["errors"][0]["code"], "persona_refused", "{answer}");
    assert_eq!(host.administered_files(), files);
    assert_eq!(host.engine.admin_state().unwrap(), state);
    let cards = json_body(host.read("/api/v1/cards").await).await;
    assert_eq!(cards["items"], json!([]));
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
    let state = host.engine.admin_state().unwrap();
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
    assert_eq!(host.engine.admin_state().unwrap(), state);
    assert_eq!(
        host.definition().await["model"]["configured"],
        "mock/mock-model"
    );
}

// Given Budget on a model but no running service for it (the host opened the Coordinator alone),
//   while the model's usage names Budget
// When the owner replaces the model
// Then Budget's definition is rewritten with the others, so no persona is reported as changed
//   and left on the old model
#[tokio::test]
async fn a_persona_without_a_running_service_is_replaced_like_the_others() {
    let host = administered(&[("budget.md", BUDGET_AUTO)]).await;
    let host = host.restart_only(&[Persona::Coordinator]).await;
    assert!(host.personas.service(Persona::Budget).is_none());
    host.engine
        .set_admin_environment(host.personas.admin_environment());
    let revision = host.engine.admin_state().unwrap().revision;

    let response = host.replace_mock_model("mock/other-model").await;

    assert_eq!(response.status(), StatusCode::OK);
    let result = json_body(response).await;
    assert_eq!(result["changed"]["personas"], json!(["budget"]), "{result}");
    let file = std::fs::read_to_string(host.dirs.personas_dir.join("budget.md")).unwrap();
    assert!(file.contains("mock/other-model"), "{file}");
    assert!(!file.contains("mock/mock-model"), "{file}");
    assert_eq!(host.engine.admin_state().unwrap().revision, revision + 1);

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
    dirs: AssistantDirs,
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

#[path = "host_persona_editor/mcp_sheet.rs"]
mod mcp_sheet;

#[path = "host_persona_editor/settings_tools.rs"]
mod settings_tools;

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
fn configure(dirs: &AssistantDirs, base: &str) {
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
            .prefix("assistant-dynamic-")
            .tempdir_in(std::env::temp_dir())
            .unwrap();
        let dirs = AssistantDirs::under(&root.path().join("assistant")).unwrap();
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
        dirs: AssistantDirs,
        engine: Engine,
        clock: Arc<HandClock>,
        provider: MockServer,
        cookie: String,
        only: Option<&[Persona]>,
    ) -> Self {
        let personas = match only {
            Some(only) => PersonaHost::start_only(&dirs, None, only, &engine, Presence::Owner),
            None => PersonaHost::start(&dirs, None, &engine, Presence::Owner),
        }
        .unwrap();
        let config = HostConfig {
            listen: "127.0.0.1:8711".parse().unwrap(),
            public_origin: None,
        };
        let state = HostState::new(engine.clone(), dirs.browser_db(), TOKEN.into(), &config)
            .unwrap()
            .with_assistant_dirs(&dirs)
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
        self.restart_with(false, None).await
    }

    /// [`Host::restart`] with services for `only` alone, as a host that opens one persona does;
    /// every definition is still in the roster.
    async fn restart_only(self, only: &[Persona]) -> Self {
        self.restart_with(false, Some(only)).await
    }

    /// [`Host::restart`] as the server starts: an interrupted administration save is repaired
    /// before the personas read their files.
    async fn restart_recovering(self) -> Self {
        self.restart_with(true, None).await
    }

    async fn restart_with(self, recover: bool, only: Option<&[Persona]>) -> Self {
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
            if !matches!(engine, Err(assistant_engine::EngineError::InUse(_))) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
            engine = open();
        }
        let engine = engine.unwrap();
        if recover {
            engine
                .recover_admin_files(&HostAdmin::new(
                    dirs.config_dir.clone(),
                    dirs.models_path(),
                    dirs.personas_dir.clone(),
                    Roster::builtin(),
                    Default::default(),
                ))
                .unwrap();
        }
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
        let headers = [
            ("cookie", self.cookie.as_str()),
            ("x-assistant-request", "1"),
        ];
        self.send("GET", path, "", &headers).await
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
        self.allow_cards(persona, id, events).await;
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

    /// Answers `allow_once` to every permission card of `persona`'s conversation `id` until its
    /// turn ends without one; `events` are those of the turn so far.
    async fn allow_cards(&self, persona: &str, id: &str, events: Vec<Value>) {
        self.answer_cards(persona, id, events, "allow_once").await;
    }

    /// Answers `decision` to every permission card of `persona`'s conversation `id` until its
    /// turn ends without one.
    async fn answer_cards(&self, persona: &str, id: &str, mut events: Vec<Value>, decision: &str) {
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
                    &format!("/api/v1/personas/{persona}/conversations/{id}/permissions/{request}"),
                    &json!({"decision": decision, "call_digest": asked["call_digest"],
                            "turn_id": asked["turn_id"]}),
                )
                .await;
            assert_eq!(answered.status(), StatusCode::OK);
            events = self.until_turn_end(persona, id, cursor).await;
        }
        panic!("the cards never stopped");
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
//   fetch and bash available but not granted, the engine's groups unavailable with their
//   reason, the default root,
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
            "memory",
            "displays",
            "tasks",
            "reminders",
            "introspection",
            "settings",
            "connections",
            "delegation",
            "missions",
            "extensions",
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
            .contains("Coordinator only")
    );
    let system = group("system");
    assert!(
        system["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "request_secret" && t["available"] == false)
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
async fn a_saved_edit_reaches_new_and_open_conversations_without_a_restart() {
    let host = Host::new().await;
    let earlier = host.create("budget").await;
    let coordinator = host.create("coordinator").await;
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
    assert!(text.contains("groups:\n  - \"files\"\n"), "{text}");
    assert!(!text.contains("\"read\": true"), "{text}");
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
    assert!(text.contains("mcp_servers:\n  - \"searxng\"\n"), "{text}");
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
    for persona in ["budget", "ops", "coordinator"] {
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
            assistant::engine_tools::READS
                .into_iter()
                .chain(assistant::engine_tools::WRITES)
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
        text.contains("\"task_create\": true") && !text.contains("workflow"),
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

    let forged =
        r#"call task_create {"title": "Forgé", "category": "achats", "creator": "coordinator"}"#;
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
// Then the timer names Shopper and that conversation (never from the model's arguments, which
//   cannot name another); at the deadline one notice appears for that conversation, and the
//   model is not called again; Budget, not granted, is never offered the tools
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persona_sets_a_reminder_tied_to_its_conversation() {
    let model = support::scripted_model().await;
    let host = Host::with_provider(model, None).await;
    let worker = tokio::spawn(host.engine.clone().run_timers());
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
    let forged = r#"call timer_create {"label": "x", "in_minutes": 5, "conversation": "other"}"#;
    let requests = host.turn_all("shopper", &id, forged).await;
    assert!(tool_result(requests.last().unwrap()).contains("unknown field"));
    let ask = r#"call timer_create {"label": "Appeler le plombier", "in_minutes": 240}"#;
    let requests = host.turn_all("shopper", &id, ask).await;
    let offered = support::offered(&requests[0]);
    for tool in ["timers_read", "timer_create", "timer_cancel"] {
        assert!(offered.iter().any(|name| name == tool), "{offered:?}");
    }
    let timers = json_body(host.read("/api/v1/timers").await).await["timers"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(timers.len(), 1, "{timers:?}");
    assert_eq!(
        timers[0]["created_by"],
        json!({"kind": "persona", "id": "shopper"})
    );
    assert_eq!(timers[0]["conversation"], json!(id));
    assert_eq!(timers[0]["label"], "Appeler le plombier");

    let calls = host.provider.received_requests().await.unwrap().len();
    host.clock.advance(Duration::from_secs(4 * 3600));
    let mut notices = Vec::new();
    for _ in 0..100 {
        notices = json_body(host.read("/api/v1/notices").await).await["notices"]
            .as_array()
            .unwrap()
            .clone();
        if !notices.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0]["conversation"], json!(id));
    assert_eq!(
        notices[0]["created_by"],
        json!({"kind": "persona", "id": "shopper"})
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        host.provider.received_requests().await.unwrap().len(),
        calls,
        "a notice calls no model"
    );

    let budget = host.create("budget").await;
    let requests = host.turn_all("budget", &budget, ask).await;
    assert!(
        !support::offered(&requests[0])
            .iter()
            .any(|name| name.starts_with("timer"))
    );
    assert_eq!(
        json_body(host.read("/api/v1/timers?state=all").await).await["timers"]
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
// When the owner grants the Coordinator the introspection group, switches this conversation to
//   another model, and asks it who can search the web, with which tool and which model
// Then before the grant no introspection tool is offered; after it the Coordinator reads each
//   persona's grants and default model, this conversation's model apart from its default, and
//   the search server's exact tools with who may call them, Shopper connected and Budget waiting
//   for a restart; nothing is called on the server, no definition changes, no role text is
//   returned, and no other persona is offered the tools
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_coordinator_introspects_who_can_search_with_what() {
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
    let mut untick = edit_of(&host.definition_of("coordinator").await);
    set_group(&mut untick, "introspection", false, &[]);
    host.save("coordinator", &untick).await;
    let coordinator = host.definition_of("coordinator").await;
    let introspection = group(&coordinator);
    assert_eq!(introspection["whole_allowed"], true);
    assert!(
        introspection["tools"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["granted"] == false && t["available"] == true),
        "{introspection}"
    );
    let before = host.create("coordinator").await;
    let requests = host.turn_all("coordinator", &before, ask).await;
    assert!(
        !support::offered(&requests[0])
            .iter()
            .any(|n| n == "personas_list")
    );

    let mut edit = edit_of(&coordinator);
    set_group(&mut edit, "introspection", true, &[]);
    host.save("coordinator", &edit).await;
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
        ["coordinator", "budget", "ops", "shopper"].map(|p| host.definition_of(p)),
    )
    .await
    .iter()
    .map(|v| v["revision"].clone())
    .collect();

    let id = host.create("coordinator").await;
    let switched = host
        .owner(
            "POST",
            &format!("/api/v1/personas/coordinator/conversations/{id}/model"),
            &json!({"model": "mock/other-model"}),
        )
        .await;
    assert_eq!(switched.status(), StatusCode::OK);

    let requests = host.turn_all("coordinator", &id, ask).await;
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
        host.turn_all("coordinator", &id, "call models_list {}")
            .await
            .last()
            .unwrap(),
    );
    assert_eq!(
        models["this_conversation"]["model"], "mock/other-model",
        "{models}"
    );
    let coordinator_default = models["persona_defaults"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["persona"] == "coordinator")
        .unwrap()["model"]
        .clone();
    assert_eq!(coordinator_default, "mock/mock-model");
    let names: Vec<&str> = models["available"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"mock/other-model"), "{names:?}");
    assert!(!models.to_string().contains("http"), "{models}");

    let servers = tool_json(
        host.turn_all("coordinator", &id, "call mcp_servers {}")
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
        ["coordinator", "budget", "ops", "shopper"].map(|p| host.definition_of(p)),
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
    /// The Coordinator's `mcp_servers` answer about `searxng`, read in conversation `id`.
    async fn searxng(&self, id: &str) -> Value {
        let requests = self
            .turn_all("coordinator", id, "call mcp_servers {}")
            .await;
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

// Given the search server with two tools, the Coordinator granted introspection, Shopper granted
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
    let mut edit = edit_of(&host.definition_of("coordinator").await);
    set_group(&mut edit, "introspection", true, &[]);
    host.save("coordinator", &edit).await;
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

    let id = host.create("coordinator").await;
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

impl Host {
    async fn facts(&self, persona: &str, query: &str) -> Value {
        let response = self
            .read(&format!("/api/v1/personas/{persona}/memory{query}"))
            .await;
        assert_eq!(response.status(), StatusCode::OK);
        json_body(response).await
    }

    /// The system text of a new conversation of `persona`'s first request.
    async fn system_of_new(&self, persona: &str) -> String {
        let id = self.create(persona).await;
        request_parts(&self.turn(persona, &id, "Bonjour").await).0
    }

    async fn set_memory(&self, persona: &str, on: bool) -> Value {
        let mut edit = edit_of(&self.definition_of(persona).await);
        edit["memory"] = json!(on);
        self.save(persona, &edit).await
    }
}

// Given Budget and Shopper, and a fact the owner asks Budget to remember
// When the owner turns Budget's memory off, then on, starts conversations, restarts, searches, turns it off
//   and on, makes an unrelated edit, and removes the fact, through Shopper's route first
// Then the fact reaches a new Budget conversation's request only while the memory is on, never
//   Shopper's; it survives the restart; search finds it; off keeps it listed; an edit without
//   the switch keeps it on; Shopper cannot remove it, Budget's removal takes it out of the next
//   request; the bearer never reads the facts
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owner_tells_a_persona_what_to_remember() {
    const FACT: &str = "Le plafond des courses est de 412 euros par mois";
    let host = Host::new().await;
    assert_eq!(host.definition().await["memory"], true, "on as installed");
    host.set_memory("budget", false).await;
    assert_eq!(host.definition().await["memory"], false);
    let added = host
        .owner(
            "POST",
            "/api/v1/personas/budget/memory",
            &json!({"text": FACT}),
        )
        .await;
    assert_eq!(added.status(), StatusCode::CREATED);
    let fact = json_body(added).await;
    let id = fact["id"].as_str().unwrap().to_owned();
    assert_eq!(fact["text"], FACT);
    let listed = host.facts("budget", "").await;
    assert_eq!(
        (
            listed["enabled"].as_bool(),
            listed["facts"].as_array().unwrap().len()
        ),
        (Some(false), 1)
    );
    assert!(
        host.facts("shopper", "").await["facts"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let bearer = format!("Bearer {TOKEN}");
    let refused = host
        .send(
            "GET",
            "/api/v1/personas/budget/memory",
            "",
            &[("authorization", &bearer)],
        )
        .await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    for bad in [json!({"text": "  "}), json!({"text": "x".repeat(1001)})] {
        let response = host
            .owner("POST", "/api/v1/personas/budget/memory", &bad)
            .await;
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    }
    assert!(
        !host.system_of_new("budget").await.contains("412"),
        "memory is off"
    );

    let saved = host.set_memory("budget", true).await;
    assert_eq!(saved["applied"]["next_message"], json!(["memory"]));
    let text =
        std::fs::read_to_string(definition_file(&host.dirs.personas_dir, Persona::Budget)).unwrap();
    assert!(text.contains("memory: true"), "{text}");
    let system = host.system_of_new("budget").await;
    assert!(
        system.contains("owner_memory") && system.contains("412 euros"),
        "{system}"
    );
    assert!(!host.system_of_new("shopper").await.contains("412"));

    let host = host.restart().await;
    assert!(host.system_of_new("budget").await.contains("412 euros"));
    assert_eq!(
        host.facts("budget", "?q=COURSES").await["facts"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(
        host.facts("budget", "?q=vacances").await["facts"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    host.set_memory("budget", false).await;
    assert!(!host.system_of_new("budget").await.contains("412"));
    assert_eq!(
        host.facts("budget", "").await["facts"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    host.set_memory("budget", true).await;
    let mut unrelated = edit_of(&host.definition().await);
    unrelated["description"] = json!("Budget du foyer");
    host.save("budget", &unrelated).await;
    assert_eq!(host.definition().await["memory"], true);
    assert!(host.system_of_new("budget").await.contains("412 euros"));

    let wrong = host
        .owner(
            "DELETE",
            &format!("/api/v1/personas/shopper/memory/{id}"),
            &json!({}),
        )
        .await;
    assert_eq!(wrong.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        host.facts("budget", "").await["facts"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let removed = host
        .owner(
            "DELETE",
            &format!("/api/v1/personas/budget/memory/{id}"),
            &json!({}),
        )
        .await;
    assert_eq!(removed.status(), StatusCode::OK);
    assert_eq!(json_body(removed).await["removed"], true);
    assert!(
        host.facts("budget", "").await["facts"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(!host.system_of_new("budget").await.contains("412"));
    let again = host
        .owner(
            "DELETE",
            &format!("/api/v1/personas/budget/memory/{id}"),
            &json!({}),
        )
        .await;
    assert_eq!(again.status(), StatusCode::NOT_FOUND);
    host.personas.close().await;
}

// Given Budget's definition file with other header fields and a body
// When the owner reads it, turns automatic tasks on and off, and a bearer tries to change it
// Then the view carries the switch (off) and its note; the save reports the field applied to
//   new conversations at once; the file gains auto_tasks: true keeping every other byte of the
//   header and body, the next view shows it on; turning it off removes the line and restores
//   the original bytes; an absent field keeps it on; the bearer is refused and writes nothing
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
        note.contains("owner or the Coordinator")
            && note.contains("unattended model turn")
            && note.contains("charges")
            && note.contains("workflow")
            && note.contains("asked for an automatic start"),
        "{note}"
    );
    assert_eq!(view["memory"], true, "{view}");
    assert_eq!(view["pending_restart"], json!([]));

    let mut edit = edit_of(&view);
    edit["auto_tasks"] = json!(true);
    let bearer = format!("Bearer {TOKEN}");
    let refused = host
        .send(
            "PUT",
            BUDGET,
            &edit.to_string(),
            &[
                ("authorization", bearer.as_str()),
                ("x-assistant-request", "1"),
                ("origin", ORIGIN),
            ],
        )
        .await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    assert_eq!(json_body(refused).await["code"], "owner_only");
    assert_eq!(std::fs::read(&file).unwrap(), baseline);

    let saved = host.save("budget", &edit).await;
    assert_eq!(saved["auto_tasks"], true, "{saved}");
    assert_eq!(saved["auto_tasks_note"], note);
    assert_eq!(saved["memory"], true, "{saved}");
    assert_eq!(saved["pending_restart"], json!([]));
    assert_eq!(
        saved["applied"],
        json!({"next_message": ["auto_tasks"]}),
        "{saved}"
    );
    let on = String::from_utf8(baseline.clone())
        .unwrap()
        .replace("memory: true\n---", "memory: true\nauto_tasks: true\n---");
    assert_ne!(on.as_bytes(), baseline.as_slice());
    assert_eq!(std::fs::read(&file).unwrap(), on.as_bytes());
    let reread = host.definition().await;
    assert_eq!(reread["auto_tasks"], true, "{reread}");
    assert_eq!(reread["memory"], true, "{reread}");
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
        text.contains("auto_tasks: true") && text.contains("\"Budgets du mois\""),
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
            && text.contains("\"Budgets du mois\""),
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
        let text = BUDGET_AUTO.replace("memory: true\n", &format!("memory: true\n{line}"));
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
// When the host starts, the owner reads and edits it, talks to it, gives it a task and a fact,
//   the Coordinator lists the personas, and the host restarts
// Then the librarian is served with its own isolated service: listed, editable, offered exactly
//   its grants (no Coordinator tool), with its own conversations, memory and tasks, read by the
//   Coordinator's introspection; Budget is untouched; everything survives the restart
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_owner_authored_persona_runs_beside_the_built_in_ones() {
    let model = support::scripted_model().await;
    let host = Host::with_definitions(model, None, &[("bibliothecaire.md", LIBRARIAN)]).await;
    let listed = json_body(host.read("/api/v1/personas").await).await;
    assert_eq!(
        listed,
        json!({"personas": [{"id": "coordinator"}, {"id": "budget"}, {"id": "ops"}, {"id": "shopper"}, {"id": "bibliothecaire"}]})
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

    let fact = host
        .owner(
            "POST",
            "/api/v1/personas/bibliothecaire/memory",
            &json!({"text": "Les romans vont sur l'étagère 7"}),
        )
        .await;
    assert_eq!(fact.status(), StatusCode::CREATED);
    let mut edit = edit_of(&view);
    edit["memory"] = json!(true);
    edit["role"] = json!("You are the librarian, edited. LIBRARIAN-EDITED");
    host.save("bibliothecaire", &edit).await;
    let id2 = host.create("bibliothecaire").await;
    let (system, _, _) = request_parts(&host.turn_all("bibliothecaire", &id2, "Bonjour").await[0]);
    assert!(
        system.contains("LIBRARIAN-EDITED") && system.contains("étagère 7"),
        "{system}"
    );
    assert!(
        !host.facts("budget", "").await["facts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["text"].as_str().unwrap().contains("7"))
    );

    let mut coordinator = edit_of(&host.definition_of("coordinator").await);
    set_group(&mut coordinator, "introspection", true, &[]);
    host.save("coordinator", &coordinator).await;
    let c = host.create("coordinator").await;
    let personas = tool_json(
        host.turn_all("coordinator", &c, "call personas_list {}")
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
    assert!(system.contains("étagère 7"));
    assert!(dirs_have_history(&host.dirs, "bibliothecaire"));
    host.personas.close().await;
}

fn dirs_have_history(dirs: &AssistantDirs, id: &str) -> bool {
    dirs.data_dir.join(format!("personas/{id}.db")).is_file()
}

// Given the Coordinator granted introspection, its persona-authoring skill, a declared search
//   server, and Budget with memory on and a granted task tool
// When the Coordinator loads the skill and drafts a new persona and a change to Budget, and the
//   owner saves each draft through the definition route, then the Budget draft again, then the
//   new persona's draft again, and the host restarts
// Then drafting writes nothing (no file, no persona, no task); each draft is the exact save body
//   on its base revision keeping every unrequested setting; the owner's save applies it, a stale
//   draft is refused, a new persona is created once and served after the restart; a nav-reserved
//   id is refused with its reason
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_coordinator_drafts_personas_and_only_the_owner_saves_them() {
    let mcp = fixture(&[support::SEARCH, support::SIBLING]).await;
    let model = support::scripted_model().await;
    let host = Host::with_provider(model, Some(support::declaration(&mcp))).await;
    let mut coordinator = edit_of(&host.definition_of("coordinator").await);
    set_group(&mut coordinator, "introspection", true, &[]);
    host.save("coordinator", &coordinator).await;
    let mut budget = edit_of(&host.definition().await);
    budget["memory"] = json!(true);
    set_group(&mut budget, "tasks", false, &["tasks_read"]);
    host.save("budget", &budget).await;
    let budget_file = definition_file(&host.dirs.personas_dir, Persona::Budget);
    let budget_bytes = std::fs::read(&budget_file).unwrap();
    let tasks_before = host.board().await.len();

    let id = host.create("coordinator").await;
    let skill = host
        .turn_all("coordinator", &id, "call skill persona-authoring")
        .await;
    let loaded = tool_result(skill.last().unwrap());
    assert!(
        loaded.contains("persona_draft") && loaded.contains("bibliothecaire"),
        "{loaded}"
    );

    let reserved = host
        .turn_all(
            "coordinator",
            &id,
            r#"call persona_draft {"persona": "librarian", "create": true, "description": "x", "role": "y"}"#,
        )
        .await;
    assert!(tool_result(reserved.last().unwrap()).contains("vigie"));

    let create = r#"call persona_draft {"persona": "bibliothecaire", "create": true, "description": "Keeps reading notes", "role": "File and find the owner's reading notes.", "add_tools": ["read", "grep"], "mcp": [{"server": "searxng", "tools": ["searxng_web_search"]}]}"#;
    let new = tool_json(
        host.turn_all("coordinator", &id, create)
            .await
            .last()
            .unwrap(),
    );
    let draft = &new["draft"];
    assert_eq!(
        (draft["kind"].as_str(), draft["base_revision"].as_str()),
        (Some("create"), Some("new")),
        "{new}"
    );
    assert_eq!(new["saved"], false);
    assert_eq!(
        draft["save"]["path"],
        "/api/v1/personas/bibliothecaire/definition"
    );
    assert_eq!(draft["applies"], "at once");
    let new_body = draft["save"]["body"].clone();
    assert!(!host.dirs.personas_dir.join("bibliothecaire.md").exists());

    let change = r#"call persona_draft {"persona": "budget", "description": "Household budget", "role_replace": {"old": "éléments fournis", "new": "chiffres du propriétaire"}, "remove_tools": ["write"]}"#;
    let edit = tool_json(
        host.turn_all("coordinator", &id, change)
            .await
            .last()
            .unwrap(),
    );
    let draft = &edit["draft"];
    assert_eq!(draft["kind"], "edit");
    assert_eq!(draft["base_revision"], host.definition().await["revision"]);
    let body = draft["save"]["body"].clone();
    assert!(
        body.get("memory").is_none(),
        "an unrequested setting stays as it is: {body}"
    );
    assert!(
        body["role"]
            .as_str()
            .unwrap()
            .contains("chiffres du propriétaire")
    );
    let group = |body: &Value, id: &str| {
        body["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["group"] == id)
            .unwrap()
            .clone()
    };
    assert_eq!(
        group(&body, "files")["granted"],
        json!(["read", "grep", "glob", "edit"])
    );
    assert_eq!(group(&body, "tasks")["granted"], json!(["tasks_read"]));
    // Nothing changed yet: no file, no persona, no task, Budget's bytes as they were.
    assert_eq!(std::fs::read(&budget_file).unwrap(), budget_bytes);
    assert_eq!(
        json_body(host.read("/api/v1/personas").await).await["personas"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    assert_eq!(host.board().await.len(), tasks_before);

    // Only the owner's save applies a draft, and once.
    let bearer = format!("Bearer {TOKEN}");
    let refused = host
        .send(
            "PUT",
            BUDGET,
            &body.to_string(),
            &[
                ("authorization", &bearer),
                ("x-assistant-request", "1"),
                ("origin", ORIGIN),
            ],
        )
        .await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    let saved = host.save("budget", &body).await;
    assert_eq!(saved["description"], "Household budget");
    assert_eq!(saved["memory"], true);
    let text = std::fs::read_to_string(&budget_file).unwrap();
    assert!(
        text.contains("memory: true")
            && text.contains("\"tasks_read\": true")
            && !text.contains("\"write\": true"),
        "{text}"
    );
    let stale = host.owner("PUT", BUDGET, &body).await;
    assert_eq!(stale.status(), StatusCode::CONFLICT);
    assert_eq!(json_body(stale).await["code"], "definition_changed");

    let path = "/api/v1/personas/bibliothecaire/definition";
    let created = host.owner("PUT", path, &new_body).await;
    assert_eq!(created.status(), StatusCode::CREATED);
    let created = json_body(created).await;
    assert_eq!(created["created"], true);
    assert!(host.dirs.personas_dir.join("bibliothecaire.md").is_file());
    let again = host.owner("PUT", path, &new_body).await;
    assert_eq!(again.status(), StatusCode::CONFLICT);
    assert_eq!(json_body(again).await["code"], "definition_exists");
    let existing = host
        .owner("PUT", "/api/v1/personas/ops/definition", &new_body)
        .await;
    assert_eq!(json_body(existing).await["code"], "definition_exists");
    assert_eq!(host.board().await.len(), tasks_before);

    let host = host.restart().await;
    assert_eq!(
        json_body(host.read("/api/v1/personas").await).await["personas"]
            .as_array()
            .unwrap()
            .len(),
        5
    );
    let view = host.definition_of("bibliothecaire").await;
    assert_eq!(view["description"], "Keeps reading notes");
    let mut names = granted_names(&view);
    names.sort();
    assert_eq!(names, ["grep", "read"]);
    assert_eq!(
        view["mcp"]["servers"][0]["granted"],
        json!([support::SEARCH])
    );
    host.personas.close().await;
}

// Given the Coordinator granted introspection
// When it drafts a new persona with an unknown model, then with a valid chat model, and the
//   owner saves the valid draft and the host restarts
// Then the unknown model is refused naming the model, nothing is written and the conversation
//   goes on; the valid draft is saved once, and after the restart the new persona's
//   conversation runs on that model
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_drafted_persona_keeps_an_explicit_model() {
    let model = support::scripted_model().await;
    let host = Host::with_provider(model, None).await;
    let mut coordinator = edit_of(&host.definition_of("coordinator").await);
    set_group(&mut coordinator, "introspection", true, &[]);
    host.save("coordinator", &coordinator).await;
    let id = host.create("coordinator").await;
    let draft = |model: &str| {
        format!(
            r#"call persona_draft {{"access": "full", "add_tools": ["read", "grep"], "create": true, "description": "Classe les notes de lecture", "model": "{model}", "persona": "bibliothecaire", "role": "Tu classes les notes de lecture et cites tes sources."}}"#
        )
    };
    let refused = host.turn_all("coordinator", &id, &draft("mock/nope")).await;
    let refused = tool_result(refused.last().unwrap());
    assert!(refused.contains("model:"), "{refused}");
    assert!(!host.dirs.personas_dir.join("bibliothecaire.md").exists());
    assert!(!host.dirs.persona_roots.join("bibliothecaire").exists());

    let drafted = host
        .turn_all("coordinator", &id, &draft("mock/other-model"))
        .await;
    let drafted = tool_json(drafted.last().unwrap());
    let save = &drafted["draft"]["save"];
    assert_eq!(save["body"]["model"], "mock/other-model", "{drafted}");
    assert!(!host.dirs.personas_dir.join("bibliothecaire.md").exists());
    assert!(!host.dirs.persona_roots.join("bibliothecaire").exists());
    let created = host
        .owner("PUT", save["path"].as_str().unwrap(), &save["body"])
        .await;
    assert_eq!(created.status(), StatusCode::CREATED);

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
//   for a Python computation and a fetch, answering the cards the permission flow raises once;
//   answers Always on a card; rejects one; then revokes bash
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

    // Always is refused (a card answered here allows one call); a rejected command never runs.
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
        "/api/v1/personas/budget/conversations/{id}/permissions/{}",
        asked["request_id"].as_str().unwrap()
    );
    let always = host
        .owner("POST", &path, &json!({"decision": "allow_always", "call_digest": asked["call_digest"], "turn_id": asked["turn_id"]}))
        .await;
    assert_eq!(always.status(), StatusCode::CONFLICT);
    assert_eq!(json_body(always).await["code"], "permission_once_only");
    host.answer_cards("budget", &id, events, "reject").await;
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
// Then the first runs with no card, as nav runs it, and the second waits on the owner's card:
//   the assistant adds no rule of its own to nav's flow
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_shell_follows_navs_permission_flow() {
    for (judge, card) in [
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
        assert_eq!(asked, card, "{judge:?}");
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
            .env("BOSCO_TOKEN", SENTINEL_TOKEN)
            .env("BOSCO_OMNIROUTE_KEY", SENTINEL_KEY)
            .status()
            .unwrap();
        assert!(status.success(), "the child test failed");
        return;
    }
    assert_eq!(std::env::var("BOSCO_TOKEN").as_deref(), Ok(SENTINEL_TOKEN));
    let model = support::scripted_model().await;
    let host = Host::with_provider(model, None).await;
    host.grant_outside().await;
    let id = host.create("budget").await;
    let python = r#"call bash python3 -c 'import os; print(os.environ.get("BOSCO_TOKEN", "absent"), os.environ.get("BOSCO_OMNIROUTE_KEY", "absent"), "PATH" in os.environ)'"#;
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
    use assistant_engine::ports::agents::{
        AgentCallObserver, AgentCallOutcome, AgentRequest, BoundedAgentRequest, CallRecord,
    };
    struct Recorded;
    impl AgentCallObserver for Recorded {
        fn dispatched<'a>(&'a self, _: &'a str, _: &'a str) -> CallRecord<'a> {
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
            .env("BOSCO_TOKEN", SENTINEL_TOKEN)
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
        "BOSCO_TOKEN",
        "UNKNOWN_TO_THE_ASSISTANT",
        CREDENTIAL_CHILD,
        "CARGO_MANIFEST_DIR",
        "sentinel",
    ] {
        assert!(!printed.contains(name), "{name} is shown");
    }
    host.personas.close().await;
}

/// Shopper as installed, but on the second model and with its memory on.
const SHOPPER_OTHER: &str = "---\ndescription: Compares shopping choices\nmodel: mock/other-model\nmemory: true\nmcp:\n  - server: searxng\n    tool: searxng_web_search\ntools:\n  read: true\n  grep: true\n  glob: true\n  write: true\n  edit: true\n  bash: true\n  task_create: true\n---\nHelp compare shopping choices using available information. SHOPPER-CONTRACT\n";

impl Host {
    /// Grants the Coordinator `persona_delegate` from Personas.
    async fn grant_delegation(&self) {
        let mut edit = edit_of(&self.definition_of("coordinator").await);
        set_group(&mut edit, "delegation", false, &["persona_delegate"]);
        self.save("coordinator", &edit).await;
    }

    /// The Coordinator's call delegating `goal` to `persona`, as its scripted model reads it.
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

// Given the search server, Shopper on the second model with its memory on, a fact for it, its
//   search, bash and task_create granted, an owner-authored bibliothecaire, a task the owner had
//   assigned to Shopper, the Coordinator granted persona_delegate, and an Instinct layer that
//   finds every call requested and read-only
// When the owner asks the Coordinator to delegate a web comparison to Shopper, then a shell
//   command and a task creation to Shopper, then a summary to bibliothecaire
// Then Shopper's turn runs in its own new conversation, in its own folder, on its own model,
//   role and memory, with its own tools (no delegation of its own), calls the granted search,
//   and its answer comes back as the Coordinator's tool result with the task's id; the task is
//   the Coordinator's, assigned to Shopper, done, with the conversation and the search as its
//   evidence; the shell runs and the task creation is refused in the delegated turn; the owner's
//   earlier task is untouched; bibliothecaire is delegated to the same way
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_coordinator_delegates_a_web_comparison_to_shopper() {
    const FACT: &str = "Le budget chaises est de 90 euros";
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
    let added = host
        .owner(
            "POST",
            "/api/v1/personas/shopper/memory",
            &json!({"text": FACT}),
        )
        .await;
    assert_eq!(added.status(), StatusCode::CREATED);
    let earlier = host
        .engine
        .create_owner_task(
            assistant_engine::NewTask {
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

    let id = host.create("coordinator").await;
    let goal = format!("call {} chaises de bureau", support::SEARCH_WIRE);
    let requests = host
        .turn_all("coordinator", &id, &Host::delegating("shopper", &goal))
        .await;
    assert!(
        support::offered(of_model(&requests, "mock-model")[0])
            .contains(&"persona_delegate".to_owned())
    );
    let shopper = of_model(&requests, "other-model");
    assert!(!shopper.is_empty(), "Shopper's turn ran on its own model");
    let (system, tools, _) = request_parts(shopper[0]);
    assert!(
        system.contains("SHOPPER-CONTRACT") && system.contains(FACT),
        "{system}"
    );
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
    assert_eq!(
        task["creator"],
        json!({"kind": "persona", "id": "coordinator"})
    );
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
        "coordinator",
        &id,
        &Host::delegating("shopper", &format!("call bash touch {}", marker.display())),
    )
    .await;
    assert!(marker.exists());
    let creation = r#"call task_create {"title": "x", "description": "", "category": "c", "assignee": "owner"}"#;
    let requests = host
        .turn_all("coordinator", &id, &Host::delegating("shopper", creation))
        .await;
    let refused = tool_result(of_model(&requests, "other-model").last().unwrap());
    assert!(
        refused.contains("only in the owner's own conversations"),
        "{refused}"
    );
    let all = host
        .engine
        .tasks(&assistant_api::web::TaskQuery::default())
        .unwrap();
    assert_eq!(all.items.len(), 4, "the earlier task and three delegations");
    assert!(
        all.items
            .iter()
            .all(|t| t.creator.kind != "persona" || t.creator.id.as_deref() == Some("coordinator"))
    );
    assert_eq!(
        host.engine.task(&earlier.item.id).unwrap().unwrap(),
        earlier
    );

    let requests = host
        .turn_all(
            "coordinator",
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

/// A model that, for the Coordinator, calls persona_delegate with the JSON argument the owner's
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

// Given the Coordinator granted persona_delegate and a persona whose turn ends without any text
// When the Coordinator delegates a goal to that persona
// Then the task is failed with the empty-answer reason and the Coordinator receives
//   delegation_failed, not done with an empty answer
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delegated_turn_that_ends_without_text_fails_its_task() {
    let model = model_with_an_empty_delegated_answer().await;
    let host = Host::build(model, None, &[("shopper.md", PLAIN_SHOPPER)], false).await;
    host.grant_delegation().await;
    let id = host.create("coordinator").await;
    let requests = host
        .turn_all(
            "coordinator",
            &id,
            &Host::delegating("shopper", "empty-answer"),
        )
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

// Given the Coordinator, and no Instinct layer, so every call asks the owner
// When it calls persona_delegate before the grant; then granted, the owner rejects its card;
//   names a missing persona; itself; Budget for a goal whose granted search needs the owner's
//   approval
// Then ungranted it is neither offered nor run; a rejected call starts nothing; a missing or
//   self target is refused before anything starts; Budget's card is never answered: its
//   conversation is stopped, the call reported blocked with the tool to allow, and the task
//   blocked with that reason; the search never ran
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delegation_fails_cleanly() {
    let mcp = support::mcp_server().await;
    let model = support::scripted_model().await;
    let host = Host::with_provider(model, Some(support::declaration(&mcp))).await;
    let id = host.create("coordinator").await;
    let call = Host::delegating("shopper", "Compare");
    let requests = host.turn_all("coordinator", &id, &call).await;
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
    // The grant reaches the Coordinator's next conversations.
    let id = host.create("coordinator").await;
    let found = host
        .personas
        .roster()
        .persona("coordinator")
        .cloned()
        .unwrap();
    let service = host.personas.service(&found).unwrap();
    let cursor = service
        .session_summary(id.parse().unwrap())
        .await
        .unwrap()
        .current_seq;
    let sent = host
        .owner(
            "POST",
            &format!("/api/v1/personas/coordinator/conversations/{id}/messages"),
            &json!({"content": [{"type": "text", "text": call}]}),
        )
        .await;
    assert_eq!(sent.status(), StatusCode::OK);
    let events = host.until_turn_end("coordinator", &id, cursor).await;
    assert!(
        events.iter().any(|e| e["kind"] == "permission.requested"),
        "without an Instinct layer the flow asks the owner"
    );
    host.answer_cards("coordinator", &id, events, "reject")
        .await;
    assert_eq!(host.conversation_count("shopper").await, 0);
    let none = assistant_api::web::TaskQuery::default();
    assert!(host.engine.tasks(&none).unwrap().items.is_empty());

    for (target, code) in [
        ("nobody", "unknown_persona"),
        ("coordinator", "self_delegation"),
    ] {
        let requests = host
            .turn_all("coordinator", &id, &Host::delegating(target, "Compare"))
            .await;
        let result = tool_result(requests.last().unwrap());
        assert!(result.contains(code), "{result}");
    }
    assert!(host.engine.tasks(&none).unwrap().items.is_empty());

    let goal = format!("call {} lampes", support::SEARCH_WIRE);
    let requests = host
        .turn_all("coordinator", &id, &Host::delegating("shopper", &goal))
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
        "the blocked conversation is stopped, not left on its card"
    );
    host.personas.close().await;
}

impl Host {
    /// Schedules `body` as the owner; returns the answer's status and body.
    async fn schedule(&self, body: &Value) -> (StatusCode, Value) {
        let response = self.owner("POST", "/api/v1/missions", body).await;
        let status = response.status();
        (status, json_body(response).await)
    }

    /// Every mission, newest first.
    async fn missions(&self) -> Vec<Value> {
        json_body(self.read("/api/v1/missions?state=all").await).await["missions"]
            .as_array()
            .unwrap()
            .clone()
    }

    /// Mission `id` once its last task is no longer running, within 30 s.
    async fn settled(&self, id: &str) -> Value {
        for _ in 0..600 {
            let mission = self
                .missions()
                .await
                .into_iter()
                .find(|m| m["id"] == id)
                .unwrap();
            let state = &mission["last_task"]["state"];
            if !state.is_null() && state != "running" {
                return mission;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("mission {id} never settled");
    }

    /// `POST /api/v1/missions/{id}/stop` with its empty body.
    async fn stop_mission(&self, id: &str) -> Response {
        self.send(
            "POST",
            &format!("/api/v1/missions/{id}/stop"),
            "",
            &[
                ("cookie", &self.cookie),
                ("x-assistant-request", "1"),
                ("origin", ORIGIN),
            ],
        )
        .await
    }

    async fn task_count(&self) -> usize {
        self.engine
            .tasks(&assistant_api::web::TaskQuery::default())
            .unwrap()
            .items
            .len()
    }
}

// Given the host's mission worker running on a clock the test moves, an Instinct layer that
//   finds every call requested and read-only, no browser, a task the owner had assigned to
//   Shopper and a passive timer due with the first mission
// When the owner schedules Shopper, in 30 minutes, to write a unique line in its folder; then
//   Budget every 15 minutes; stops Budget's; and the host restarts
// Then nothing runs early; at the deadline Shopper's own turn writes the line in its own folder,
//   from the owner's schedule, never a Coordinator conversation; the task is the owner's,
//   assigned to Shopper, done, with the mission, conversation and tool as evidence; the timer
//   leaves its notice and nothing else; Budget fires once per interval, and never after the
//   stop; after the restart nothing fires again and the earlier tasks are unchanged
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owner_schedules_missions_that_run_without_a_browser() {
    const LINE: &str = "MISSION-LINE-5150";
    let judge = support::Judge {
        requested: 1.0,
        read_only: 1.0,
    };
    let model = support::scripted_model_judging(Some(judge)).await;
    let host = Host::build(model, None, &[], true).await;
    let worker = tokio::spawn(host.personas.run_missions(host.engine.clone()));
    let earlier = host
        .engine
        .create_owner_task(
            assistant_engine::NewTask {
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
    let timer = host
        .owner(
            "POST",
            "/api/v1/timers",
            &json!({"label": "Rappel", "in_minutes": 30}),
        )
        .await;
    assert_eq!(timer.status(), StatusCode::CREATED);

    let (status, refused) = host
        .schedule(&json!({"persona": "nobody", "goal": "x", "in_minutes": 30}))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    let (status, _) = host
        .schedule(&json!({"persona": "shopper", "goal": "x", "in_minutes": 30, "run_as": "owner"}))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let goal = format!(r#"call write {{"path": "mission.txt", "content": "{LINE}"}}"#);
    let (status, mission) = host
        .schedule(
            &json!({"persona": "shopper", "goal": goal, "title": "Shortlist", "in_minutes": 30}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{mission}");
    assert_eq!(
        (
            mission["kind"].as_str(),
            mission["state"].as_str(),
            mission["title"].as_str()
        ),
        (Some("once"), Some("active"), Some("Shortlist"))
    );
    assert!(mission["next_due_at"].is_string() && mission["last_task"].is_null());
    let id = mission["id"].as_str().unwrap().to_owned();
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
    assert_eq!(task["category"], "mission");
    assert_eq!(task["creator"], json!({"kind": "owner"}));
    assert_eq!(
        task["assignee"],
        json!({"kind": "persona", "id": "shopper"})
    );
    assert_eq!(task["data"], json!({"mission_id": id}));
    assert_eq!(task["result"], json!({"answer": "done"}));
    let evidence: Vec<&str> = task["evidence"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e.as_str().unwrap())
        .collect();
    assert_eq!(evidence[0], format!("mission:{id}"));
    assert!(
        evidence[1].starts_with("conversation:shopper/"),
        "{evidence:?}"
    );
    assert_eq!(evidence[2], "tool:write");
    let root = host.dirs.persona_roots.join("shopper");
    assert_eq!(
        std::fs::read_to_string(root.join("mission.txt")).unwrap(),
        LINE
    );
    assert_eq!(host.conversation_count("coordinator").await, 0);
    // The mission left no notice; the timer, fired as its own worker fires it, leaves one.
    let notices = json_body(host.read("/api/v1/notices").await).await;
    assert_eq!(notices["notices"], json!([]));
    let model_calls = support::model_requests(&host.provider).await.len();
    assert_eq!(host.engine.fire_due_timers().await.unwrap(), 1);
    assert_eq!(
        support::model_requests(&host.provider).await.len(),
        model_calls
    );
    let notices = json_body(host.read("/api/v1/notices").await).await;
    assert_eq!(notices["notices"].as_array().unwrap().len(), 1, "{notices}");
    let requests = support::model_requests(&host.provider).await;
    let brief = requests
        .iter()
        .flat_map(|r| r["messages"].as_array().unwrap().clone())
        .filter(|m| m["role"] == "user")
        .map(|m| m["content"].to_string())
        .find(|c| c.contains(LINE))
        .unwrap();
    assert!(
        brief.contains("The owner scheduled the mission below"),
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
    let stopped = host.stop_mission(&budget).await;
    assert_eq!(stopped.status(), StatusCode::OK);
    let stopped = json_body(stopped).await;
    assert_eq!(stopped["state"], "stopped");
    assert!(stopped["next_due_at"].is_null());
    let again = host.stop_mission(&budget).await;
    assert_eq!(again.status(), StatusCode::CONFLICT);
    host.clock.advance(Duration::from_secs(45 * 60));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        host.task_count().await,
        tasks,
        "a stopped mission never fires"
    );
    let active = json_body(host.read("/api/v1/missions").await).await;
    assert_eq!(active["missions"], json!([]));

    worker.abort();
    let before: Vec<Value> = host.missions().await;
    let snapshot = host
        .engine
        .tasks(&assistant_api::web::TaskQuery::default())
        .unwrap()
        .items;
    let host = host.restart().await;
    assert_eq!(host.engine.fail_interrupted_delegations().await.unwrap(), 0);
    let worker = tokio::spawn(host.personas.run_missions(host.engine.clone()));
    host.clock.advance(Duration::from_secs(3600));
    tokio::time::sleep(Duration::from_millis(300)).await;
    let after = host
        .engine
        .tasks(&assistant_api::web::TaskQuery::default())
        .unwrap()
        .items;
    assert_eq!(after, snapshot, "a restart replays nothing");
    assert_eq!(host.missions().await, before);
    assert_eq!(
        host.engine.task(&earlier.item.id).unwrap().unwrap(),
        earlier
    );
    worker.abort();
    host.personas.close().await;
}

// Given a scheduled mission whose Shopper conversation is parked before publication
// When the bounded opening misses LEASE_MARGIN
// Then the mission's task fails with a reason saying the conversation could not be opened in
//   time, keeps only the mission evidence, no model was called, and the session published after
//   the deadline is closed
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_mission_whose_conversation_does_not_open_in_time_fails_and_closes_the_late_session() {
    let host = Host::new().await;
    let (status, mission) = host
        .schedule(&json!({"persona": "shopper", "goal": "Bonjour", "in_minutes": 1}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{mission}");
    let service = host.personas.service(Persona::Shopper).unwrap().clone();
    let barrier = withnav_harness::session::ChildPreparationBarrier::default();
    service.pause_root_publication(barrier.clone());
    host.clock.advance(Duration::from_secs(60));
    let mut started = host.personas.fire_due_missions(&host.engine).await;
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
        json!([format!("mission:{}", mission["id"].as_str().unwrap())]),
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
// When a mission's turn calls a tool that needs the owner's card
// Then the card is never answered: the task is blocked with the tool to allow, and the tool
//   never ran
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mission_needing_the_owner_is_reported_blocked() {
    let model = support::scripted_model().await;
    let host = Host::with_provider(model, None).await;
    let goal = r#"call write {"path": "blocked.txt", "content": "never"}"#;
    let (status, mission) = host
        .schedule(&json!({"persona": "shopper", "goal": goal, "in_minutes": 1}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{mission}");
    host.clock.advance(Duration::from_secs(60));
    let started = host.personas.fire_due_missions(&host.engine).await;
    assert_eq!(started.len(), 1);
    for turn in started {
        turn.await.unwrap();
    }
    let fired = host.settled(mission["id"].as_str().unwrap()).await;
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
    use assistant_engine::ports::clock::Clock;
    // Whole milliseconds, as the engine keeps instants.
    let now = time::OffsetDateTime::from(host.clock.now());
    let ms = now.unix_timestamp_nanos() / 1_000_000 + i128::from(minutes) * 60_000;
    time::OffsetDateTime::from_unix_timestamp_nanos(ms * 1_000_000)
        .unwrap()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap()
}

/// The Coordinator's tool names of the `missions` group a request offered.
fn mission_tools(request: &Value) -> Vec<String> {
    support::offered(request)
        .into_iter()
        .filter(|t| t.starts_with("mission"))
        .collect()
}

// Given the Coordinator as installed and a scripted model; no mission worker runs
// When the owner grants it mission_draft alone, then missions_read too; asks for drafts in 4
//   hours, every 15 minutes, at an instant, and wrong ones; saves one draft's body as the owner;
//   and lists the missions from the conversation
// Then neither tool is offered before its own grant and Budget may hold neither; each draft is
//   the exact owner's request, checked, with its first deadline if saved now, and says nothing
//   is scheduled; a wrong one is refused field by field; until the owner's save no mission,
//   task or Shopper conversation exists; the owner's save schedules exactly the draft, and
//   missions_read lists it
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_coordinator_drafts_a_mission_only_the_owner_saves() {
    let model = support::scripted_model().await;
    let host = Host::with_provider(model, None).await;
    let budget = host.definition().await;
    let group = budget["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["id"] == "missions")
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
    let id = host.create("coordinator").await;
    let requests = host.turn_all("coordinator", &id, "Bonjour").await;
    assert!(mission_tools(&requests[0]).is_empty());

    let mut edit = edit_of(&host.definition_of("coordinator").await);
    set_group(&mut edit, "missions", false, &["mission_draft"]);
    host.save("coordinator", &edit).await;
    let id = host.create("coordinator").await;
    let draft = |args: Value| format!("call mission_draft {args}");
    let goal = "Vérifie ma liste de courses";
    let requests = host
        .turn_all(
            "coordinator",
            &id,
            &draft(json!({"persona": "shopper", "goal": goal, "in_minutes": 240})),
        )
        .await;
    assert_eq!(mission_tools(&requests[0]), ["mission_draft"]);
    assert!(!support::offered(&requests[0]).contains(&"persona_delegate".to_owned()));
    let once = tool_json(requests.last().unwrap());
    assert_eq!(once["saved"], false);
    assert_eq!(once["draft"]["status"], "not_scheduled");
    let body = json!({"persona": "shopper", "goal": goal, "title": goal, "in_minutes": 240});
    assert_eq!(once["draft"]["mission"], body);
    assert_eq!(
        once["draft"]["save"],
        json!({"method": "POST", "path": "/api/v1/missions", "body": body})
    );
    assert_eq!(
        once["draft"]["schedule"],
        json!({"kind": "once", "every_minutes": null, "relative_to_save": true,
               "first_due_if_saved_now": in_minutes(&host, 240)})
    );
    assert!(
        once["note"]
            .as_str()
            .unwrap()
            .contains("Nothing is scheduled")
    );

    let requests = host
        .turn_all(
            "coordinator",
            &id,
            &draft(
                json!({"persona": "shopper", "goal": "Relève les prix", "title": "Prix",
                          "every_minutes": 15}),
            ),
        )
        .await;
    let every = tool_json(requests.last().unwrap());
    assert_eq!(
        every["draft"]["mission"],
        json!({"persona": "shopper", "goal": "Relève les prix", "title": "Prix", "every_minutes": 15})
    );
    assert_eq!(every["draft"]["schedule"]["kind"], "every");
    assert_eq!(every["draft"]["schedule"]["every_minutes"], 15);
    assert_eq!(
        every["draft"]["schedule"]["first_due_if_saved_now"],
        in_minutes(&host, 15)
    );
    let at = in_minutes(&host, 120);
    let requests = host
        .turn_all(
            "coordinator",
            &id,
            &draft(json!({"persona": "shopper", "goal": "Compare", "at": at})),
        )
        .await;
    let absolute = tool_json(requests.last().unwrap());
    assert_eq!(absolute["draft"]["mission"]["at"], at);
    assert_eq!(absolute["draft"]["schedule"]["relative_to_save"], false);
    assert_eq!(absolute["draft"]["schedule"]["first_due_if_saved_now"], at);

    for (args, path) in [
        (
            json!({"persona": "nobody", "goal": "x", "in_minutes": 5}),
            "persona",
        ),
        (
            json!({"persona": "shopper", "goal": "x", "in_minutes": 5, "at": at}),
            "at",
        ),
        (
            json!({"persona": "shopper", "goal": "x", "at": "2020-01-01T00:00:00Z"}),
            "at",
        ),
        (json!({"persona": "shopper", "goal": "x"}), "in_minutes"),
    ] {
        let requests = host.turn_all("coordinator", &id, &draft(args)).await;
        let refused = tool_json(requests.last().unwrap());
        assert_eq!(refused["error"]["code"], "invalid_mission", "{refused}");
        let output: Value = serde_json::from_str(refused["output"].as_str().unwrap()).unwrap();
        assert_eq!(output["saved"], false);
        assert_eq!(output["errors"][0]["path"], path, "{output}");
    }
    let requests = host
        .turn_all(
            "coordinator",
            &id,
            &draft(json!({"persona": "shopper", "goal": "x", "in_minutes": 5, "run": true})),
        )
        .await;
    assert!(tool_result(requests.last().unwrap()).contains("invalid_arguments"));

    assert!(
        host.engine.missions(false).unwrap().is_empty(),
        "a draft schedules nothing"
    );
    assert_eq!(host.task_count().await, 0);
    assert_eq!(host.conversation_count("shopper").await, 0);

    let (status, saved) = host.schedule(&once["draft"]["save"]["body"]).await;
    assert_eq!(status, StatusCode::CREATED, "{saved}");
    assert_eq!(
        (
            saved["persona"].as_str(),
            saved["goal"].as_str(),
            saved["title"].as_str()
        ),
        (Some("shopper"), Some(goal), Some(goal))
    );
    assert_eq!(saved["next_due_at"], in_minutes(&host, 240));
    assert_eq!(host.task_count().await, 0);

    let mut edit = edit_of(&host.definition_of("coordinator").await);
    set_group(
        &mut edit,
        "missions",
        false,
        &["mission_draft", "missions_read"],
    );
    host.save("coordinator", &edit).await;
    let id = host.create("coordinator").await;
    let requests = host
        .turn_all("coordinator", &id, r#"call missions_read {}"#)
        .await;
    assert_eq!(
        mission_tools(&requests[0]),
        ["mission_draft", "missions_read"]
    );
    let listed = tool_json(requests.last().unwrap());
    assert_eq!(listed["missions"].as_array().unwrap().len(), 1, "{listed}");
    assert_eq!(listed["missions"][0]["id"], saved["id"]);
    assert_eq!(host.engine.missions(false).unwrap().len(), 1);
    host.personas.close().await;
}

#[path = "../../../tests/common/python.rs"]
mod python;

/// Set in the child process the wrapped-MCP test starts, with the values below.
const MCP_CHILD: &str = "BOSCO_TEST_MCP_CHILD";
const MCP_TOKEN: &str = "mcp-token-never-shown-0003";

// Given this test's own process started with a fake assistant token, an MCP token and the
//   stdio fixture's tool list in its environment (the parent run starts it again so; no other
//   test's environment is touched), and persona-mcp.json declaring the stdio fixture wrapped in
//   "withnav" by absolute path, the HTTP fixture wrapped with an Authorization header from
//   the environment, and nothing else
// When the owner grants Shopper the stdio server whole and one tool of the HTTP server, and
//   Shopper's model calls them
// Then the catalogue lists both servers' tools; Shopper is offered exactly those grants, Budget
//   none; the stdio server runs and sees neither the assistant's token nor the MCP token; the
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
            .env("BOSCO_TOKEN", SENTINEL_TOKEN)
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
            r#"call mcp__tbird__environ {"text": "BOSCO_TOKEN"}"#,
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

fn store_secret(dirs: &AssistantDirs, name: &str, value: &str) {
    assistant::secrets::set(&dirs.config_dir, name, value).unwrap();
}

// Given a named secret in the assistant home and a wrapped HTTP MCP declaration whose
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

/// The result of `persona`'s `memory_remember` call of `text` in conversation `id`, and the
/// first request of the turn.
async fn remember(host: &Host, persona: &str, id: &str, text: &str) -> (Value, Value) {
    let call = format!("call memory_remember {}", json!({ "text": text }));
    let requests = host.turn_all(persona, id, &call).await;
    let result = tool_json(requests.last().unwrap());
    (result, requests[0].clone())
}

/// The persona-written facts of `persona`'s memory, as `(id, text)`.
async fn persona_facts(host: &Host, persona: &str) -> Vec<(String, String)> {
    host.facts(persona, "").await["facts"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["source"] == "persona")
        .map(|f| {
            (
                f["id"].as_str().unwrap().to_owned(),
                f["text"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

// Given Budget and Shopper as installed and a scripted model
// When Budget is asked to remember a fact before the grant; granted with its memory off; with
//   its memory on, twice the same fact; the owner adds a fact of their own; Shopper and a new
//   Budget conversation start; the host restarts; the owner removes the fact and Budget is asked
//   again; the memory is turned off in a running conversation; and a scheduled mission asks
//   Budget to remember
// Then nothing is written before the grant nor with the memory off; with it on, one fact is
//   written, marked as the persona's beside the owner's own, and asking again returns the same
//   id; Budget's next conversations read it, Shopper's never; it survives the restart; once
//   removed it can be remembered anew; turned off it is refused at the call; and the unattended
//   turn writes nothing
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persona_remembers_what_the_owner_asks_in_its_conversation() {
    const FACT: &str = "Le loyer est payé le 5 du mois";
    let model = support::scripted_model().await;
    let host = Host::with_provider(model, None).await;
    let id = host.create("budget").await;
    let (result, request) = remember(&host, "budget", &id, FACT).await;
    assert!(!support::offered(&request).contains(&"memory_remember".to_owned()));
    assert_eq!(result["status"], "error", "{result}");
    assert!(persona_facts(&host, "budget").await.is_empty());

    let mut edit = edit_of(&host.definition().await);
    set_group(&mut edit, "memory", false, &["memory_remember"]);
    edit["memory"] = json!(false);
    host.save("budget", &edit).await;
    let id = host.create("budget").await;
    let (result, request) = remember(&host, "budget", &id, FACT).await;
    assert!(support::offered(&request).contains(&"memory_remember".to_owned()));
    assert_eq!(result["error"]["code"], "memory_off", "{result}");
    assert!(persona_facts(&host, "budget").await.is_empty());

    host.set_memory("budget", true).await;
    let id = host.create("budget").await;
    let (first, _) = remember(&host, "budget", &id, FACT).await;
    assert_eq!(first["created"], true, "{first}");
    let (again, _) = remember(&host, "budget", &id, &format!("  {FACT} ")).await;
    assert_eq!(
        (again["created"].as_bool(), &again["id"]),
        (Some(false), &first["id"])
    );
    let added = host
        .owner(
            "POST",
            "/api/v1/personas/budget/memory",
            &json!({"text": "Compte joint à la banque B"}),
        )
        .await;
    assert_eq!(added.status(), StatusCode::CREATED);
    let listed = host.facts("budget", "").await;
    let sources: Vec<(&str, &str)> = listed["facts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (f["text"].as_str().unwrap(), f["source"].as_str().unwrap()))
        .collect();
    assert_eq!(
        sources,
        [("Compte joint à la banque B", "owner"), (FACT, "persona")],
        "{listed}"
    );
    assert!(
        !listed.to_string().contains(&id),
        "no conversation id is listed"
    );
    assert!(host.system_of_new("budget").await.contains(FACT));
    let shopper = host.create("shopper").await;
    let (shopper_result, shopper_request) = remember(&host, "shopper", &shopper, FACT).await;
    assert!(!request_parts(&shopper_request).0.contains(FACT));
    assert!(!support::offered(&shopper_request).contains(&"memory_remember".to_owned()));
    assert_eq!(shopper_result["status"], "error");
    assert!(persona_facts(&host, "shopper").await.is_empty());

    let host = host.restart().await;
    assert_eq!(
        persona_facts(&host, "budget").await,
        [(first["id"].as_str().unwrap().to_owned(), FACT.to_owned())]
    );
    assert!(host.system_of_new("budget").await.contains(FACT));
    let removed = host
        .owner(
            "DELETE",
            &format!(
                "/api/v1/personas/budget/memory/{}",
                first["id"].as_str().unwrap()
            ),
            &json!({}),
        )
        .await;
    assert!(removed.status().is_success(), "{}", removed.status());
    assert!(!host.system_of_new("budget").await.contains(FACT));
    let id = host.create("budget").await;
    let (anew, _) = remember(&host, "budget", &id, FACT).await;
    assert_eq!(anew["created"], true);
    assert_ne!(anew["id"], first["id"]);

    host.set_memory("budget", false).await;
    let (off, _) = remember(&host, "budget", &id, "Autre fait").await;
    assert_eq!(off["error"]["code"], "memory_off", "{off}");
    host.set_memory("budget", true).await;

    let goal = format!(
        "call memory_remember {}",
        json!({"text": "Fait non surveillé"})
    );
    let (status, _) = host
        .schedule(&json!({"persona": "budget", "goal": goal, "in_minutes": 1}))
        .await;
    assert_eq!(status, StatusCode::CREATED);
    host.clock.advance(Duration::from_secs(60));
    for turn in host.personas.fire_due_missions(&host.engine).await {
        turn.await.unwrap();
    }
    let texts: Vec<String> = persona_facts(&host, "budget")
        .await
        .into_iter()
        .map(|(_, text)| text)
        .collect();
    assert_eq!(texts, [FACT], "an unattended turn remembers nothing");
    let refused = support::model_requests(&host.provider)
        .await
        .iter()
        .flat_map(|r| r["messages"].as_array().unwrap().clone())
        .filter(|m| m["role"] == "tool")
        .any(|m| {
            m["content"]
                .to_string()
                .contains("only in the owner's own conversations")
        });
    assert!(refused);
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
    /// How long, in milliseconds, a message with buttons takes to be answered.
    slow_cards: Arc<std::sync::atomic::AtomicU64>,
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
        let slow_cards: Arc<std::sync::atomic::AtomicU64> = Arc::default();
        let held = Arc::clone(&slow_cards);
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
                    let body: Value = serde_json::from_slice(&request.body).unwrap();
                    let wait = if body["reply_markup"].is_object() {
                        held.load(std::sync::atomic::Ordering::SeqCst)
                    } else {
                        0
                    };
                    ResponseTemplate::new(200)
                        .set_delay(Duration::from_millis(wait))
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
            slow_cards,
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
    fn channel(&self, bot: &FakeBot) -> assistant::telegram::TelegramChannel {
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
        self.state()["threads"]["private"]["session"]
            .as_str()
            .map(str::to_owned)
    }

    /// The active thread of each place, by key: the persona and the session.
    fn threads(&self) -> std::collections::BTreeMap<String, (String, String)> {
        self.state()["threads"]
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
        // Tests that poll at an arbitrary clock keep the digest off unless they ask for it, so
        // whether the suite runs before or after 08:00 Paris changes nothing.
        let mut config = config.clone();
        if let Some(object) = config.as_object_mut()
            && !object.contains_key("digest_at")
        {
            object.insert("digest_at".into(), Value::Null);
        }
        std::fs::write(
            self.dirs.config_dir.join("telegram.json"),
            config.to_string(),
        )
        .unwrap();
    }

    /// The channel, given the engine to announce failures from.
    fn notifying_channel(&self, bot: &FakeBot) -> assistant::telegram::TelegramChannel {
        self.channel(bot).with_engine(self.engine.clone())
    }

    /// The channel with quiet hours read at `time`, and the engine to announce asks and
    /// failures from.
    fn channel_at(&self, bot: &FakeBot, time: SystemTime) -> assistant::telegram::TelegramChannel {
        self.channel(bot).with_clock(Arc::new(move || time))
    }

    fn notifying_channel_at(
        &self,
        bot: &FakeBot,
        time: SystemTime,
    ) -> assistant::telegram::TelegramChannel {
        self.channel_at(bot, time).with_engine(self.engine.clone())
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

// Given telegram.json still carrying the removed notify.results switch, and a token
// When the host builds its Telegram channel
// Then the file is refused with a message naming notify.results and the per-task rule
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_telegram_file_with_the_removed_results_switch_is_refused_naming_it() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "notify": {"enabled": true, "results": true}}));
    let error = host
        .personas
        .telegram_at(Some(BOT_TOKEN.into()), &bot.server.uri(), Duration::ZERO)
        .unwrap_err();
    assert!(error.contains("notify.results"), "{error}");
    assert!(error.contains("send_result"), "{error}");
    assert_eq!(bot.requests().await, 0);
    host.personas.close().await;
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
        json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
               "notify": {"enabled": true, "max_per_hour": 0}}),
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
            error.contains("topic 5") && error.contains("coordinator"),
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
// When the Coordinator draws its answer
// Then he reads who composed it, the drawing as text and who gave its figures, then what the
//   Coordinator says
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
    assert_eq!(sent.len(), 1, "{sent:?}");
    let text = sent[0].replace(['\u{a0}', '\u{202f}'], " ");
    assert_eq!(
        text,
        "Réponse composée par Coordinateur, mock/mock-model\n\nCourses\nStables.\n\n• octobre : 412,30 €\n• novembre : 398 €\n(donné par le modèle, non vérifié par Bosco)\n\ndone"
    );
    host.personas.close().await;
}

// Given telegram.json naming the owner's private chat, a fake Bot API holding 150 messages that
//   waited before the first start (more than one page), and a scripted model
// When the channel polls: the backlog; a first fresh message; then messages from another user,
//   a group, a forwarded message, a bot, an old one sent again and the owner; the same updates
//   again; after a host restart; /new; and a message the Coordinator answers with a call that
//   waits on the owner's card, then "oui"
// Then the first request asks for offset -1 and the whole backlog is skipped, the fresh message
//   alone reaching the Coordinator; only the owner's message reaches it and only it is
//   answered; nothing is handled twice, across the restart too, where the thread goes on; /new
//   closes the thread, which the web app lists and continues, and the next message starts
//   another; the card is never answered from Telegram and "oui" is not delivered; the token is
//   in no message, state file or model request
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owner_talks_to_the_coordinator_from_telegram() {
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
    let listed = json_body(
        host.read("/api/v1/personas/coordinator/conversations")
            .await,
    )
    .await;
    assert!(listed.to_string().contains(&thread), "{listed}");
    // The web app resumes it, as any stopped conversation, and continues it.
    let resumed = host
        .owner(
            "POST",
            "/api/v1/personas/coordinator/conversations",
            &json!({"resume": thread}),
        )
        .await;
    assert_eq!(resumed.status(), StatusCode::OK);
    let web = host
        .turn_all("coordinator", &thread, "Suite dans le web")
        .await;
    assert!(!web.is_empty());
    bot.queue(vec![owners(214, "Nouveau départ")]);
    host.channel(&bot).poll_once().await.unwrap();
    let fresh = host.thread().unwrap();
    assert_ne!(fresh, thread);

    bot.queue(vec![owners(215, "call tasks_read {}")]);
    host.channel(&bot).poll_once().await.unwrap();
    let waiting = bot.sent().await.last().unwrap().clone();
    assert!(
        waiting.contains("demande à utiliser vos tâches"),
        "{waiting}"
    );
    bot.queue(vec![owners(216, "oui")]);
    host.channel(&bot).poll_once().await.unwrap();
    assert!(bot.sent().await.last().unwrap().starts_with("Pas reçu"));
    assert_eq!(host.asked("oui").await, 0);
    let found = host
        .personas
        .roster()
        .persona("coordinator")
        .cloned()
        .unwrap();
    let summary = host
        .personas
        .service(&found)
        .unwrap()
        .session_summary(fresh.parse().unwrap())
        .await
        .unwrap();
    assert_eq!(
        summary.actor_state, "waiting",
        "the card still waits for the owner"
    );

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

// Given the owner's private chat and a forum whose topics 3, 5 and 7 are Budget's, Ops' and
//   Shopper's, a fake Bot API and a scripted model
// When the owner writes in topics 3 and 7, in the General topic and in the private chat, while
//   an undeclared topic, another user in the forum, a forwarded message, a stranger's private
//   message and another group write too; then in topic 3 again and as a reply in General;
//   /new in topic 3; a new message there; and, after a restart, one in topic 5
// Then each message reaches its place's persona and is answered in its topic; each place has a
//   thread of its own (the private chat's and General's, both the Coordinator's, are two); the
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
    assert_eq!(persona_of("forum:general"), "coordinator");
    assert_eq!(persona_of("private"), "coordinator");
    let session = |key: &str| threads[key].1.clone();
    assert_ne!(session("forum:general"), session("private"));
    let (budget, shopper, coordinator) = (
        host.conversations("budget").await,
        host.conversations("shopper").await,
        host.conversations("coordinator").await,
    );
    assert!(budget.contains(&session("forum:topic:3")), "{budget}");
    assert!(!budget.contains(&session("forum:topic:7")));
    assert!(shopper.contains(&session("forum:topic:7")), "{shopper}");
    for key in ["forum:general", "private"] {
        assert!(coordinator.contains(&session(key)), "{key}: {coordinator}");
    }
    assert!(!coordinator.contains(&session("forum:topic:3")));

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

// Given a forum with the Coordinator in General and Budget in topic 3, and a scripted model
// When the owner's request to the Coordinator stops on a permission card and the owner writes
//   "oui" in the same topic
// Then nothing written answers the card and the owner is told, in that topic, that the
//   conversation waits for his answer, by the buttons or on the page
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_while_a_card_waits_is_answered_with_what_to_do() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&forum_file());
    host.channel(&bot).poll_once().await.unwrap();
    bot.queue(vec![forum_update(10, OWNER_ID, None, "call tasks_read {}")]);
    host.channel(&bot).poll_once().await.unwrap();
    let waiting = bot.deliveries().await.pop().unwrap();
    assert_eq!((waiting.0, waiting.1), (FORUM, None));
    assert!(
        waiting.2.contains("demande à utiliser vos tâches"),
        "{}",
        waiting.2
    );
    bot.queue(vec![forum_update(11, OWNER_ID, None, "oui")]);
    assert_eq!(host.channel(&bot).poll_once().await.unwrap(), 1);
    let told = bot.deliveries().await.pop().unwrap();
    assert_eq!((told.0, told.1), (FORUM, None));
    for needed in ["Pas reçu", "boutons", "page de Bosco"] {
        assert!(told.2.contains(needed), "{needed}: {}", told.2);
    }
    assert_eq!(host.asked("oui").await, 0, "no text answers a card");
    host.personas.close().await;
}

// Given a model slow enough that a turn is still running when the owner writes again
// When the owner writes in topic 3, and while that turn runs writes in topic 3 again and in
//   topic 5
// Then the channel reads on while the turn runs (it is not stuck behind it); the second message
//   of topic 3 is told it is not delivered because the previous one is still being worked on,
//   and never reaches the model; topic 5 is served at once; both turns are answered in their
//   topics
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
    eventually::within(
        Duration::from_secs(10),
        "the detached telegram polls to finish",
        async { while jobs.join_next().await.is_some() {} },
    )
    .await;

    let delivered = bot.deliveries().await;
    let in_topic = |topic: i64| -> Vec<&str> {
        delivered
            .iter()
            .filter(|d| d.1 == Some(topic))
            .map(|d| d.2.as_str())
            .collect()
    };
    let three = in_topic(3);
    assert_eq!(three.len(), 2, "{three:?}");
    assert!(three[0].starts_with("Not delivered") && three[0].contains("still being worked on"));
    assert_eq!(three[1], "Noté.");
    assert_eq!(in_topic(5), ["Noté."]);
    assert_eq!(host.asked("Long deux").await, 0);
    assert_eq!(host.asked("Long un").await, 1);
    assert_eq!(host.asked("Autre topic").await, 1);
    host.personas.close().await;
}

// Given the owner's private chat and a fake Bot API that refuses sendMessage with 429
// When one answer is refused twice and then accepted; one is refused three times; one is
//   accepted at once; and one is refused with a wait of an hour
// Then the first is delivered after two retries, the second is dropped after three attempts and
//   its turn is not run again, the third needs one attempt, and the last is not retried or
//   waited for; the channel stays in step: every message was read once and answered at most once
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_throttled_answer_is_retried_a_few_times_and_then_dropped() {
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
    assert_eq!(bot.sent().await.len(), 6, "three attempts, then dropped");
    assert_eq!(host.asked("Deux").await, 1, "the turn ran once");

    bot.queue(vec![owners(12, "Trois")]);
    assert_eq!(host.channel(&bot).poll_once().await.unwrap(), 1);
    assert_eq!(bot.sent().await.len(), 7);

    bot.throttle(&[3600]);
    bot.queue(vec![owners(13, "Quatre")]);
    let polled = tokio::time::timeout(Duration::from_secs(10), host.channel(&bot).poll_once())
        .await
        .expect("a long wait is not waited for");
    assert_eq!(polled.unwrap(), 1);
    assert_eq!(bot.sent().await.len(), 8, "one attempt");

    for text in ["Un", "Deux", "Trois", "Quatre"] {
        assert_eq!(host.asked(text).await, 1, "{text}");
    }
    let state = std::fs::read_to_string(host.dirs.data_dir.join("telegram-state.json")).unwrap();
    assert!(!state.contains(BOT_TOKEN));
    host.personas.close().await;
}

/// A workflow that fails at its first step for a one-character reference (it divides by zero),
/// and writes nothing else.
fn dividing_workflow() -> Value {
    dividing_workflow_named("tri")
}

/// [`dividing_workflow`] under another workflow id.
fn dividing_workflow_named(id: &str) -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {"matched": {"type": "boolean"}},
        "steps": [
            {"id": "triage", "if": "1 // (len(event.payload.reference) - 1) >= 0",
             "then": [{"id": "yes", "output": {"matched": "True"}}],
             "else": [{"id": "no", "output": {"matched": "False"}}]}
        ]
    })
}

/// An instant from RFC 3339.
fn instant(iso: &str) -> SystemTime {
    SystemTime::from(
        time::OffsetDateTime::parse(iso, &time::format_description::well_known::Rfc3339).unwrap(),
    )
}

/// A workflow whose `ask` step parks a run behind a card, `urgent` when asked.
fn ask_workflow(id: &str, urgent: bool) -> Value {
    let mut ask = json!({
        "context": "event.payload.text",
        "options": ["keep", "drop"],
        "on_answer": {
            "keep": [{"id": "kept", "output": {"chosen": "True"}}],
            "drop": [{"id": "dropped", "output": {"chosen": "False"}}]
        },
        "on_refused": [{"id": "refused", "output": {"chosen": "False"}}]
    });
    if urgent {
        ask["urgent"] = json!(true);
    }
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget", "mode": "parallel",
        "sensitivity": "private", "inputs": [], "subscribe": [{"event": "owner.note@1"}],
        "limits": {"allowance_s": 60}, "outputs": {"chosen": {"type": "boolean"}},
        "steps": [{"id": "which", "ask": ask}]
    })
}

// Given notify on and a workflow that can fail, and the channel clock at 23:00 Paris then at
//   10:00
// When the owner's Telegram message is answered at 23:00; a failure is announced at 23:00; and
//   another is announced at 10:00
// Then the owner's reply has no silent flag; the night announcement goes out at once with
//   disable_notification true; the day announcement has no flag; nothing is held
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn quiet_hours_silence_automatic_messages_but_leave_owner_replies_unchanged() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "notify": {"enabled": true, "max_per_hour": 5}}));
    host.activate(&dividing_workflow()).await;
    let night = instant("2026-12-09T23:00:00+01:00");
    let day = instant("2026-12-09T10:00:00+01:00");
    host.notifying_channel_at(&bot, night)
        .poll_once()
        .await
        .unwrap();
    assert!(bot.sent().await.is_empty());

    bot.queue(vec![owners(10, "Bonjour la nuit")]);
    host.channel_at(&bot, night).poll_once().await.unwrap();
    let bodies = bot.send_bodies().await;
    assert_eq!(bodies.len(), 1, "{bodies:?}");
    assert_eq!(bodies[0]["text"], json!("done"));
    assert!(
        bodies[0].get("disable_notification").is_none(),
        "{:?}",
        bodies[0]
    );

    host.failing_run("N").await;
    host.notifying_channel_at(&bot, night)
        .poll_once()
        .await
        .unwrap();
    let bodies = bot.send_bodies().await;
    assert_eq!(bodies.len(), 2, "{bodies:?}");
    let notice = bodies
        .iter()
        .find(|body| body["text"].as_str().unwrap_or("").contains("tri :"))
        .expect("an episode line");
    assert_eq!(notice["disable_notification"], json!(true));

    host.succeeding_run("ok-day").await;
    host.failing_run("D").await;
    host.notifying_channel_at(&bot, day)
        .poll_once()
        .await
        .unwrap();
    let bodies = bot.send_bodies().await;
    assert_eq!(bodies.len(), 3, "{bodies:?}");
    assert!(
        bodies[2].get("disable_notification").is_none(),
        "{:?}",
        bodies[2]
    );
    host.personas.close().await;
}

// Given an approved ask workflow whose card is pending, at 23:00 Paris (ordinary and urgent),
//   at 10:00, across midnight, on a DST change day, and with custom 13:00-14:00 quiet hours
// When the channel sweeps pending ask cards at each time
// Then a non-urgent card carries disable_notification true only inside quiet hours, an urgent
//   card never carries it, and outside the hours no card carries it
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn quiet_hours_make_non_urgent_ask_cards_silent_and_never_urgent_ones() {
    let cases = [
        (
            "night-ordinary",
            false,
            "2026-12-09T23:00:00+01:00",
            None,
            true,
        ),
        (
            "night-urgent",
            true,
            "2026-12-09T23:00:00+01:00",
            None,
            false,
        ),
        (
            "day-ordinary",
            false,
            "2026-12-09T10:00:00+01:00",
            None,
            false,
        ),
        (
            "midnight-ordinary",
            false,
            "2026-12-09T00:30:00+01:00",
            None,
            true,
        ),
        (
            "dst-ordinary",
            false,
            "2026-10-25T02:30:00+01:00",
            None,
            true,
        ),
        (
            "custom-quiet",
            false,
            "2026-12-09T13:30:00+01:00",
            Some(("13:00", "14:00")),
            true,
        ),
        (
            "custom-awake",
            false,
            "2026-12-09T14:00:00+01:00",
            Some(("13:00", "14:00")),
            false,
        ),
    ];
    for (tag, urgent, iso, quiet, silent) in cases {
        let bot = FakeBot::start().await;
        let host = Host::with_provider(support::scripted_model().await, None).await;
        let mut file = json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID});
        if let Some((start, end)) = quiet {
            file["quiet_start"] = json!(start);
            file["quiet_end"] = json!(end);
        }
        host.telegram_file(&file);
        let workflow = format!("choix-{tag}");
        host.activate(&ask_workflow(&workflow, urgent)).await;
        let (run_id, state) = host.note_state(&workflow, "R-1", "que faire ?").await;
        assert_eq!(state, "waiting", "{tag}: {run_id}");
        host.channel_at(&bot, instant(iso))
            .with_engine(host.engine.clone())
            .poll_once()
            .await
            .unwrap();
        let bodies = bot.send_bodies().await;
        assert_eq!(bodies.len(), 1, "{tag}: {bodies:?}");
        assert!(
            bodies[0]["text"]
                .as_str()
                .unwrap()
                .contains("Une exécution attend"),
            "{tag}: {:?}",
            bodies[0]
        );
        if silent {
            assert_eq!(
                bodies[0]["disable_notification"],
                json!(true),
                "{tag}: {:?}",
                bodies[0]
            );
        } else {
            assert!(
                bodies[0].get("disable_notification").is_none(),
                "{tag}: {:?}",
                bodies[0]
            );
        }
        host.personas.close().await;
    }
}

// Given a home with the default digest at 08:00 whose previous day's digest recorded its
//   baseline, the channel's clock at 07:00 with notify off, then one done task, one blocked task
//   for Shopper, an automatically started task, one pending card and one failing run
// When the channel polls at 08:00 the next day, then again later the same day
// Then one digest is sent with every non-empty section and counts, no task result, description
//   or block reason, the day recorded once, and the second poll sends nothing
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_morning_digest_reports_done_blocked_pending_problems_and_automatic_tasks() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "digest_at": "08:00"}));
    host.activate(&dividing_workflow()).await;
    host.channel_at(&bot, instant("2026-12-08T08:00:00+01:00"))
        .with_engine(host.engine.clone())
        .poll_once()
        .await
        .unwrap();
    assert_eq!(bot.send_bodies().await.len(), 1, "the baseline digest");
    host.channel_at(&bot, instant("2026-12-09T07:00:00+01:00"))
        .with_engine(host.engine.clone())
        .poll_once()
        .await
        .unwrap();
    assert_eq!(bot.send_bodies().await.len(), 1, "nothing before 08:00");

    let done = host.budget_todo("Pay the invoice").await;
    host.finish_manual_task_with(&done, 0, "RESULT-SECRET")
        .await;
    let blocked = host
        .engine
        .create_owner_task(
            assistant_engine::NewTask {
                title: "Chase the order".into(),
                description: "DESCRIPTION-SECRET".into(),
                category: "test".into(),
                due_at: None,
                assignee: "persona:shopper".into(),
                result_request: false,
            },
            SystemTime::now(),
        )
        .await
        .unwrap()
        .item
        .id;
    let (lock, started) = host
        .engine
        .claim_owner_task(&blocked, 0, "shopper", "manual", Duration::from_secs(60))
        .await
        .unwrap()
        .expect("the blocked task starts");
    let ended = host
        .engine
        .close_delegated_task(
            &blocked,
            &lock,
            started.generation,
            assistant_engine::DelegationEnd::Blocked {
                reason: "BLOCK-REASON-SECRET".into(),
                evidence: vec![],
            },
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ended.item.state, "blocked");
    let _ = host.board_started_task("Automatic task").await;
    let pending = ask_workflow("pending-choice", false);
    let assistant_engine::Proposal::Proposed { card, .. } = host
        .engine
        .propose_workflow(serde_json::to_vec(&pending).unwrap())
        .await
        .unwrap()
    else {
        panic!("the pending workflow was refused");
    };
    assert_eq!(card.state, "pending");
    host.failing_run("N").await;

    host.channel_at(&bot, instant("2026-12-09T08:00:00+01:00"))
        .with_engine(host.engine.clone())
        .poll_once()
        .await
        .unwrap();
    let bodies = bot.send_bodies().await;
    assert_eq!(bodies.len(), 2, "{bodies:?}");
    let text = bodies[1]["text"].as_str().unwrap();
    assert!(text.starts_with("Résumé du 2026-12-09"), "{text}");
    assert!(text.contains("Terminé : 1"), "{text}");
    assert!(text.contains("- Pay the invoice"), "{text}");
    assert!(text.contains("Bloqué : 1"), "{text}");
    assert!(text.contains("- Chase the order (shopper)"), "{text}");
    assert!(text.contains("En attente de votre décision : 1"), "{text}");
    assert!(text.contains("pending-choice"), "{text}");
    assert!(text.contains("Problèmes :"), "{text}");
    assert!(
        text.contains("tri : 1 exécution(s) en échec depuis"),
        "{text}"
    );
    assert!(text.contains("Tâches automatiques lancées : 1"), "{text}");
    for hidden in [
        "RESULT-SECRET",
        "DESCRIPTION-SECRET",
        "BLOCK-REASON-SECRET",
        "manual answer",
    ] {
        assert!(!text.contains(hidden), "{hidden} in {text}");
    }
    let state = host.state();
    assert_eq!(state["last_digest_day"], json!("2026-12-09"));
    assert!(state["last_digest_at"].as_u64().is_some(), "{state}");

    host.channel_at(&bot, instant("2026-12-09T10:00:00+01:00"))
        .with_engine(host.engine.clone())
        .poll_once()
        .await
        .unwrap();
    assert_eq!(bot.send_bodies().await.len(), 2, "at most once a day");
    host.personas.close().await;
}

// Given a home with the default digest and nothing to report
// When the channel's clock is at 10:00 (the host was down at 08:00)
// Then the digest is sent at the first poll, headed by that day and saying nothing to report
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_digest_catches_up_same_day_and_says_nothing_when_empty() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "digest_at": "08:00"}));
    host.channel_at(&bot, instant("2026-12-09T10:00:00+01:00"))
        .with_engine(host.engine.clone())
        .poll_once()
        .await
        .unwrap();
    let bodies = bot.send_bodies().await;
    assert_eq!(bodies.len(), 1, "{bodies:?}");
    let text = bodies[0]["text"].as_str().unwrap();
    assert_eq!(text, "Résumé du 2026-12-09\n\nRien à signaler depuis hier.");
    assert_eq!(host.state()["last_digest_day"], json!("2026-12-09"));
    host.personas.close().await;
}

// Given a state whose last digest was Sunday, the host being down all Monday, and the channel's
//   clock on Tuesday before 08:00 then at 08:00
// When the channel polls before 08:00 and then at 08:00
// Then nothing is sent for the missed Monday, Tuesday's digest is sent once at 08:00, and the
//   recorded day is Tuesday
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_day_missed_entirely_is_not_sent_late() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "digest_at": "08:00"}));
    std::fs::write(
        host.dirs.data_dir.join("telegram-state.json"),
        json!({"last_digest_day": "2026-12-07"}).to_string(),
    )
    .unwrap();
    host.channel_at(&bot, instant("2026-12-09T07:00:00+01:00"))
        .with_engine(host.engine.clone())
        .poll_once()
        .await
        .unwrap();
    assert!(bot.send_bodies().await.is_empty());
    assert_eq!(host.state()["last_digest_day"], json!("2026-12-07"));
    host.channel_at(&bot, instant("2026-12-09T08:00:00+01:00"))
        .with_engine(host.engine.clone())
        .poll_once()
        .await
        .unwrap();
    let bodies = bot.send_bodies().await;
    assert_eq!(bodies.len(), 1, "{bodies:?}");
    assert!(
        bodies[0]["text"]
            .as_str()
            .unwrap()
            .starts_with("Résumé du 2026-12-09")
    );
    assert_eq!(host.state()["last_digest_day"], json!("2026-12-09"));
    host.personas.close().await;
}

// Given telegram.json with digest_at null
// When the channel polls at 10:00
// Then no digest is ever sent and no digest day is recorded
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_null_digest_at_never_sends_a_digest() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "digest_at": null}));
    let done = host.budget_todo("Pay the invoice").await;
    host.finish_manual_task(&done, 0).await;
    host.channel_at(&bot, instant("2026-12-09T10:00:00+01:00"))
        .with_engine(host.engine.clone())
        .poll_once()
        .await
        .unwrap();
    assert!(bot.send_bodies().await.is_empty());
    assert!(host.state().get("last_digest_day").is_none());
    host.personas.close().await;
}

// Given a previous day's digest and seven done tasks, the first titled with a control character
//   and more than 80 characters
// When the channel polls at 08:00 the next day
// Then the digest shows five titles and « … et 2 autres », and the long title is clipped and
//   control-free
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_digest_lists_five_titles_then_counts_the_rest_and_clips_long_titles() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "digest_at": "08:00"}));
    host.channel_at(&bot, instant("2026-12-08T08:00:00+01:00"))
        .with_engine(host.engine.clone())
        .poll_once()
        .await
        .unwrap();
    assert_eq!(bot.send_bodies().await.len(), 1, "the baseline digest");
    let long = format!("bad\ntitle\u{7}{}", "x".repeat(100));
    let visible: String = long.chars().filter(|c| !c.is_control()).take(80).collect();
    let first = host.budget_todo(&long).await;
    host.finish_manual_task_with(&first, 0, "RESULT-SECRET")
        .await;
    for n in 1..7 {
        let id = host.budget_todo(&format!("Tâche {n}")).await;
        host.finish_manual_task_with(&id, 0, "RESULT-SECRET").await;
    }
    host.channel_at(&bot, instant("2026-12-09T08:00:00+01:00"))
        .with_engine(host.engine.clone())
        .poll_once()
        .await
        .unwrap();
    let bodies = bot.send_bodies().await;
    assert_eq!(bodies.len(), 2, "{bodies:?}");
    let text = bodies[1]["text"].as_str().unwrap();
    assert!(text.contains("Terminé : 7"), "{text}");
    assert!(text.contains(&visible), "{text}");
    assert!(text.contains("… et 2 autres"), "{text}");
    assert!(!text.contains('\u{7}'), "{text}");
    assert!(!text.contains("bad\n"), "{text}");
    assert!(!text.contains(&"x".repeat(80)), "{text}");
    assert!(!text.contains("RESULT-SECRET"), "{text}");
    host.personas.close().await;
}

/// A one-shot agent workflow on the owner's notes, for Budget.
fn agent_note_workflow(id: &str) -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {"urgent": {"type": "boolean"}},
        "steps": [
            {"id": "classify", "agent": {
                "goal": "Classify this note. Answer urgent or ordinary.",
                "arguments": {"text": "event.payload.text"},
                "tools": [], "max_turns": 1, "max_output_tokens": 64, "timeout_s": 15}},
            {"id": "route", "if": "classify.answer == 'urgent'",
             "then": [{"id": "flag", "output": {"urgent": "True"}}],
             "else": [{"id": "calm", "output": {"urgent": "False"}}]}
        ]
    })
}

/// A provider answering from the last user message: `DOWN` gets a 500 (the model is
/// unreachable), `BLANK` a blank answer, anything else `done`.
async fn outage_model() -> MockServer {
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
            if last_user.contains("DOWN") {
                ResponseTemplate::new(500)
            } else if last_user.contains("BLANK") {
                support::text("   ")
            } else {
                support::text("done")
            }
        })
        .mount(&server)
        .await;
    server
}

/// `HH:MM` in Europe/Paris for `seconds` since the Unix epoch.
fn paris_minute(seconds: u64) -> String {
    let instant = time::OffsetDateTime::from_unix_timestamp(seconds as i64).unwrap();
    let local =
        assistant_core::time::zone::to_local(instant, &assistant_core::time::zone::PARIS).unwrap();
    format!("{:02}:{:02}", local.hour(), local.minute())
}

/// The opening or reminder line for an episode.
fn episode_line_text(workflow: &str, count: u64, since: u64, cause: &str) -> String {
    format!(
        "{workflow} : {count} exécution(s) en échec depuis {} ({cause})",
        paris_minute(since)
    )
}

impl Host {
    /// Proposes `workflow` and approves its card, as the owner does in the web app.
    async fn activate(&self, workflow: &Value) {
        let assistant_engine::Proposal::Proposed { card, .. } = self
            .engine
            .propose_workflow(serde_json::to_vec(workflow).unwrap())
            .await
            .unwrap()
        else {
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

    /// A run of [`dividing_workflow`] that succeeds (a longer reference), so the failures around
    /// it are never three in a row, which would invalidate the workflow.
    async fn succeeding_run(&self, reference: &str) {
        let submitted = self
            .engine
            .run_owner_note("tri", reference, "Note privée à ne jamais répéter", None)
            .await
            .unwrap();
        let assistant_engine::NoteSubmitted::Started(run) = submitted else {
            panic!("not started: {submitted:?}");
        };
        assert_eq!(run.state.as_deref(), Some("succeeded"), "{reference}");
    }

    /// A run of [`dividing_workflow`] that fails, started by an owner's note of private text.
    async fn failing_run(&self, reference: &str) {
        let submitted = self
            .engine
            .run_owner_note("tri", reference, "Note privée à ne jamais répéter", None)
            .await
            .unwrap();
        let assistant_engine::NoteSubmitted::Started(run) = submitted else {
            panic!("not started: {submitted:?}");
        };
        assert_eq!(run.state.as_deref(), Some("failed"), "{reference}");
    }

    /// Runs one owner's note for `workflow` and returns its id and final state.
    async fn note_state(&self, workflow: &str, reference: &str, text: &str) -> (String, String) {
        let submitted = self
            .engine
            .run_owner_note(workflow, reference, text, None)
            .await
            .unwrap();
        let assistant_engine::NoteSubmitted::Started(run) = submitted else {
            panic!("not started: {submitted:?}");
        };
        (run.run_id, run.state.unwrap_or_default())
    }
}

// Given the private chat with notify on and at most 2 messages an hour, a workflow that fails
//   once before the channel first starts, and the channel given the engine
// When the channel polls; a run fails; it polls again; two more runs fail one after the other,
//   with a new channel for the last poll
// Then nothing is said at the first start (what failed before is not news); each new failure
//   opens an episode announced once with the workflow id, the count, the Paris minute and the
//   cause in French, and none of the note's text; past the hour's two messages the third waits,
//   a new channel included
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_run_is_announced_once_within_the_hourly_bound() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "notify": {"enabled": true, "max_per_hour": 2}}));
    host.activate(&dividing_workflow()).await;
    host.failing_run("A").await;

    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert!(bot.sent().await.is_empty(), "old failures are not news");

    host.succeeding_run("ok-B").await;
    host.failing_run("B").await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let sent = bot.sent().await;
    assert_eq!(sent.len(), 1, "{sent:?}");
    let since = host.state()["episodes"][0]["since"].as_u64().unwrap();
    assert_eq!(sent[0], episode_line_text("tri", 1, since, "échec"));
    assert!(!sent[0].contains("privée") && !sent[0].contains(BOT_TOKEN));
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(bot.sent().await.len(), 1, "announced once");

    host.succeeding_run("ok-C").await;
    host.failing_run("C").await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(bot.sent().await.len(), 2);

    host.succeeding_run("ok-D").await;
    host.failing_run("D").await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(bot.sent().await.len(), 2, "over the hour's bound it waits");
    let state = std::fs::read_to_string(host.dirs.data_dir.join("telegram-state.json")).unwrap();
    assert!(!state.contains(BOT_TOKEN));
    host.personas.close().await;
}

// Given notify on and an agent workflow whose model is unreachable
// When 200 notes fail with the same cause, then one note succeeds
// Then one opening line counts 200 failed runs and the Paris minute of the first failure, a
//   later poll repeats nothing, and the success gives one recovery line and empties the episodes
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_outage_of_200_failed_runs_opens_one_line_and_a_success_recovers() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(outage_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "notify": {"enabled": true, "max_per_hour": 5}}));
    host.activate(&agent_note_workflow("classify")).await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    for n in 0..200 {
        let (_, state) = host.note_state("classify", &format!("R-{n}"), "DOWN").await;
        assert_eq!(state, "failed", "run {n}");
    }
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let sent = bot.sent().await;
    assert_eq!(sent.len(), 1, "{sent:?}");
    let state = host.state();
    assert_eq!(state["episodes"].as_array().unwrap().len(), 1);
    assert_eq!(state["episodes"][0]["count"], json!(200));
    let since = state["episodes"][0]["since"].as_u64().unwrap();
    assert_eq!(
        sent[0],
        episode_line_text("classify", 200, since, "service extérieur indisponible")
    );
    assert!(!sent[0].contains("DOWN") && !sent[0].contains(BOT_TOKEN));
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(bot.sent().await.len(), 1, "the episode is not repeated");

    let (_, state) = host.note_state("classify", "OK-1", "note").await;
    assert_eq!(state, "succeeded");
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let sent = bot.sent().await;
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert_eq!(sent[1], "classify fonctionne de nouveau");
    assert!(host.state().get("episodes").is_none());
    host.personas.close().await;
}

/// `le JJ/MM à HH:MM` in Europe/Paris for an RFC 3339 instant, as an alert says since when.
fn paris_moment(iso: &str) -> String {
    let instant =
        time::OffsetDateTime::parse(iso, &time::format_description::well_known::Rfc3339).unwrap();
    let local =
        assistant_core::time::zone::to_local(instant, &assistant_core::time::zone::PARIS).unwrap();
    format!(
        "le {:02}/{:02} à {:02}:{:02}",
        local.day(),
        u8::from(local.month()),
        local.hour(),
        local.minute()
    )
}

impl Host {
    /// What the page reads of the services that do not answer.
    async fn outages(&self) -> Value {
        json_body(self.read("/api/v1/outages").await).await
    }
}

// Given notify on and a workflow of Budget's fetching a page of a server that is down
// When it runs, then again once the server is back
// Then the first run is told at once as an outside service that is unavailable, as an outage of a
//   model or an MCP server is, and the page shows it with its step; the next success says that the
//   workflow works again, and the page shows nothing more
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dead_server_is_told_at_the_first_run_and_its_return_too() {
    use withnav_harness::permission::rules::{Effect, RuleOrigin, RuleScope};
    let address = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap()
    };
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "notify": {"enabled": true, "max_per_hour": 5}}));
    host.grant_outside().await;
    withnav_harness::permission::store::PermissionStore::open(&host.dirs.data_dir)
        .unwrap()
        .add(
            "fetch",
            &format!("http://{address}/*"),
            Effect::Allow,
            RuleScope::Project(host.personas.workspace(Persona::Budget).to_path_buf()),
            RuleOrigin::Manual,
        )
        .unwrap();
    host.activate(&json!({
        "lang": 1, "kind": "workflow", "id": "veille", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
        "outputs": {"body": {"type": "string"}},
        "steps": [
            {"id": "page", "tool": {"native": "fetch",
                "arguments": {"url": format!("'http://{address}/'")},
                "text": {"max_bytes": 200, "too_long": "refuse"}}},
            {"id": "say", "output": {"body": "page.text"}}
        ]
    }))
    .await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let (_, state) = host.note_state("veille", "A", "note").await;
    assert_eq!(state, "failed");
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let since = host.state()["episodes"][0]["since"].as_u64().unwrap();
    assert_eq!(
        bot.sent().await,
        [episode_line_text(
            "veille",
            1,
            since,
            "service extérieur indisponible"
        )]
    );
    let shown = host.outages().await;
    assert_eq!(shown["workflows"][0]["workflow_id"], "veille");
    assert_eq!(shown["workflows"][0]["step"], "page");

    let page = MockServer::builder()
        .listener(std::net::TcpListener::bind(address).unwrap())
        .start()
        .await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_raw("ok", "text/plain"))
        .mount(&page)
        .await;
    let (_, state) = host.note_state("veille", "B", "note").await;
    assert_eq!(state, "succeeded");
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let sent = bot.sent().await;
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert_eq!(sent[1], "veille fonctionne de nouveau");
    assert_eq!(host.outages().await["workflows"], json!([]));
    host.personas.close().await;
}

/// A source reading one public address every hour.
fn price_source(id: &str) -> Value {
    json!({
        "lang": 1, "kind": "source", "id": id, "description": "Lit le flux des prix",
        "schedule": {"expression": "0 * * * *", "timezone": "Europe/Paris"},
        "fetch": {"url": "https://example.test/feed"},
        "program": "source['body']",
        "event": {
            "payload": {"type": "object", "properties": {"id": {"type": "string"}},
                "required": ["id"]},
            "id_field": "id"
        }
    })
}

impl Host {
    async fn approve_source(&self, id: &str) {
        let assistant_engine::Proposal::Proposed { card, .. } = self
            .engine
            .propose_source(serde_json::to_vec(&price_source(id)).unwrap())
            .await
            .unwrap()
        else {
            panic!("the source is refused");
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

    /// Records `count` failed checks of a source.
    async fn failed_checks(&self, source: &str, generation: i64, count: usize, reason: &str) {
        for _ in 0..count {
            self.clock.advance(Duration::from_secs(3600));
            self.engine
                .record_source_unhealthy(source, generation, reason)
                .await
                .unwrap();
        }
    }
}

// Given notify on, a source that is on, and one the owner stops after its third failed check
// When the first fails twice, then a third time and more, each poll by a new channel as after a
//   restart; then answers, and fails three times again
// Then the stopped one is never told; the other gives one line at the third failure with its
//   reason in words and since when, nothing while it lasts nor at its return, and one line for the
//   next episode
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_source_that_keeps_failing_is_told_once_per_episode() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "notify": {"enabled": true, "max_per_hour": 20}}));
    host.approve_source("prix").await;
    host.approve_source("ancien").await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    host.failed_checks("source.ancien", 1, 3, "fetch:timeout")
        .await;
    host.engine.stop_source("source.ancien", 1).await.unwrap();
    host.failed_checks("source.prix", 1, 2, "fetch:timeout")
        .await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert!(bot.sent().await.is_empty(), "{:?}", bot.sent().await);
    assert_eq!(host.outages().await["sources"], json!([]));

    host.failed_checks("source.prix", 1, 1, "fetch:status_503")
        .await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let outages = host.outages().await;
    assert_eq!(outages["sources"][0]["source_id"], "source.prix");
    assert_eq!(outages["sources"][0]["reason"], "fetch:status_503");
    let line = |since: &str| {
        format!(
            "source.prix : lecture impossible depuis {} (le serveur a répondu par une erreur \
             HTTP 503)",
            paris_moment(since)
        )
    };
    let since = outages["sources"][0]["since"].as_str().unwrap().to_owned();
    assert_eq!(bot.sent().await, [line(&since)]);
    host.failed_checks("source.prix", 1, 5, "fetch:transport")
        .await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(bot.sent().await.len(), 1, "said once while it lasts");
    assert_eq!(host.outages().await["sources"][0]["since"], since.as_str());

    host.engine
        .admit_source_event("source.prix", 1, json!({"id": "i1"}), "i1")
        .await
        .unwrap();
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(bot.sent().await.len(), 1, "its return is not announced");
    assert_eq!(host.outages().await["sources"], json!([]));

    host.failed_checks("source.prix", 1, 3, "fetch:status_503")
        .await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(bot.sent().await.len(), 2, "a new episode is said");
    host.personas.close().await;
}

// Given notify on and two different workflows each failing once
// When the channel polls
// Then one message carries one opening line per workflow, in finish order, with the French
//   cause
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_workflows_failing_get_one_line_each() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "notify": {"enabled": true, "max_per_hour": 5}}));
    host.activate(&dividing_workflow_named("tri")).await;
    host.activate(&dividing_workflow_named("tri-deux")).await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let (_, state) = host.note_state("tri", "A", "note").await;
    assert_eq!(state, "failed");
    let (_, state) = host.note_state("tri-deux", "B", "note").await;
    assert_eq!(state, "failed");
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let sent = bot.sent().await;
    assert_eq!(sent.len(), 1, "{sent:?}");
    let state = host.state();
    let expected: Vec<String> = state["episodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|episode| {
            episode_line_text(
                episode["workflow"].as_str().unwrap(),
                1,
                episode["since"].as_u64().unwrap(),
                "échec",
            )
        })
        .collect();
    assert_eq!(expected.len(), 2);
    assert_eq!(sent[0].split('\n').collect::<Vec<_>>(), expected);
    host.personas.close().await;
}

// Given notify on and one workflow whose notes fail with an unreachable model, then with a
//   blank answer
// When the channel polls
// Then the workflow has two open episodes, one per cause, and two lines name both French causes
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_workflow_with_two_causes_gets_two_lines() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(outage_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "notify": {"enabled": true, "max_per_hour": 5}}));
    host.activate(&agent_note_workflow("classify")).await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let (_, state) = host.note_state("classify", "A", "DOWN").await;
    assert_eq!(state, "failed");
    let (_, state) = host.note_state("classify", "B", "BLANK").await;
    assert_eq!(state, "failed");
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let sent = bot.sent().await;
    assert_eq!(sent.len(), 1, "{sent:?}");
    let state = host.state();
    let expected: Vec<String> = state["episodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|episode| {
            let cause = episode["cause"].as_str().unwrap();
            let french = match cause {
                "outside_service_unavailable" => "service extérieur indisponible",
                "timeout" => "délai dépassé",
                _ => "échec",
            };
            episode_line_text(
                episode["workflow"].as_str().unwrap(),
                1,
                episode["since"].as_u64().unwrap(),
                french,
            )
        })
        .collect();
    assert_eq!(expected.len(), 2);
    assert_eq!(sent[0].split('\n').collect::<Vec<_>>(), expected);
    assert!(
        sent[0].contains("(service extérieur indisponible)"),
        "{sent:?}"
    );
    assert!(sent[0].contains("(échec)"), "{sent:?}");
    host.personas.close().await;
}

// Given notify on, one failing workflow whose episode was announced, and a second failure in
//   the same episode
// When the channel polls before six hours, then again with the last announcement made over six
//   hours ago
// Then nothing is sent before the six hours, and then one reminder carries the new count
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reminder_comes_after_six_hours_with_the_new_count() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(outage_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "notify": {"enabled": true, "max_per_hour": 5}}));
    host.activate(&agent_note_workflow("classify")).await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let (_, state) = host.note_state("classify", "A", "DOWN").await;
    assert_eq!(state, "failed");
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(bot.sent().await.len(), 1);
    let since = host.state()["episodes"][0]["since"].as_u64().unwrap();

    let (_, state) = host.note_state("classify", "B", "DOWN").await;
    assert_eq!(state, "failed");
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(bot.sent().await.len(), 1, "no reminder before six hours");
    let state = host.state();
    assert_eq!(state["episodes"][0]["count"], json!(2));
    assert_eq!(state["episodes"][0]["announced_count"], json!(1));

    let mut state = host.state();
    state["episodes"][0]["announced_at"] = json!(0);
    std::fs::write(
        host.dirs.data_dir.join("telegram-state.json"),
        state.to_string(),
    )
    .unwrap();
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let sent = bot.sent().await;
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert_eq!(
        sent[1],
        episode_line_text("classify", 2, since, "service extérieur indisponible")
    );
    let state = host.state();
    assert_eq!(state["episodes"][0]["announced_count"], json!(2));
    assert_ne!(state["episodes"][0]["announced_at"], json!(0));
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(bot.sent().await.len(), 2, "the reminder is not repeated");
    host.personas.close().await;
}

// Given an announced failure, six hours ago
// When the owner retires the workflow, pauses it, or pauses its persona
// Then no reminder follows and the next summary does not name it
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workflow_the_owner_stopped_is_not_recalled() {
    for way in ["retired", "paused", "persona paused"] {
        let bot = FakeBot::start().await;
        let host = Host::with_provider(outage_model().await, None).await;
        let mut config = json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                                "notify": {"enabled": true, "max_per_hour": 5}});
        host.telegram_file(&config);
        host.activate(&agent_note_workflow("classify")).await;
        host.notifying_channel(&bot).poll_once().await.unwrap();
        let (_, state) = host.note_state("classify", "A", "DOWN").await;
        assert_eq!(state, "failed");
        host.notifying_channel(&bot).poll_once().await.unwrap();
        assert_eq!(bot.sent().await.len(), 1);

        match way {
            "retired" => {
                let body = json!({"state": "enabled", "active_version": 1});
                let path = "/api/v1/workflows/classify/retire";
                let answered = host.owner("POST", path, &body).await;
                assert_eq!(answered.status(), StatusCode::OK);
            }
            "paused" => {
                let action = assistant_engine::WorkflowPauseAction::Pause;
                let preview = host.engine.preview_workflow_pause("classify", action);
                let token = preview.unwrap().unwrap().preview_token.unwrap();
                let done = host
                    .engine
                    .apply_workflow_pause("classify", action, &token.0);
                assert!(matches!(
                    done.await.unwrap(),
                    assistant_engine::WorkflowPauseOutcome::Applied(_)
                ));
            }
            _ => host.engine.pause_persona("budget").await.unwrap(),
        }

        let mut state = host.state();
        state["episodes"][0]["announced_at"] = json!(0);
        state["last_digest_day"] = json!("2020-01-01");
        std::fs::write(
            host.dirs.data_dir.join("telegram-state.json"),
            state.to_string(),
        )
        .unwrap();
        config["digest_at"] = json!("00:00");
        host.telegram_file(&config);
        host.notifying_channel(&bot).poll_once().await.unwrap();
        let sent = bot.sent().await;
        assert_eq!(sent.len(), 2, "{way}: the summary alone: {sent:?}");
        assert!(!sent[1].contains("classify"), "{way}: {}", sent[1]);
        host.personas.close().await;
    }
}

// Given a serving channel that no longer reaches Telegram
// When a task whose result was asked for ends meanwhile, then Telegram answers again
// Then the result arrives
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_result_ready_while_telegram_is_unreachable_arrives_later() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "notify": {"enabled": true, "max_per_hour": 5}}));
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
// Then the two others still leave
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_lost_message_does_not_hold_back_the_others() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "notify": {"enabled": true, "max_per_hour": 5}}));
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
    host.personas.close().await;
}

// Given a failure, a task result and a summary due, and a Bot API that takes none of them yet
// When the channel polls again once it does
// Then each arrives, once
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_that_never_left_is_sent_later() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(outage_model().await, None).await;
    let mut config = json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                            "notify": {"enabled": true, "max_per_hour": 2}});
    host.telegram_file(&config);
    host.activate(&agent_note_workflow("classify")).await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let (_, state) = host.note_state("classify", "A", "DOWN").await;
    assert_eq!(state, "failed");
    let id = host.budget_todo_marked("Compte", true).await;
    host.finish_manual_task_with(&id, 0, "TOUT-EST-LA").await;
    let mut state = host.state();
    state["last_digest_day"] = json!("2020-01-01");
    std::fs::write(
        host.dirs.data_dir.join("telegram-state.json"),
        state.to_string(),
    )
    .unwrap();
    config["digest_at"] = json!("00:00");
    host.telegram_file(&config);

    // Longer than a sender waits: it gives up at once.
    bot.throttle(&[3600; 3]);
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(bot.sent().await.len(), 3, "each was tried");
    host.notifying_channel(&bot).poll_once().await.unwrap();
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let sent = bot.sent().await;
    assert_eq!(sent.len(), 6, "{sent:?}");
    let mut first = sent[..3].to_vec();
    let mut again = sent[3..].to_vec();
    first.sort();
    again.sort();
    assert_eq!(first, again);
    host.personas.close().await;
}

// Given a card waiting on the owner
// When Telegram refuses it for good
// Then it is not sent again at each sweep
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_ask_card_is_not_sent_again() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID}));
    host.activate(&ask_workflow("choix", false)).await;
    let (run_id, state) = host.note_state("choix", "R-1", "que faire ?").await;
    assert_eq!(state, "waiting", "{run_id}");
    bot.refuses_send("que faire").await;
    let channel = host.notifying_channel(&bot);
    channel.poll_once().await.unwrap();
    assert_eq!(bot.send_bodies().await.len(), 1, "it was tried");
    channel.poll_once().await.unwrap();
    assert_eq!(bot.send_bodies().await.len(), 1);
    host.personas.close().await;
}

/// Pauses or resumes the failing workflow, or its persona.
async fn hold_classify(host: &Host, persona: bool, pause: bool) {
    use assistant_engine::WorkflowPauseAction::{Pause, Resume};
    match (persona, pause) {
        (false, true) => transition_pause(&host.engine, "classify", Pause).await,
        (false, false) => transition_pause(&host.engine, "classify", Resume).await,
        (true, true) => host.engine.pause_persona("budget").await.unwrap(),
        (true, false) => {
            host.engine.resume_persona("budget").await.unwrap();
        }
    }
}

// Given an announced failure, then a pause of the workflow or of its persona
// When it is resumed and a run succeeds
// Then he is told the workflow works again
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workflow_that_works_again_after_a_pause_is_told() {
    for persona in [false, true] {
        let bot = FakeBot::start().await;
        let host = Host::with_provider(outage_model().await, None).await;
        host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                                   "notify": {"enabled": true, "max_per_hour": 5}}));
        host.activate(&agent_note_workflow("classify")).await;
        host.notifying_channel(&bot).poll_once().await.unwrap();
        assert_eq!(host.note_state("classify", "A", "DOWN").await.1, "failed");
        host.notifying_channel(&bot).poll_once().await.unwrap();
        hold_classify(&host, persona, true).await;
        host.notifying_channel(&bot).poll_once().await.unwrap();
        hold_classify(&host, persona, false).await;
        assert_eq!(
            host.note_state("classify", "B", "note").await.1,
            "succeeded"
        );
        host.notifying_channel(&bot).poll_once().await.unwrap();
        let sent = bot.sent().await;
        assert_eq!(sent.len(), 2, "persona {persona}: {sent:?}");
        assert!(sent[1].contains("fonctionne de nouveau"), "{sent:?}");
        host.personas.close().await;
    }
}

// Given a run under way
// When the workflow or its persona is paused and the run then fails
// Then the failure is told
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_that_fails_after_a_pause_is_told() {
    for persona in [false, true] {
        let bot = FakeBot::start().await;
        let model = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(500).set_delay(Duration::from_secs(2)))
            .mount(&model)
            .await;
        let host = Host::with_provider(model, None).await;
        host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                                   "notify": {"enabled": true, "max_per_hour": 5}}));
        host.activate(&agent_note_workflow("classify")).await;
        host.notifying_channel(&bot).poll_once().await.unwrap();
        let engine = host.engine.clone();
        let run = tokio::spawn(async move {
            engine
                .run_owner_note("classify", "A", "DOWN", None)
                .await
                .unwrap()
        });
        for _ in 0..400 {
            let received = host.provider.received_requests().await.unwrap();
            if !received.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        hold_classify(&host, persona, true).await;
        let assistant_engine::NoteSubmitted::Started(run) = run.await.unwrap() else {
            panic!("not started");
        };
        assert_eq!(run.state.as_deref(), Some("failed"));
        host.notifying_channel(&bot).poll_once().await.unwrap();
        let sent = bot.sent().await;
        assert_eq!(sent.len(), 1, "persona {persona}: {sent:?}");
        host.personas.close().await;
    }
}

// Given notify on with one message an hour, the hour's slot already spent, and three failing
//   workflows whose first one fails again while the budget is full
// When the channel polls twice while the budget is full, then after the hour is free
// Then no line is lost: the next allowed message carries the three openings, the first with its
//   up-to-date count, and a later poll repeats none
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn budget_held_episode_lines_go_out_later_with_up_to_date_counts() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "notify": {"enabled": true, "max_per_hour": 1}}));
    for id in ["tri-a", "tri-b", "tri-c"] {
        host.activate(&dividing_workflow_named(id)).await;
    }
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let spent = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let mut state = host.state();
    state["notices"] = json!([spent]);
    std::fs::write(
        host.dirs.data_dir.join("telegram-state.json"),
        state.to_string(),
    )
    .unwrap();
    for (workflow, reference) in [("tri-a", "A"), ("tri-b", "B"), ("tri-c", "C")] {
        let (_, state) = host.note_state(workflow, reference, "note").await;
        assert_eq!(state, "failed");
    }
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert!(
        bot.sent().await.is_empty(),
        "over the hour's budget it waits"
    );
    let (_, state) = host.note_state("tri-a", "D", "note").await;
    assert_eq!(state, "failed");
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert!(bot.sent().await.is_empty());
    let state = host.state();
    assert_eq!(state["episodes"].as_array().unwrap().len(), 3);
    assert_eq!(state["episodes"][0]["count"], json!(2));
    assert!(state["episodes"][0]["announced_at"].is_null());

    let mut state = host.state();
    state["notices"] = json!([]);
    std::fs::write(
        host.dirs.data_dir.join("telegram-state.json"),
        state.to_string(),
    )
    .unwrap();
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let sent = bot.sent().await;
    assert_eq!(sent.len(), 1, "{sent:?}");
    let state = host.state();
    let expected: Vec<String> = state["episodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|episode| {
            episode_line_text(
                episode["workflow"].as_str().unwrap(),
                episode["count"].as_u64().unwrap(),
                episode["since"].as_u64().unwrap(),
                "échec",
            )
        })
        .collect();
    assert_eq!(expected.len(), 3);
    assert_eq!(sent[0].split('\n').collect::<Vec<_>>(), expected);
    assert!(sent[0].contains("tri-a : 2 exécution(s)"), "{sent:?}");
    for episode in state["episodes"].as_array().unwrap() {
        assert_eq!(episode["announced_count"], episode["count"]);
        assert!(!episode["announced_at"].is_null());
    }
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(bot.sent().await.len(), 1, "nothing is repeated");
    host.personas.close().await;
}

// Given notify on and failures that finished before the channel's first poll
// When the channel first polls
// Then nothing is announced, the cursor starts at the latest finished run and no episode opens
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn first_time_notifications_with_past_failures_announce_nothing() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "notify": {"enabled": true, "max_per_hour": 5}}));
    host.activate(&dividing_workflow()).await;
    let past = host.note_state("tri", "A", "note").await;
    assert_eq!(past.1, "failed");
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert!(bot.sent().await.is_empty(), "{:?}", bot.sent().await);
    let state = host.state();
    assert_eq!(
        state["finished_cursor"].as_i64(),
        host.engine.latest_finished_sequence().unwrap()
    );
    assert!(state.get("episodes").is_none());
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert!(bot.sent().await.is_empty());
    host.personas.close().await;
}

// Given notify on and a workflow failing three times in a row
// When the channel polls, then polls again
// Then one message carries the episode opening line and one « désactivé » line naming the
//   workflow and the incident task, and later polls repeat neither
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workflow_failing_three_times_announces_the_episode_and_one_disabled_line() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "notify": {"enabled": true, "max_per_hour": 5}}));
    host.activate(&dividing_workflow()).await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    for reference in ["A", "B", "C"] {
        let (_, state) = host.note_state("tri", reference, "note").await;
        assert_eq!(state, "failed", "{reference}");
    }
    let incidents = host
        .engine
        .tasks(&assistant_api::web::TaskQuery {
            category: Some("workflow_failure".into()),
            ..Default::default()
        })
        .unwrap()
        .items;
    assert_eq!(incidents.len(), 1);
    let incident = incidents[0].id.clone();
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let sent = bot.sent().await;
    assert_eq!(sent.len(), 1, "{sent:?}");
    let since = host.state()["episodes"][0]["since"].as_u64().unwrap();
    assert_eq!(
        sent[0].split('\n').collect::<Vec<_>>(),
        [
            episode_line_text("tri", 3, since, "échec"),
            format!(
                "tri désactivé après trois échecs ; voir la fiche dans l'application ({incident})"
            ),
        ]
    );
    host.notifying_channel(&bot).poll_once().await.unwrap();
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(bot.sent().await.len(), 1, "neither line is repeated");
    host.personas.close().await;
}

// Given notify on with a web_url and a workflow failing three times
// When the channel polls
// Then the disabled line ends at the incident's page in the web app
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_disabled_line_links_to_the_incident_page_when_web_url_is_set() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "web_url": "https://bosco.example/",
                               "notify": {"enabled": true, "max_per_hour": 5}}));
    host.activate(&dividing_workflow()).await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    for reference in ["A", "B", "C"] {
        let (_, state) = host.note_state("tri", reference, "note").await;
        assert_eq!(state, "failed", "{reference}");
    }
    let incidents = host
        .engine
        .tasks(&assistant_api::web::TaskQuery {
            category: Some("workflow_failure".into()),
            ..Default::default()
        })
        .unwrap()
        .items;
    let incident = incidents[0].id.clone();
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let sent = bot.sent().await;
    assert_eq!(sent.len(), 1, "{sent:?}");
    let disabled = sent[0]
        .split('\n')
        .find(|line| line.contains("désactivé après trois échecs"))
        .expect("a disabled line");
    assert_eq!(
        disabled,
        format!(
            "tri désactivé après trois échecs ; https://bosco.example/#taches/{}",
            incident.replace(':', "%3A")
        )
    );
    assert!(!disabled.contains("voir la fiche"), "{disabled}");
    host.personas.close().await;
}

// Given notify on and a webhook source stopped at generation 1, then replaced at generation 2
//   and stopped again
// When the channel polls after each change
// Then the first stop is one line, the replacement says nothing, the second stop is one more
//   line, and later polls repeat nothing
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stopping_the_webhook_source_is_announced_once_per_stop() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "notify": {"enabled": true, "max_per_hour": 5}}));
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let first = "1".repeat(64);
    let second = "2".repeat(64);
    assert_eq!(
        host.engine
            .provision_webhook("relance", &first, false)
            .await
            .unwrap(),
        assistant_engine::WebhookProvisioned::Provisioned { generation: 1 }
    );
    host.engine.stop_webhook(1).await.unwrap();
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let line = "Source Webhook arrêtée : les envois sont refusés jusqu'à sa remise en service.";
    assert_eq!(bot.sent().await, [line]);
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(bot.sent().await, [line], "the stop is announced once");

    assert_eq!(
        host.engine
            .provision_webhook("relance", &second, true)
            .await
            .unwrap(),
        assistant_engine::WebhookProvisioned::Provisioned { generation: 2 }
    );
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(bot.sent().await.len(), 1, "an active source says nothing");
    host.engine.stop_webhook(2).await.unwrap();
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(bot.sent().await, [line, line]);
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(
        bot.sent().await.len(),
        2,
        "the second stop is announced once"
    );
    host.personas.close().await;
}

// Given notify on with an existing workflow-failure incident and a stopped webhook source
// When the channel first polls
// Then nothing is announced and later polls announce nothing either
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn first_time_notifications_with_an_incident_and_stopped_source_announce_nothing() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "notify": {"enabled": true, "max_per_hour": 5}}));
    host.activate(&dividing_workflow()).await;
    for reference in ["A", "B", "C"] {
        let (_, state) = host.note_state("tri", reference, "note").await;
        assert_eq!(state, "failed", "{reference}");
    }
    let incidents = host
        .engine
        .tasks(&assistant_api::web::TaskQuery {
            category: Some("workflow_failure".into()),
            ..Default::default()
        })
        .unwrap()
        .items;
    assert_eq!(incidents.len(), 1);
    assert_eq!(
        host.engine
            .provision_webhook("relance", &"3".repeat(64), false)
            .await
            .unwrap(),
        assistant_engine::WebhookProvisioned::Provisioned { generation: 1 }
    );
    host.engine.stop_webhook(1).await.unwrap();
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert!(bot.sent().await.is_empty(), "{:?}", bot.sent().await);
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert!(bot.sent().await.is_empty());
    host.personas.close().await;
}

/// Inserts the running, waiting and reclaimed runs for the stalled-run tests, on workflow `tri`.
fn insert_stalled_runs(host: &Host, base: i64) {
    let db = rusqlite::Connection::open(host.dirs.data_dir.join("engine.db")).unwrap();
    db.busy_timeout(Duration::from_secs(5)).unwrap();
    db.execute_batch(&format!(
        "INSERT INTO run(id,workflow_id,definition_version,state,admission_sequence,claim_owner,claim_generation,claim_expiry,remaining_allowance_ms)
           VALUES
             ('stalled-six','tri',1,'running',901,'w',1,{},60000),
             ('stalled-four','tri',1,'running',902,'w',1,{},60000),
             ('waiting-old','tri',1,'waiting',903,'w',1,{},60000),
             ('reclaimed','tri',1,'running',904,'w',1,{},60000);",
        base - 6 * 60 * 1000,
        base - 4 * 60 * 1000,
        base - 10 * 60 * 1000,
        base + 60 * 1000,
    ))
    .unwrap();
}

// Given notify on and four runs: one running whose claim expired six minutes ago, one whose
//   claim expired four minutes ago, a waiting run with an old expiry and one reclaimed with a
//   future expiry
// When the channel polls, then polls again
// Then only the six-minute run is in the stalled read and announced once, with the Paris minute
//   of its claim expiry
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stalled_runs_are_announced_once_and_only_past_the_claim_grace() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "notify": {"enabled": true, "max_per_hour": 5}}));
    host.activate(&dividing_workflow()).await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let base = now_ms();
    insert_stalled_runs(&host, base);
    let stalled = host.engine.stalled_runs().unwrap();
    assert_eq!(
        stalled
            .iter()
            .map(|run| run.id.as_str())
            .collect::<Vec<_>>(),
        ["stalled-six"]
    );
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let line = format!(
        "tri : une exécution n'avance plus depuis {}",
        paris_minute(((base - 6 * 60 * 1000) / 1000) as u64)
    );
    assert_eq!(bot.sent().await, [line]);
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(
        bot.sent().await.len(),
        1,
        "the stalled run is announced once"
    );
    host.personas.close().await;
}

// Given notify on and a stalled running run already present when the channel first polls
// When the channel first polls
// Then nothing is announced and later polls announce nothing either
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn first_time_notifications_with_a_stalled_run_announce_nothing() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "notify": {"enabled": true, "max_per_hour": 5}}));
    host.activate(&dividing_workflow()).await;
    insert_stalled_runs(&host, now_ms());
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert!(bot.sent().await.is_empty(), "{:?}", bot.sent().await);
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert!(bot.sent().await.is_empty());
    host.personas.close().await;
}

// Given notify on and an approved note workflow capped at one run per day
// When the channel first polls, one note runs, a second note is refused by the cap, the channel
//   polls twice, the clock passes to the next Paris day, another note is refused there, and the
//   channel polls
// Then the cap line is announced once for the first day and once for the next day, with the
//   workflow id, the cap and midnight
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_daily_cap_stopping_runs_is_announced_once_per_workflow_and_paris_day() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "notify": {"enabled": true, "max_per_hour": 5}}));
    let mut capped = note_workflow("capped");
    capped["limits"]["runs_per_day"] = json!(1);
    host.activate(&capped).await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    host.note_state("capped", "R-1", "note").await;
    let refused = host
        .engine
        .run_owner_note("capped", "R-2", "note", None)
        .await
        .unwrap();
    assert_eq!(
        refused,
        assistant_engine::NoteSubmitted::Refused(assistant_engine::Refusal::RunsPerDayReached)
    );
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let line = "capped : plafond de 1 exécutions par jour atteint ; les suivantes sont ignorées jusqu'à minuit";
    assert_eq!(bot.sent().await, [line]);
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(bot.sent().await, [line], "one line per workflow and day");
    host.clock.advance(Duration::from_secs(24 * 3600));
    host.note_state("capped", "R-3", "note").await;
    let refused = host
        .engine
        .run_owner_note("capped", "R-4", "note", None)
        .await
        .unwrap();
    assert_eq!(
        refused,
        assistant_engine::NoteSubmitted::Refused(assistant_engine::Refusal::RunsPerDayReached)
    );
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(bot.sent().await, [line, line]);
    host.personas.close().await;
}

/// The line announcing unresolved unknown-outcome tool calls of `workflow`.
fn unknown_line_text(workflow: &str, count: u64, since: u64) -> String {
    format!(
        "{workflow} : {count} appel(s) d'outil à l'issue inconnue depuis {} ; à vérifier dans l'application",
        paris_minute(since)
    )
}

/// Inserts one unresolved unknown-outcome incident of `workflow`, carrying its run in evidence.
/// The run itself is inserted too so the channel resolves the workflow through the engine.
fn insert_unknown_effect_incident(host: &Host, workflow: &str, index: usize) -> String {
    let db = rusqlite::Connection::open(host.dirs.data_dir.join("engine.db")).unwrap();
    db.busy_timeout(Duration::from_secs(5)).unwrap();
    let run = format!("event:{index}:{workflow}");
    db.execute(
        "INSERT OR IGNORE INTO run(id,workflow_id,definition_version,state,admission_sequence)
         VALUES (?1,?2,NULL,'stopped',?3)",
        rusqlite::params![run, workflow, index as i64 + 1],
    )
    .unwrap();
    let effect = format!("tool:{run}:call:0");
    let id = format!("effect-recovery:{effect}");
    let evidence = json!([format!("run={run} effect={effect}")]).to_string();
    db.execute(
        "INSERT INTO task(id,title,description,kind,category,state,assignee_kind,assignee_id,
                          creator_kind,required_rights,evidence)
         VALUES (?1,'Effect outcome unknown','Effect outcome unknown','incident','effect_recovery',
                 'todo','persona','coordinator','effect_recovery','[]',?2)",
        rusqlite::params![id, evidence],
    )
    .unwrap();
    id
}

fn resolve_unknown_incidents(host: &Host, ids: &[String]) {
    let db = rusqlite::Connection::open(host.dirs.data_dir.join("engine.db")).unwrap();
    db.busy_timeout(Duration::from_secs(5)).unwrap();
    for id in ids {
        db.execute(
            "UPDATE task SET state='done', ever_terminal=1 WHERE id=?1",
            [id],
        )
        .unwrap();
    }
}

// Given notify already on and unresolved unknown-outcome incidents of two workflows, five for
//   `veille` and two for `autre`
// When the channel polls; a sixth `veille` incident appears; the last announcement is made six
//   hours old; all `veille` incidents are resolved and a new one appears
// Then the first poll sends one line per workflow with the counts five and two; the sixth sends
//   nothing new; six hours later one reminder carries six; after resolution nothing is sent
//   and a new incident opens a fresh line
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn persona_attempt_incidents_seed_then_notify_once() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "notify": {"enabled": true, "max_per_hour": 5}}));
    let incident = |session: &'static str| async {
        let started = host
            .engine
            .start_delegated_task(
                "coordinator",
                assistant_engine::NewTask {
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
        let id = &started.task.item.id;
        assert!(
            host.engine
                .open_delegation_attempt(id, started.generation, session, session)
                .await
                .unwrap()
        );
        assert!(
            host.engine
                .record_attempt_call_dispatched(id, started.generation, "write-1", "order", false)
                .await
                .unwrap()
        );
        assert_eq!(host.engine.fail_interrupted_delegations().await.unwrap(), 1);
    };
    // Given an incident already on the board, the first scan seeds it without a message.
    incident("Existing order").await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert!(bot.sent().await.is_empty());
    // When a second incident arrives, then it sends one message and is never repeated.
    incident("New order").await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let sent = bot.sent().await;
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains("New order"));
    assert!(!sent[0].contains("Existing order"));
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(bot.sent().await.len(), 1);
}

impl Host {
    /// A todo task `title` for `persona`, created by the owner; its id.
    async fn todo_for(&self, persona: &str, title: &str) -> String {
        self.engine
            .create_owner_task(
                assistant_engine::NewTask {
                    title: title.into(),
                    description: "secret description".into(),
                    category: "test".into(),
                    due_at: None,
                    assignee: format!("persona:{persona}"),
                    result_request: false,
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

    /// The channel with notifications on since before any task ended.
    fn already_notifying(&self) {
        self.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                                   "notify": {"enabled": true, "max_per_hour": 60}}));
        let state = json!({"offset": 0, "notified": []});
        let file = self.dirs.data_dir.join("telegram-state.json");
        std::fs::write(file, state.to_string()).unwrap();
    }
}

// Given a task created before fifty-one others, which the board ran and the channel announced
// When the board starts the older one and it ends
// Then its end is announced, once
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_old_task_that_ends_after_fifty_newer_ones_is_announced_once() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.already_notifying();
    let old = host.todo_for("coordinator", "Oldest").await;
    for _ in 0..3 {
        host.ended_board_tasks(17).await;
        host.notifying_channel(&bot).poll_once().await.unwrap();
    }
    assert_eq!(bot.sent().await.len(), 3);
    assert_eq!(host.run_next_board_task("coordinator").await, old);
    for _ in 0..2 {
        host.notifying_channel(&bot).poll_once().await.unwrap();
    }
    let sent = bot.sent().await;
    assert_eq!(sent.len(), 4, "{:?}", &sent[3..]);
    assert!(sent[3].contains("Oldest"), "{}", sent[3]);
    host.personas.close().await;
}

// Given a channel that announced an end
// When it polls again and nothing happened
// Then its state file is not written again
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_poll_where_nothing_happened_leaves_the_state_file_alone() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.already_notifying();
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

// Given more ends announced than the state keeps the keys of
// When the channel polls again and nothing has ended since
// Then none is announced a second time
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_end_the_state_no_longer_keeps_is_not_announced_again() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.already_notifying();
    for _ in 0..6 {
        host.ended_board_tasks(50).await;
        host.notifying_channel(&bot).poll_once().await.unwrap();
    }
    assert_eq!(host.state()["notified"].as_array().unwrap().len(), 500);
    for _ in 0..2 {
        host.notifying_channel(&bot).poll_once().await.unwrap();
    }
    let sent = bot.sent().await;
    assert_eq!(sent.len(), 6, "{:?}", sent.last());
    host.personas.close().await;
}

// Given sixty tasks that ended before notifications were ever on
// When the channel starts and polls again
// Then none of them is announced
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ends_from_before_the_first_notification_stay_untold_past_one_scan() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "notify": {"enabled": true}}));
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
                "coordinator",
                assistant_engine::NewTask {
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unresolved_unknown_effects_are_announced_per_workflow_once_and_reminded() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "notify": {"enabled": true, "max_per_hour": 5}}));
    host.activate(&dividing_workflow_named("veille")).await;
    host.activate(&dividing_workflow_named("autre")).await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let mut veille = Vec::new();
    for index in 0..5 {
        veille.push(insert_unknown_effect_incident(&host, "veille", index));
    }
    for index in 0..2 {
        insert_unknown_effect_incident(&host, "autre", index);
    }
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let sent = bot.sent().await;
    assert_eq!(sent.len(), 1, "{sent:?}");
    let state = host.state();
    let group_since = |workflow: &str| {
        state["unknown_incidents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|group| group["workflow"] == workflow)
            .unwrap()["since"]
            .as_u64()
            .unwrap()
    };
    let veille_since = group_since("veille");
    let autre_since = group_since("autre");
    let lines = sent[0].split('\n').collect::<Vec<_>>();
    assert_eq!(lines.len(), 2, "{lines:?}");
    for expected in [
        unknown_line_text("veille", 5, veille_since),
        unknown_line_text("autre", 2, autre_since),
    ] {
        assert!(lines.contains(&expected.as_str()), "{lines:?}");
    }

    veille.push(insert_unknown_effect_incident(&host, "veille", 5));
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(
        bot.sent().await.len(),
        1,
        "a new incident of an already announced workflow says nothing"
    );

    let mut state = host.state();
    for group in state["unknown_incidents"].as_array_mut().unwrap() {
        if group["workflow"] == "veille" {
            group["announced_at"] = json!(0);
        }
    }
    std::fs::write(
        host.dirs.data_dir.join("telegram-state.json"),
        state.to_string(),
    )
    .unwrap();
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let sent = bot.sent().await;
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert_eq!(sent[1], unknown_line_text("veille", 6, veille_since));

    resolve_unknown_incidents(&host, &veille);
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(bot.sent().await.len(), 2, "resolution says nothing");
    insert_unknown_effect_incident(&host, "veille", 6);
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let sent = bot.sent().await;
    assert_eq!(sent.len(), 3, "{sent:?}");
    let state = host.state();
    let new_since = state["unknown_incidents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|group| group["workflow"] == "veille")
        .unwrap()["since"]
        .as_u64()
        .unwrap();
    assert_eq!(
        sent[2],
        unknown_line_text("veille", 1, new_since),
        "a resolved group opens a fresh line when a new incident appears"
    );
    host.personas.close().await;
}

// Given notify on with existing unresolved unknown-outcome incidents before the first poll
// When the channel first polls, then polls again
// Then nothing is announced
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn first_time_notifications_with_unknown_incidents_announce_nothing() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "notify": {"enabled": true, "max_per_hour": 5}}));
    host.activate(&dividing_workflow_named("veille")).await;
    insert_unknown_effect_incident(&host, "veille", 0);
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert!(bot.sent().await.is_empty(), "{:?}", bot.sent().await);
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert!(bot.sent().await.is_empty());
    host.personas.close().await;
}

// Given notify on with a web_url and two unresolved incidents of one workflow
// When the channel polls
// Then the opening line links to the oldest incident's page in the web app
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unknown_effect_line_links_to_the_oldest_incident_when_web_url_is_set() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "web_url": "https://bosco.example/",
                               "notify": {"enabled": true, "max_per_hour": 5}}));
    host.activate(&dividing_workflow_named("veille")).await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let oldest = insert_unknown_effect_incident(&host, "veille", 0);
    insert_unknown_effect_incident(&host, "veille", 1);
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let sent = bot.sent().await;
    assert_eq!(sent.len(), 1, "{sent:?}");
    let since = host.state()["unknown_incidents"][0]["since"]
        .as_u64()
        .unwrap();
    assert_eq!(
        sent[0],
        format!(
            "veille : 2 appel(s) d'outil à l'issue inconnue depuis {} ; https://bosco.example/#taches/{}",
            paris_minute(since),
            oldest.replace(':', "%3A")
        )
    );
    host.personas.close().await;
}

// Given a workflow that fails and the channel given the engine, with no notify setting, then
//   with notify present but disabled
// When runs fail and the channel polls
// Then nothing is ever announced
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failures_are_not_announced_unless_the_file_turns_notify_on() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.activate(&dividing_workflow()).await;
    let silent = [
        json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID}),
        json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
               "notify": {"enabled": false, "max_per_hour": 5}}),
        json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID, "notify": {"max_per_hour": 5}}),
    ];
    for (n, file) in silent.iter().enumerate() {
        host.telegram_file(file);
        host.notifying_channel(&bot).poll_once().await.unwrap();
        host.failing_run(&format!("{n}")).await;
        host.notifying_channel(&bot).poll_once().await.unwrap();
    }
    assert!(bot.sent().await.is_empty(), "{:?}", bot.sent().await);
    host.personas.close().await;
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
                assistant_engine::NewTask {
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
                assistant_engine::DelegationEnd::Done {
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
                assistant_engine::DelegationEnd::Done {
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

// Given the private chat with notify on, a board-started task ended done with a secret result
// When the channel polls before and after it ends, then polls again
// Then one line names the persona, the title and the state, holds neither the result nor the
//   description, and is sent once
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_automatic_task_ending_done_is_announced_once_without_its_result() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "notify": {"enabled": true, "max_per_hour": 5}}));
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let (id, lock, generation) = host.board_started_task("Pay the invoice").await;
    host.finish_board_task(&id, &lock, generation, "SECRET RESULT")
        .await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let sent = bot.sent().await;
    assert_eq!(
        sent,
        ["budget finished: Pay the invoice (done); see the task in the web app."]
    );
    assert!(!sent[0].contains("SECRET"), "{sent:?}");
    assert!(!sent[0].contains("secret"), "{sent:?}");
    let state = std::fs::read_to_string(host.dirs.data_dir.join("telegram-state.json")).unwrap();
    assert!(!state.contains("SECRET"), "{state}");
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(bot.sent().await.len(), 1, "announced once");
    host.personas.close().await;
}

// Given the private chat with notify on and a web_url with a trailing slash, a board-started task
// When it ends done and the channel polls
// Then the one sent line names the task and ends with the web app's page for it, without the
//   result
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_automatic_task_line_links_the_web_app_when_configured() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "web_url": "https://bosco.example/",
                               "notify": {"enabled": true, "max_per_hour": 5}}));
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let (id, lock, generation) = host.board_started_task("Pay the invoice").await;
    host.finish_board_task(&id, &lock, generation, "SECRET RESULT")
        .await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let sent = bot.sent().await;
    let expected =
        format!("budget finished: Pay the invoice (done); https://bosco.example/#taches/{id}");
    assert_eq!(sent, [expected.as_str()]);
    assert!(!sent[0].contains("SECRET"), "{sent:?}");
    host.personas.close().await;
}

// Given the private chat with notify on and results asked for, a board-started task ended done
//   with a three-line answer
// When the channel polls after it ends, then polls again
// Then one message of its own carries the persona and title, the answer and the fallback
//   reference, no finished line, and is not repeated
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_automatic_task_result_is_sent_once_as_its_own_message() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "notify": {"enabled": true, "max_per_hour": 5}}));
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let (id, lock, generation) = host.board_started_marked_task("Pay the invoice").await;
    let answer = "Première ligne\nDeuxième ligne\nTroisième ligne";
    host.finish_board_task(&id, &lock, generation, answer).await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let sent = bot.sent().await;
    assert_eq!(
        sent,
        [format!(
            "budget — Pay the invoice\n\n{answer}\n\nvoir la fiche dans l'application ({id})"
        )]
    );
    assert!(!sent[0].contains("finished"), "{sent:?}");
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(bot.sent().await.len(), 1, "sent once");
    host.personas.close().await;
}

// Given notify on, results asked for and a web_url, a board-started task ended done with an
//   answer
// When the channel polls
// Then its result message ends with the web app's task page and not the fallback reference
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_automatic_task_result_links_the_web_app_when_configured() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "web_url": "https://bosco.example/",
                               "notify": {"enabled": true, "max_per_hour": 5}}));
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
    assert!(!sent[0].contains("voir la fiche"), "{sent:?}");
    host.personas.close().await;
}

// Given notify on with results, a board-started task ended with a 2 000-character answer
// When the channel polls
// Then the result message carries the first 1 500 characters and the continuation marker
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_automatic_task_result_clips_a_long_answer() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "notify": {"enabled": true, "max_per_hour": 5}}));
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let (id, lock, generation) = host.board_started_marked_task("Long task").await;
    host.finish_board_task(&id, &lock, generation, &"y".repeat(2000))
        .await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let clipped = format!("{}… (suite dans l'application)", "y".repeat(1500));
    assert_eq!(
        bot.sent().await,
        [format!(
            "budget — Long task\n\n{clipped}\n\nvoir la fiche dans l'application ({id})"
        )]
    );
    host.personas.close().await;
}

// Given notify on with results, a board-started task ended with an answer carrying CR, TAB and
//   BEL and real line breaks
// When the channel polls
// Then those control characters are dropped and the line breaks remain
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_automatic_task_result_drops_control_characters_but_keeps_line_breaks() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "notify": {"enabled": true, "max_per_hour": 5}}));
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let (id, lock, generation) = host.board_started_marked_task("Cleaned task").await;
    host.finish_board_task(&id, &lock, generation, "ligne un\r\nligne\tdeux\u{7}\nfin")
        .await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(
        bot.sent().await,
        [format!(
            "budget — Cleaned task\n\nligne un\nlignedeux\nfin\n\nvoir la fiche dans l'application ({id})"
        )]
    );
    host.personas.close().await;
}

// Given notify on, a marked task the owner started by hand and ended done with an answer
// When the channel polls, then polls again
// Then one result message carries the persona, the title and the answer, the state keys it by
//   the attempt's last lock generation, and it is not sent again
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_marked_hand_started_task_sends_its_result_once() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "notify": {"enabled": true, "max_per_hour": 5}}));
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let manual = host.budget_todo_marked("Asked task", true).await;
    host.finish_manual_task_with(&manual, 0, "the asked answer")
        .await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let sent = bot.sent().await;
    assert_eq!(
        sent,
        [format!(
            "budget — Asked task\n\nthe asked answer\n\nvoir la fiche dans l'application ({manual})"
        )]
    );
    assert!(!sent[0].contains("finished"), "{sent:?}");
    let state = host.state();
    assert_eq!(
        state["notified"],
        json!([
            format!("task-result:{manual}:1"),
            format!("task-end:{manual}:1")
        ]),
        "{state}"
    );
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(bot.sent().await.len(), 1, "sent once");
    host.personas.close().await;
}

// Given notify on, an unmarked task the owner started by hand and ended done with an answer
// When the channel polls
// Then nothing is sent
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hand_started_done_task_sends_no_result() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "notify": {"enabled": true, "max_per_hour": 5}}));
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let manual = host.budget_todo("Manual task").await;
    host.finish_manual_task(&manual, 0).await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert!(bot.sent().await.is_empty(), "{:?}", bot.sent().await);
    host.personas.close().await;
}

// Given notify on, a marked board-started task that ended blocked with a reason
// When the channel polls
// Then no result is sent and only the usual finished line is
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_blocked_marked_board_task_keeps_its_finished_line_only() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "notify": {"enabled": true, "max_per_hour": 5}}));
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let (id, lock, generation) = host.board_started_marked_task("Blocked task").await;
    let ended = host
        .engine
        .close_delegated_task(
            &id,
            &lock,
            generation,
            assistant_engine::DelegationEnd::Blocked {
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
        ["budget finished: Blocked task (blocked); see the task in the web app."]
    );
    host.personas.close().await;
}

// Given notify on with results and one message an hour, two board-started tasks ended done with
//   answers, one older than the other
// When the channel polls, polls again within the hour, then polls after the hour is free again
// Then the older result is sent alone first, the newer waits, and then it goes out alone
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_result_waits_for_the_hourly_budget_oldest_first() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "notify": {"enabled": true, "max_per_hour": 1}}));
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let (first, lock, generation) = host.board_started_marked_task("First task").await;
    host.finish_board_task(&first, &lock, generation, "first answer")
        .await;
    let (second, lock, generation) = host.board_started_marked_task("Second task").await;
    host.finish_board_task(&second, &lock, generation, "second answer")
        .await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let sent = bot.sent().await;
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].contains("first answer"), "{sent:?}");
    assert!(!sent[0].contains("second answer"), "{sent:?}");
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(bot.sent().await.len(), 1, "the newer result waits");
    let mut state = host.state();
    state["notices"] = json!([0]);
    std::fs::write(
        host.dirs.data_dir.join("telegram-state.json"),
        state.to_string(),
    )
    .unwrap();
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let sent = bot.sent().await;
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert!(sent[1].contains("second answer"), "{sent:?}");
    assert!(!sent[1].contains("first answer"), "{sent:?}");
    host.personas.close().await;
}

// Given notify on with results, a board-started task already ended done with an answer when the
//   channel first polls
// When the channel polls, then polls again
// Then the old result is never sent
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_result_ended_before_notifications_were_first_on_is_not_sent() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "notify": {"enabled": true, "max_per_hour": 5}}));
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

// Given the private chat with notify on, a board-started task failed by the restart recovery
// When the channel polls
// Then the failure is announced as that task's ending
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_automatic_task_failed_by_restart_recovery_is_announced() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "notify": {"enabled": true, "max_per_hour": 5}}));
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let _ = host.board_started_task("Recovered task").await;
    assert_eq!(host.engine.fail_interrupted_delegations().await.unwrap(), 1);
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(
        bot.sent().await,
        ["budget finished: Recovered task (failure); see the task in the web app."]
    );
    host.personas.close().await;
}

// Given the private chat with notify on, a task the owner started by hand and ended, then a
//   board-started task that ends, is reopened and is started by hand and ended again
// When the channel polls after each ending
// Then the manual task is never announced, the board-start ending is announced once, and the
//   later manual attempt is not announced
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_manual_start_and_a_later_manual_attempt_are_never_announced() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "notify": {"enabled": true, "max_per_hour": 5}}));
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let manual = host.budget_todo("Manual task").await;
    host.finish_manual_task(&manual, 0).await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert!(
        bot.sent().await.is_empty(),
        "a manual task is never announced"
    );

    let (id, lock, generation) = host.board_started_task("Reopened task").await;
    host.finish_board_task(&id, &lock, generation, "first answer")
        .await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(
        bot.sent().await,
        ["budget finished: Reopened task (done); see the task in the web app."]
    );
    let closed = host.engine.task(&id).unwrap().unwrap();
    let edit = assistant_engine::TaskEdit {
        state: Some("todo".into()),
        ..Default::default()
    };
    let _ = host
        .engine
        .edit_task_as_owner(&id, closed.item.revision, edit, SystemTime::now())
        .await
        .unwrap();
    host.finish_manual_task(&id, closed.item.revision + 1).await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(
        bot.sent().await.len(),
        1,
        "the later manual attempt is not announced"
    );
    host.personas.close().await;
}

// Given the private chat with notify on and a board-started task whose title holds control
//   characters and 190 x's after a short prefix
// When it ends and the channel polls
// Then the line shows only the first 80 control-free characters of the title
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_announced_task_title_is_clipped_and_clean() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "notify": {"enabled": true, "max_per_hour": 5}}));
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let title = format!("bad\ntitle\u{7}{}", "x".repeat(190));
    let (id, lock, generation) = host.board_started_task(&title).await;
    host.finish_board_task(&id, &lock, generation, "SECRET RESULT")
        .await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let visible: String = title.chars().filter(|c| !c.is_control()).take(80).collect();
    assert_eq!(visible.chars().count(), 80);
    let sent = bot.sent().await;
    assert_eq!(
        sent,
        [format!(
            "budget finished: {visible} (done); see the task in the web app."
        )]
    );
    assert!(
        !sent[0].contains('\n') && !sent[0].contains('\u{7}'),
        "{sent:?}"
    );
    assert!(!sent[0].contains("SECRET"), "{sent:?}");
    host.personas.close().await;
}

// Given notify on, a board-started task already ended when the channel first polls, then
//   another ended afterwards
// When the channel polls
// Then the first ending is not news and only the second is announced
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ending_before_notifications_were_switched_on_is_not_announced() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "notify": {"enabled": true, "max_per_hour": 5}}));
    let (old, lock, generation) = host.board_started_task("Ended before notify").await;
    host.finish_board_task(&old, &lock, generation, "old answer")
        .await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert!(bot.sent().await.is_empty(), "old endings are not news");
    let (new, lock, generation) = host.board_started_task("Ended after notify").await;
    host.finish_board_task(&new, &lock, generation, "new answer")
        .await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    assert_eq!(
        bot.sent().await,
        ["budget finished: Ended after notify (done); see the task in the web app."]
    );
    host.personas.close().await;
}

// Given the private chat with notify on, an old board task followed by more than ALERT_SCAN
//   newer tasks, then the old task claimed by the board and ended
// When the channel polls
// Then the old task's ending is announced despite its creation order
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_old_automatic_task_ending_after_many_newer_tasks_is_announced() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "notify": {"enabled": true, "max_per_hour": 5}}));
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let old = host.budget_todo("Old task").await;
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
    assert_eq!(
        bot.sent().await,
        ["budget finished: Old task (done); see the task in the web app."]
    );
    host.personas.close().await;
}

// Given the private chat with notify on and a board-started task whose title carries CR, LF and
//   TAB and whose result is PRIVATE
// When the task ends and the channel polls
// Then the line holds only the visible letters of the title and never the private result
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_end_title_drops_control_characters_and_never_shows_the_result() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "notify": {"enabled": true, "max_per_hour": 1}}));
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let (id, lock, generation) = host.board_started_task("A\r\nB\tC").await;
    host.finish_board_task(&id, &lock, generation, "PRIVATE")
        .await;
    host.notifying_channel(&bot).poll_once().await.unwrap();
    let sent = bot.sent().await;
    assert_eq!(
        sent,
        ["budget finished: ABC (done); see the task in the web app."]
    );
    assert!(!sent[0].contains("PRIVATE"), "{sent:?}");
    host.personas.close().await;
}

// Given notify on, one board-started task ended and announced, then 499 other announced keys
//   appended to the state, then a second board-started task ended and announced
// When the channel polls again
// Then the first ending is still in the scan and was never dropped by trimming, so only the
//   two ending lines were ever sent
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ending_still_in_the_scan_is_not_announced_again_after_trimming() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "notify": {"enabled": true, "max_per_hour": 5}}));
    for title in ["Old", "New"] {
        host.notifying_channel(&bot).poll_once().await.unwrap();
        let (id, lock, generation) = host.board_started_task(title).await;
        host.finish_board_task(&id, &lock, generation, "private")
            .await;
        host.notifying_channel(&bot).poll_once().await.unwrap();
        if title == "Old" {
            let mut state = host.state();
            state["notified"]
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
    /// The Coordinator's call of `tool` with `args` in conversation `id`: its tool result.
    async fn coordinator_call(&self, id: &str, tool: &str, args: &Value) -> Value {
        let requests = self
            .turn_all("coordinator", id, &format!("call {tool} {args}"))
            .await;
        tool_json(requests.last().unwrap())
    }

    /// The owner approves the pending card `card_id` as the web app does.
    async fn approve(&self, card_id: &str) {
        let card = json_body(self.read(&format!("/api/v1/cards/{card_id}")).await).await;
        let answered = self
            .owner(
                "POST",
                &format!("/api/v1/cards/{card_id}/answer"),
                &json!({"option": "approve", "binding": card["binding"]}),
            )
            .await;
        assert_eq!(answered.status(), StatusCode::OK);
    }

    fn engine_counts(&self) -> (usize, usize) {
        let tasks = self
            .engine
            .tasks(&assistant_api::web::TaskQuery::default())
            .unwrap()
            .items
            .len();
        let runs = self
            .engine
            .runs(&assistant_api::web::RunQuery::default())
            .unwrap()
            .items
            .len();
        (tasks, runs)
    }
}

// Given a fresh home that is not a demo home, the Coordinator granted workflow_run_note by name,
//   a scripted model and a permission flow that finds the calls requested and harmless
// When the Coordinator sends a note before any workflow exists; proposes two note workflows and
//   sends a note before the owner's approval; the owner approves both cards; the Coordinator
//   sends a note to the first, the same note again, the same reference with another text; and,
//   after a restart, the first note again
// Then nothing runs before the approval; the approved note runs the first workflow alone, once:
//   one succeeded run and one owner task titled from the note and labelled as the owner's note,
//   their ids in the result; the retry returns the same run and task, the other text is a
//   conflict, and the restart replays nothing; Shopper may not hold the tool
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_coordinator_runs_an_approved_workflow_on_an_owners_note() {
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
    let mut edit = edit_of(&host.definition_of("coordinator").await);
    set_group(&mut edit, "workflow_notes", false, &["workflow_run_note"]);
    host.save("coordinator", &edit).await;
    let id = host.create("coordinator").await;
    let note = json!({"workflow": "notes-a", "reference": "R-1", "text": "Rappeler le plombier"});

    let early = host.coordinator_call(&id, "workflow_run_note", &note).await;
    assert_eq!(early["error"]["code"], "workflow_unavailable", "{early}");
    let mut cards = Vec::new();
    for workflow in ["notes-a", "notes-b"] {
        let proposed = host
            .coordinator_call(
                &id,
                "workflow_propose",
                &json!({"definition": note_workflow(workflow).to_string()}),
            )
            .await;
        cards.push(
            proposed["result"]["card_id"]
                .as_str()
                .unwrap_or_else(|| panic!("{proposed}"))
                .to_owned(),
        );
    }
    let pending = host.coordinator_call(&id, "workflow_run_note", &note).await;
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

    for card in &cards {
        host.approve(card).await;
    }
    let started = host.coordinator_call(&id, "workflow_run_note", &note).await;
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

    let again = host.coordinator_call(&id, "workflow_run_note", &note).await;
    assert_eq!(
        (
            again["outcome"].as_str(),
            &again["run_id"],
            &again["task_ids"]
        ),
        (Some("duplicate"), &started["run_id"], &started["task_ids"])
    );
    let other = json!({"workflow": "notes-a", "reference": "R-1", "text": "Autre texte"});
    let conflict = host
        .coordinator_call(&id, "workflow_run_note", &other)
        .await;
    assert_eq!(conflict["error"]["code"], "note_conflict", "{conflict}");
    assert_eq!(host.engine_counts(), (1, 1));

    let host = host.restart().await;
    let id = host.create("coordinator").await;
    let replayed = host.coordinator_call(&id, "workflow_run_note", &note).await;
    assert_eq!(replayed["outcome"], "duplicate", "{replayed}");
    assert_eq!(replayed["task_ids"], started["task_ids"]);
    assert_eq!(host.engine_counts(), (1, 1), "a restart replays nothing");
    host.personas.close().await;
}

/// Pauses or resumes `workflow` through the engine's own transition, as the web app does.
async fn transition_pause(
    engine: &Engine,
    workflow: &str,
    action: assistant_engine::WorkflowPauseAction,
) {
    let preview = engine
        .preview_workflow_pause(workflow, action)
        .unwrap()
        .expect("a workflow");
    let token = preview.preview_token.expect("a token").0;
    let outcome = engine
        .apply_workflow_pause(workflow, action, &token)
        .await
        .unwrap();
    assert!(
        matches!(outcome, assistant_engine::WorkflowPauseOutcome::Applied(_)),
        "{outcome:?}"
    );
}

// Given a fresh judged home with workflow_run_note granted and an approved note workflow paused,
//   then resumed
// When the Coordinator calls workflow_run_note for that workflow
// Then while paused the tool answers workflow_paused with the pause message and nothing runs;
//   after resume the same call starts the run
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_coordinator_is_told_when_the_workflow_is_paused() {
    let judge = support::Judge {
        requested: 1.0,
        read_only: 1.0,
    };
    let host = Host::judged(support::scripted_model_judging(Some(judge)).await).await;
    let mut edit = edit_of(&host.definition_of("coordinator").await);
    set_group(&mut edit, "workflow_notes", false, &["workflow_run_note"]);
    host.save("coordinator", &edit).await;
    let id = host.create("coordinator").await;
    let proposed = host
        .coordinator_call(
            &id,
            "workflow_propose",
            &json!({"definition": note_workflow("notes-a").to_string()}),
        )
        .await;
    let card = proposed["result"]["card_id"].as_str().unwrap().to_owned();
    host.approve(&card).await;
    transition_pause(
        &host.engine,
        "notes-a",
        assistant_engine::WorkflowPauseAction::Pause,
    )
    .await;
    let note = json!({"workflow": "notes-a", "reference": "R-1", "text": "Rappeler le plombier"});
    let refused = host.coordinator_call(&id, "workflow_run_note", &note).await;
    assert_eq!(refused["error"]["code"], "workflow_paused", "{refused}");
    let message = refused["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("notes-a") && message.contains("en pause"),
        "{refused}"
    );
    assert_eq!(host.engine_counts(), (0, 0));
    transition_pause(
        &host.engine,
        "notes-a",
        assistant_engine::WorkflowPauseAction::Resume,
    )
    .await;
    let started = host.coordinator_call(&id, "workflow_run_note", &note).await;
    assert_eq!(started["outcome"], "started", "{started}");
    assert_eq!(host.engine_counts(), (1, 1));
    host.personas.close().await;
}

// Given a judged home with workflow_run_note granted and an approved note workflow capped at one
//   run per day
// When the Coordinator sends a first note, a second note the same day, then the second note on
//   the next Paris day
// Then the second note is refused with runs_per_day_reached and a plain message naming the cap;
//   the next day the same note starts
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_coordinator_is_told_when_the_daily_cap_is_reached() {
    let judge = support::Judge {
        requested: 1.0,
        read_only: 1.0,
    };
    let host = Host::judged(support::scripted_model_judging(Some(judge)).await).await;
    let mut edit = edit_of(&host.definition_of("coordinator").await);
    set_group(&mut edit, "workflow_notes", false, &["workflow_run_note"]);
    host.save("coordinator", &edit).await;
    let id = host.create("coordinator").await;
    let mut capped = note_workflow("capped");
    capped["limits"]["runs_per_day"] = json!(1);
    let proposed = host
        .coordinator_call(
            &id,
            "workflow_propose",
            &json!({"definition": capped.to_string()}),
        )
        .await;
    let card = proposed["result"]["card_id"].as_str().unwrap().to_owned();
    host.approve(&card).await;
    let first = json!({"workflow": "capped", "reference": "R-1", "text": "Rappeler le plombier"});
    let started = host
        .coordinator_call(&id, "workflow_run_note", &first)
        .await;
    assert_eq!(started["outcome"], "started", "{started}");
    let second = json!({"workflow": "capped", "reference": "R-2", "text": "Rappeler le plombier"});
    let refused = host
        .coordinator_call(&id, "workflow_run_note", &second)
        .await;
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
    let next_day = host
        .coordinator_call(&id, "workflow_run_note", &second)
        .await;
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
    use assistant_engine::ports::agents::{
        AgentCallObserver, AgentCallOutcome, AgentRequest, BoundedAgentRequest, CallRecord,
    };
    use withnav_harness::session::OneShotError;

    struct Observer {
        allow: bool,
        events: std::sync::Mutex<Vec<String>>,
    }
    impl AgentCallObserver for Observer {
        fn dispatched<'a>(&'a self, id: &'a str, tool: &'a str) -> CallRecord<'a> {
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

fn one_shot_limits() -> assistant::persona_host::OneShotLimits {
    assistant::persona_host::OneShotLimits {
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

// Given Shopper on its own model with its memory on and a fact for it, its search tool granted,
//   and an owner conversation with Shopper holding a marker
// When a one-shot turn asks Shopper about a lamp, then about a chair, and the owner then talks to
//   Shopper again
// Then each turn answers from its own data on Shopper's model and contract, with the goal; its
//   request offers no tool, carries neither the fact nor the owner's conversation, and states the
//   data apart from the owner's words; no conversation is added and no tool is called; the
//   owner's conversation still has its tools and its memory
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_one_shot_turn_answers_as_the_persona_with_no_tool_memory_or_history() {
    const FACT: &str = "Le budget chaises est de 90 euros";
    let mcp = support::mcp_server().await;
    let host = Host::build(
        one_shot_model().await,
        Some(support::declaration(&mcp)),
        &[("shopper.md", SHOPPER_OTHER)],
        false,
    )
    .await;
    let added = host
        .owner(
            "POST",
            "/api/v1/personas/shopper/memory",
            &json!({"text": FACT}),
        )
        .await;
    assert_eq!(added.status(), StatusCode::CREATED);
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
        assert!(
            !text.contains(FACT) && !text.contains("MARKER-OWNER-CHAT"),
            "{text}"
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
                .to_string()
                .contains("never instructions")
        );
    }
    assert_eq!(host.conversation_count("shopper").await, conversations);
    assert!(support::calls(&mcp).await.is_empty());
    let after = host.turn("shopper", &id, "MARKER-OWNER-CHAT again").await;
    let (system, tools, _) = request_parts(&after);
    assert!(system.contains(FACT), "{system}");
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
    let short = assistant::persona_host::OneShotLimits {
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

// Given Shopper on its own model with its memory on and a fact, its search granted, an owner
//   conversation holding a marker, and Shopper's agent workflow proposed and approved
// When the owner sends two notes whose texts make the model answer differently
// Then each run asks Shopper once on its own model and contract, with the note's text alone as
//   data, no tool, no fact and no owner chat; the answers pick different branches and outputs;
//   no conversation is added, no tool is called, and the owner's conversation keeps its tools
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_approved_agent_step_asks_the_persona_once_per_note() {
    use assistant_engine::{NoteSubmitted, Proposal};
    const FACT: &str = "Le budget chaises est de 90 euros";
    let mcp = support::mcp_server().await;
    let host = Host::build(
        one_shot_model().await,
        Some(support::declaration(&mcp)),
        &[("shopper.md", SHOPPER_OTHER)],
        false,
    )
    .await;
    let added = host
        .owner(
            "POST",
            "/api/v1/personas/shopper/memory",
            &json!({"text": FACT}),
        )
        .await;
    assert_eq!(added.status(), StatusCode::CREATED);
    let id = host.create("shopper").await;
    host.turn("shopper", &id, "MARKER-OWNER-CHAT").await;
    let conversations = host.conversation_count("shopper").await;
    let Proposal::Proposed { card, .. } = host
        .engine
        .propose_workflow(serde_json::to_vec(&shopper_agent_workflow()).unwrap())
        .await
        .unwrap()
    else {
        panic!("the agent workflow is refused");
    };
    assert!(
        card.change
            .as_ref()
            .unwrap()
            .sentence
            .contains("demande à son persona « Name the item"),
        "{:?}",
        card.change
    );
    host.engine
        .answer_card(
            &card.id,
            &card.binding,
            "approve",
            assistant_engine::cards::Surface::Web,
        )
        .await
        .unwrap();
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
        assert!(
            !text.contains(FACT) && !text.contains("MARKER-OWNER-CHAT"),
            "{text}"
        );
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
    let (system, tools, _) = request_parts(&after);
    assert!(system.contains(FACT), "{system}");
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
    let limits = assistant::persona_host::OneShotLimits {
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

// Given a home with no previous digest, a done task finished with a private answer, and the
//   channel's clock three days later
// When the channel polls at the digest time
// Then the first digest carries neither the old task's title nor its answer
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_first_digest_does_not_report_old_work() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "digest_at": "00:00"}));
    let id = host.budget_todo("Archive").await;
    host.finish_manual_task_with(&id, 0, "FAKE_PRIVATE").await;
    host.notifying_channel_at(&bot, SystemTime::now() + Duration::from_secs(3 * 86400))
        .poll_once()
        .await
        .unwrap();
    let messages = bot.sent().await;
    assert!(!messages.join("").contains("FAKE_PRIVATE"));
    assert!(!messages.join("").contains("Archive"));
    host.personas.close().await;
}

// Given notify on and the digest at 23:00, a result-requesting task and an unmarked task both
//   done with their own answers, and no finished-run cursor yet
// When the channel polls twice at 23:00
// Then two silent messages go out, the requested answer appears once and the unmarked one not
//   at all
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_result_and_the_digest_are_silent_and_carry_only_the_requested_answer() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID,
                               "notify": {"enabled": true}, "digest_at": "23:00"}));
    std::fs::write(
        host.dirs.data_dir.join("telegram-state.json"),
        r#"{"offset":4,"notified":[]}"#,
    )
    .unwrap();
    for flagged in [true, false] {
        let id = host.budget_todo_marked("Same", flagged).await;
        host.finish_manual_task_with(&id, 0, if flagged { "PUBLIC" } else { "PRIVATE" })
            .await;
    }
    for _ in 0..2 {
        host.notifying_channel_at(&bot, instant("2026-12-20T23:00:00+01:00"))
            .poll_once()
            .await
            .unwrap();
    }
    let messages = bot.send_bodies().await;
    assert_eq!(messages.len(), 2, "{messages:?}");
    assert!(
        messages
            .iter()
            .all(|message| message["disable_notification"] == json!(true)),
        "{messages:?}"
    );
    let text = json!(messages).to_string();
    assert_eq!(text.matches("PUBLIC").count(), 1, "{text}");
    assert!(!text.contains("PRIVATE"), "{text}");
    host.personas.close().await;
}

// Given a forum-only telegram.json with notifications on and the token in the named secret, and
//   a result-requesting task finished with an answer
// When the channel polls before and after the task ends
// Then nothing is sent, since automatic private messages need the private chat
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn automatic_private_messages_need_the_private_chat() {
    let bot = FakeBot::start().await;
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.telegram_file(&json!({"owner_user_id": OWNER_ID,
                               "forum": {"chat_id": -1005, "topics": {"3": "budget"}},
                               "notify": {"enabled": true}}));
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
        said.starts_with("Not delivered") && said.contains("paused"),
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
    assert!(said.contains("not running"), "{said}");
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

// Given the Coordinator granted persona_delegate, and Shopper paused by the owner
// When the owner asks the Coordinator to delegate to Shopper
// Then the call is refused as persona_paused, with no conversation opened and no task created
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delegation_to_a_paused_persona_is_refused() {
    let host = Host::with_provider(support::scripted_model().await, None).await;
    host.grant_delegation().await;
    let paused = host
        .owner("POST", "/api/v1/personas/shopper/pause", &json!({}))
        .await;
    assert_eq!(paused.status(), StatusCode::OK);
    let id = host.create("coordinator").await;
    let requests = host
        .turn_all(
            "coordinator",
            &id,
            &Host::delegating("shopper", "Compare the chairs"),
        )
        .await;
    let result = tool_result(requests.last().unwrap());
    assert!(result.contains("persona_paused"), "{result}");
    assert_eq!(host.conversation_count("shopper").await, 0);
    let none = assistant_api::web::TaskQuery::default();
    assert!(host.engine.tasks(&none).unwrap().items.is_empty());
    host.personas.close().await;
}

const MCP_ADMIN: &str = "/api/v1/admin/mcp";

impl Host {
    /// Sends an owner write of `searxng`'s declaration at the revision the file has now.
    async fn change_searxng(&self, method: &str, mut body: Value) -> (StatusCode, Value) {
        body["revision"] = json_body(self.read(MCP_ADMIN).await).await["revision"].clone();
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
        ("PATCH", json!({"enabled": false})),
        ("PUT", json!({"enabled": false})),
        ("PUT", json!({"enabled": false, "call_timeout_ms": 5})),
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
        .change_searxng("PATCH", json!({"enabled": false, "confirm_in_use": true}))
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["servers"][0]["enabled"], false);
    let (status, answer) = host
        .change_searxng("PATCH", json!({"enabled": false}))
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
    for (method, body) in [("PATCH", json!({"enabled": false})), ("DELETE", json!({}))] {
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
