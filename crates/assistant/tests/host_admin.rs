//! Administration through the real host: a temporary home, the real files, the real credential
//! store, and a scripted provider. The routes are exercised as a browser reaches them.
//!
//! Nothing here reads the machine's own configuration: every directory is temporary and the
//! provider is a local fake, so a key written by a test never leaves it.

use std::collections::BTreeMap;
use std::path::Path;

use assistant::AssistantDirs;
use assistant::admin::HostAdmin;
use assistant::pairing::PairingStore;
use assistant::personas::Roster;
use assistant::web::{HostConfig, HostState, router};
use assistant_engine::AdminKeyOutcome;
use assistant_engine::cards::Surface;
use assistant_engine::ports::models::{
    CompleteRequest, DecideRequest, Decision, ModelCall, ModelError, ModelFuture, Models, Usage,
};
use assistant_engine::{Engine, Proposal, WorkflowCall};
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use axum::response::Response;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;
use wiremock::matchers::{method, path};

fn now_ms() -> i64 {
    i64::try_from(time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000).unwrap()
}
use wiremock::{Mock, MockServer, ResponseTemplate};

#[path = "support/clock.rs"]
mod clock;
use clock::HandClock;

#[path = "support/vault.rs"]
mod vault_support;

const TOKEN: &str = "0123456789abcdef0123456789abcdef";
const ORIGIN: &str = "http://127.0.0.1:8711";

struct Home {
    root: tempfile::TempDir,
    key_dir: tempfile::TempDir,
    app: axum::Router,
    engine: Engine,
    /// The engine's clock, which a test moves to pass a one-shot workflow's instant.
    clock: std::sync::Arc<HandClock>,
}

impl Home {
    /// A home whose files already name one connection, and whose engine has adopted them.
    async fn new(api: &str) -> Self {
        Self::build(api, false).await
    }

    /// [`Home::new`] with a second decision model, `local/decide-other`, to replace the first by.
    async fn deciding(api: &str) -> Self {
        Self::build(api, true).await
    }

    async fn build(api: &str, second_decision_model: bool) -> Self {
        let root = tempfile::tempdir().unwrap();
        let key_dir = tempfile::tempdir().unwrap();
        let dirs = AssistantDirs::under(root.path()).unwrap();
        dirs.create().unwrap();
        vault_support::install_key(&dirs.config_dir, &key_dir.path().join("vault.key"), 0x31);
        let mut models = json!({
            "providers": {"local": {"base_url": api, "api_key_env": "ADMIN_TEST_KEY"}},
            "models": {
                "local/probe": {"provider": "local", "model": "probe", "api": "chat",
                                "supports_tools": true, "context_window": 32000,
                                "max_output_tokens": 4000},
                "local/replacement": {"provider": "local", "model": "replacement", "api": "chat"},
                "local/openrouter/typesafe/jev-1.14": {
                    "provider": "local", "model": "openrouter/typesafe/jev-1.14", "api": "systemone"
                }
            }
        });
        if second_decision_model {
            models["models"]["local/decide-other"] =
                json!({"provider": "local", "model": "decide-other", "api": "systemone"});
        }
        std::fs::write(
            dirs.models_path(),
            serde_json::to_vec_pretty(&models).unwrap(),
        )
        .unwrap();
        std::fs::write(
            dirs.config_dir.join("config.json"),
            serde_json::to_vec_pretty(&json!({
                "agents": {"assistant": {"model": "local/probe"}},
                "tui": {"theme": "dark"}
            }))
            .unwrap(),
        )
        .unwrap();
        let clock = std::sync::Arc::new(HandClock::new(std::time::SystemTime::now()));
        let engine = Engine::open_with_clock(dirs.engine_db(), clock.clone()).unwrap();
        engine.set_personas(["coordinator", "budget"]);
        if second_decision_model {
            engine.set_models(std::sync::Arc::new(Decisions));
        }
        engine.set_admin_environment(std::sync::Arc::new(HostAdmin::new(
            dirs.config_dir.clone(),
            dirs.models_path(),
            dirs.personas_dir.clone(),
            Roster::load(&dirs.personas_dir).unwrap(),
            BTreeMap::new(),
        )));
        let outcome = engine.import_admin_documents().await.unwrap();
        eprintln!("import outcome: {outcome:?}");
        let config = HostConfig {
            listen: "127.0.0.1:8711".parse().unwrap(),
            public_origin: None,
        };
        let state = HostState::new(engine.clone(), dirs.browser_db(), TOKEN.into(), &config)
            .unwrap()
            .with_config_dir(dirs.config_dir.clone());
        Self {
            root,
            key_dir,
            app: router(state),
            engine,
            clock,
        }
    }

    fn dirs(&self) -> AssistantDirs {
        AssistantDirs::under(self.root.path()).unwrap()
    }

    fn key_path(&self) -> std::path::PathBuf {
        self.key_dir.path().join("vault.key")
    }

    async fn cookie(&self) -> String {
        let mut store = PairingStore::open(&self.dirs().browser_db()).unwrap();
        let code = store.mint_code(now_ms()).unwrap();
        let response = self
            .app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/pair/exchange")
                    .header(header::ORIGIN, ORIGIN)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(json!({"code": code}).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        response.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split_once("; ")
            .unwrap()
            .0
            .to_owned()
    }

    async fn owner(&self, cookie: &str, method: &str, path: &str, body: Option<Value>) -> Response {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::ORIGIN, ORIGIN)
            .header(header::COOKIE, cookie)
            .header("x-assistant-request", "1");
        if body.is_some() {
            request = request.header(header::CONTENT_TYPE, "application/json");
        }
        self.app
            .clone()
            .oneshot(
                request
                    .body(body.map_or_else(Body::empty, |value| Body::from(value.to_string())))
                    .unwrap(),
            )
            .await
            .unwrap()
    }

    async fn read(&self, cookie: &str, path: &str) -> Response {
        self.app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri(path)
                    .header(header::COOKIE, cookie)
                    .header("x-assistant-request", "1")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
    }

    async fn bearer(&self, method: &str, path: &str, body: Option<Value>) -> Response {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"));
        if body.is_some() {
            request = request.header(header::CONTENT_TYPE, "application/json");
        }
        self.app
            .clone()
            .oneshot(
                request
                    .body(body.map_or_else(Body::empty, |value| Body::from(value.to_string())))
                    .unwrap(),
            )
            .await
            .unwrap()
    }
}

async fn body(response: Response) -> Value {
    serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap()
}

#[tokio::test]
async fn only_the_owner_can_read_provider_presets() {
    let home = Home::new("http://127.0.0.1:9/v1").await;
    let path = "/api/v1/admin/presets";
    assert_eq!(
        home.bearer("GET", path, None).await.status(),
        StatusCode::FORBIDDEN
    );
    let response = home.read(&home.cookie().await, path).await;
    assert_eq!(response.status(), StatusCode::OK);
    let presets = body(response).await;
    assert_eq!(presets.as_array().unwrap().len(), 12);
    assert!(
        presets
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["id"] == "omniroute" && entry["proxy"] == true)
    );
    let by_id = |id: &str| {
        presets
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["id"] == id)
            .unwrap()
    };
    assert_eq!(by_id("omniroute")["catalog_format"], json!("omniroute"));
    assert_eq!(by_id("litellm")["proxy"], json!(true));
    assert_eq!(by_id("openrouter")["proxy"], json!(false));
    assert!(
        by_id("openai").get("catalog_format").is_none(),
        "only a preset the runtime can read a format for states one"
    );
}

// Given an imported home whose connection is flagged as a proxy
// When the owner asks for a capability suggestion, a bearer client asks, and the alias is unknown
// Then the proxy alias is refused with 422 `proxy_alias` before any lookup, the bearer client is
//   refused, and an unknown alias is a plain 404
#[tokio::test]
async fn a_proxy_alias_is_never_looked_up_and_only_the_owner_may_ask() {
    let home = Home::new("http://127.0.0.1:9/v1").await;
    let cookie = home.cookie().await;
    let state = body(home.read(&cookie, "/api/v1/admin").await).await;
    let mut document = catalogue("http://127.0.0.1:9/v1");
    document["providers"]["local"]["proxy"] = json!(true);
    let written = home
        .owner(
            &cookie,
            "POST",
            "/api/v1/admin/catalogue",
            Some(json!({"revision": state["revision"], "catalogue": document})),
        )
        .await;
    assert_eq!(written.status(), StatusCode::OK);
    let state = body(home.read(&cookie, "/api/v1/admin").await).await;
    assert_eq!(state["providers"][0]["proxy"], json!(true));
    let runtime: Value =
        serde_json::from_slice(&std::fs::read(home.dirs().models_path()).unwrap()).unwrap();
    assert!(
        runtime["providers"]["local"].get("proxy").is_none(),
        "the proxy flag never reaches the runtime's file"
    );

    let path = "/api/v1/admin/models/local%2Fprobe/capability-suggestion";
    let refused = home.owner(&cookie, "POST", path, None).await;
    assert_eq!(refused.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body(refused).await["code"], json!("proxy_alias"));
    assert_eq!(
        home.bearer("POST", path, None).await.status(),
        StatusCode::FORBIDDEN
    );
    let unknown = home
        .owner(
            &cookie,
            "POST",
            "/api/v1/admin/models/local%2Fabsent/capability-suggestion",
            None,
        )
        .await;
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
    assert_eq!(body(unknown).await["code"], json!("not_found"));
}

fn catalogue(base_url: &str) -> Value {
    json!({
        "version": 1,
        "providers": {
            "local": {
                "base_url": base_url,
                "api_key_env": "ADMIN_TEST_KEY",
                "label": "Le serveur du poste"
            }
        },
        "models": [
            {"provider": "local", "model": "probe", "api": "chat", "supports_tools": true,
             "context_window": 32000, "max_output_tokens": 4000},
            {"provider": "local", "model": "openrouter/typesafe/jev-1.14", "api": "systemone"}
        ]
    })
}

fn assignments() -> Value {
    json!({
        "version": 1,
        "default_agent": "assistant",
        "agents": {"assistant": {"model": "local/probe"}},
        "layers": {"instinct": {"model": "local/openrouter/typesafe/jev-1.14"}}
    })
}

// Given a home whose files already name one connection
// When the screen reads its administration state
// Then the imported document is there, the files are in sync, and no key is reported as present
#[tokio::test]
async fn the_imported_home_reads_back_through_the_route() {
    let home = Home::new("http://127.0.0.1:9/v1").await;
    let cookie = home.cookie().await;
    let state = body(home.read(&cookie, "/api/v1/admin").await).await;
    assert_eq!(state["providers"][0]["id"], json!("local"));
    assert_eq!(state["providers"][0]["credential"], json!("missing"));
    assert_eq!(
        state["models"]
            .as_array()
            .unwrap()
            .iter()
            .map(|model| model["alias"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [
            "local/openrouter/typesafe/jev-1.14",
            "local/probe",
            "local/replacement"
        ],
        "the catalogue lists its aliases in key order"
    );
    assert_eq!(state["files_in_sync"], json!(true));
    assert_eq!(state["agents"][0]["model"], json!("local/probe"));
    assert!(state["revision"].as_u64().unwrap() >= 1);
}

// Given an imported home
// When the owner writes a new catalogue at the revision read
// Then the runtime's own file holds the materialised catalogue, the other client's key of
//   `config.json` is kept, and the labels stay out of it
#[tokio::test]
async fn a_write_materialises_the_runtimes_files_and_keeps_other_keys() {
    let home = Home::new("http://127.0.0.1:9/v1").await;
    let cookie = home.cookie().await;
    let state = body(home.read(&cookie, "/api/v1/admin").await).await;
    let revision = state["revision"].as_u64().unwrap();
    let response = home
        .owner(
            &cookie,
            "POST",
            "/api/v1/admin/catalogue",
            Some(json!({"revision": revision, "catalogue": catalogue("http://127.0.0.1:9/v1")})),
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let written: Value =
        serde_json::from_slice(&std::fs::read(home.dirs().models_path()).unwrap()).unwrap();
    assert_eq!(
        written["providers"]["local"]["base_url"],
        json!("http://127.0.0.1:9/v1")
    );
    assert!(
        written["providers"]["local"]["label"].is_null(),
        "a display label never reaches the runtime"
    );
    assert_eq!(
        written["models"]["local/probe"]["supports_tools"],
        json!(true)
    );
    assert_eq!(
        written["models"]["local/openrouter/typesafe/jev-1.14"]["api"],
        json!("systemone")
    );
    let settings: Value =
        serde_json::from_slice(&std::fs::read(home.dirs().config_dir.join("config.json")).unwrap())
            .unwrap();
    assert_eq!(
        settings["tui"]["theme"],
        json!("dark"),
        "another client's key is kept"
    );
}

// Given an imported home
// When the owner writes assignments, then a stale catalogue at the old revision
// Then the assignments are saved and the stale write is refused with 409 and changes nothing
#[tokio::test]
async fn a_stale_write_is_a_conflict() {
    let home = Home::new("http://127.0.0.1:9/v1").await;
    let cookie = home.cookie().await;
    let revision = body(home.read(&cookie, "/api/v1/admin").await).await["revision"]
        .as_u64()
        .unwrap();
    let applied = home
        .owner(
            &cookie,
            "POST",
            "/api/v1/admin/assignments",
            Some(json!({"revision": revision, "assignments": assignments()})),
        )
        .await;
    assert_eq!(applied.status(), StatusCode::OK);
    let stale = home
        .owner(
            &cookie,
            "POST",
            "/api/v1/admin/catalogue",
            Some(json!({"revision": revision, "catalogue": catalogue("http://127.0.0.1:9/v1")})),
        )
        .await;
    assert_eq!(stale.status(), StatusCode::CONFLICT);
    assert_eq!(body(stale).await["code"], json!("settings_changed"));
}

// Given an imported home
// When a role is assigned a model the catalogue does not hold, or the decision layer is given a
//   chat model
// Then the write is 422 with the diagnostic at its pointer
#[tokio::test]
async fn an_invalid_assignment_is_unprocessable() {
    let home = Home::new("http://127.0.0.1:9/v1").await;
    let cookie = home.cookie().await;
    let revision = body(home.read(&cookie, "/api/v1/admin").await).await["revision"]
        .as_u64()
        .unwrap();
    let response = home
        .owner(
            &cookie,
            "POST",
            "/api/v1/admin/assignments",
            Some(json!({
                "revision": revision,
                "assignments": {"agents": {"assistant": {"model": "local/absent"}}}
            })),
        )
        .await;
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let problem = body(response).await;
    assert_eq!(problem["code"], json!("invalid"));
    assert!(
        problem["errors"]
            .as_array()
            .unwrap()
            .iter()
            .any(|error| error["path"] == json!("/agents/assistant/model")),
        "{problem}"
    );
}

// Given an imported home whose connection announces two models
// When the owner tests it and discovers its models
// Then both report the announced ids, the test stores nothing, and the declared alias is marked
#[tokio::test]
async fn a_connection_is_tested_and_discovered_without_storing() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [
                {"id": "probe", "context_length": 32000, "supported_parameters": ["tools"],
                 "capabilities": {"effort_tiers": ["low", "high"]}},
                {"id": "openrouter/typesafe/jev-1.14", "context_length": 16000}
            ]
        })))
        .mount(&server)
        .await;
    let home = Home::new(&format!("{}/v1", server.uri())).await;
    let cookie = home.cookie().await;
    // The connection reads the key this home stores; the environment fallback it names is a name,
    // and a name alone is not proof that it is set.
    let stored = home
        .owner(
            &cookie,
            "POST",
            "/api/v1/admin/providers/local/key",
            Some(json!({"api_key": "sk-local-test"})),
        )
        .await;
    assert_eq!(stored.status(), StatusCode::OK);

    let discovered = home
        .read(&cookie, "/api/v1/admin/providers/local/models")
        .await;
    assert_eq!(discovered.status(), StatusCode::OK);
    let discovery = body(discovered).await;
    assert_eq!(discovery["models"][0]["id"], json!("probe"));
    assert_eq!(
        discovery["models"][0]["effort_tiers"],
        json!(["low", "high"])
    );
    assert!(
        discovery["models"]
            .as_array()
            .unwrap()
            .iter()
            .all(|model| model["declared"] == json!(true)),
        "both announced ids are already declared: {discovery}"
    );

    let tested = home
        .owner(&cookie, "POST", "/api/v1/admin/providers/local/test", None)
        .await;
    assert_eq!(tested.status(), StatusCode::OK);
    let report = body(tested).await;
    assert_eq!(report["ok"], json!(true));
    assert_eq!(report["models"], json!(2));
    let state = body(home.read(&cookie, "/api/v1/admin").await).await;
    assert_eq!(state["providers"][0]["credential"], json!("stored"));
}

// Given a saved connection that names no key variable, as the presets of local servers make it
// When the owner tests it and reads its models, no key being stored
// Then the server is reached without an Authorization header, and both answer
#[tokio::test]
async fn a_connection_that_needs_no_key_is_tested_without_one() {
    let presets: Vec<Value> =
        serde_json::to_value(withnav_harness::provider::config::PROVIDER_PRESETS)
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .filter(|preset| preset["api_key_env"].is_null())
            .cloned()
            .collect();
    let ids: Vec<&str> = presets.iter().map(|p| p["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["ollama", "llamacpp"]);
    // « maison » is what the custom form saves when its key is left empty.
    for preset in ids.into_iter().chain(["maison"]) {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "qwen"}]})),
            )
            .mount(&server)
            .await;
        let home = Home::new("http://127.0.0.1:1/v1").await;
        let cookie = home.cookie().await;
        let state = body(home.read(&cookie, "/api/v1/admin").await).await;
        let mut catalogue = catalogue("http://127.0.0.1:1/v1");
        catalogue["providers"][preset] = json!({"base_url": format!("{}/v1", server.uri())});
        let saved = home
            .owner(
                &cookie,
                "POST",
                "/api/v1/admin/catalogue",
                Some(json!({"revision": state["revision"], "catalogue": catalogue})),
            )
            .await;
        assert_eq!(saved.status(), StatusCode::OK, "{}", body(saved).await);

        let report = body(
            home.owner(
                &cookie,
                "POST",
                &format!("/api/v1/admin/providers/{preset}/test"),
                None,
            )
            .await,
        )
        .await;
        assert_eq!(report["ok"], json!(true), "{report}");
        let listed = home
            .read(&cookie, &format!("/api/v1/admin/providers/{preset}/models"))
            .await;
        assert_eq!(body(listed).await["models"][0]["id"], json!("qwen"));
        for request in server.received_requests().await.unwrap() {
            assert!(!request.headers.contains_key("authorization"));
        }
    }
    // A connection that names a variable still needs its key.
    let home = Home::new("http://127.0.0.1:1/v1").await;
    let cookie = home.cookie().await;
    let refused = home
        .owner(&cookie, "POST", "/api/v1/admin/providers/local/test", None)
        .await;
    assert_eq!(
        body(refused).await["error"],
        json!("no key is available for local: store one, or set the environment variable it names")
    );
}

// Given servers that refuse the key, know no such address, answer something else, or do not run
// When the owner tests the connection
// Then the answer carries a stable reason and the HTTP status, for the page to say in its words
#[tokio::test]
async fn a_failed_test_gives_its_reason_and_its_status() {
    let html = ResponseTemplate::new(200).set_body_string("<html>");
    let huge = ResponseTemplate::new(200).set_body_string("x".repeat(16_100_000));
    for (answer, reason, status) in [
        (Some(ResponseTemplate::new(401)), "status", Some(401)),
        (Some(ResponseTemplate::new(404)), "status", Some(404)),
        (Some(html), "not_a_list", None),
        // Said as « not a list », it sent the owner to check an address that was right.
        (Some(huge), "too_large", None),
        (None, "unreachable", None),
    ] {
        let server = MockServer::start().await;
        let base = if let Some(answer) = answer {
            Mock::given(method("GET"))
                .respond_with(answer)
                .mount(&server)
                .await;
            server.uri()
        } else {
            "http://127.0.0.1:1".to_owned()
        };
        let home = Home::new(&format!("{base}/v1")).await;
        let cookie = home.cookie().await;
        let test = "/api/v1/admin/providers/local/test";
        let report = body(home.owner(&cookie, "POST", test, None).await).await;
        assert_eq!(report["reason"], "no_key", "{report}");
        home.owner(
            &cookie,
            "POST",
            "/api/v1/admin/providers/local/key",
            Some(json!({"api_key": "sk-local-test"})),
        )
        .await;
        let report = body(home.owner(&cookie, "POST", test, None).await).await;
        assert_eq!(report["ok"], json!(false), "{report}");
        assert_eq!(report["reason"], reason, "{report}");
        assert_eq!(report["status"].as_u64(), status, "{report}");
    }
}

// Given providers that state the size of the context under different names, and one that does not
// When the owner reads their models
// Then each size is read, and one nobody states stays absent rather than guessed
#[tokio::test]
async fn the_context_size_is_read_under_every_name_servers_give_it() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [
            {"id": "openrouter", "context_length": 1000},
            {"id": "groq", "context_window": 2000},
            {"id": "mistral", "max_context_length": 3000},
            {"id": "vllm", "max_model_len": 4000},
            {"id": "anthropic", "max_input_tokens": 5000},
            {"id": "llamacpp", "meta": {"n_ctx": 6000, "n_ctx_train": 131072}},
            {"id": "older-llamacpp", "meta": {"n_ctx_train": 131072}},
            {"id": "openai", "owned_by": "openai"},
            {"id": "zero", "context_length": 0}
        ]})))
        .mount(&server)
        .await;
    let home = Home::new(&format!("{}/v1", server.uri())).await;
    let cookie = home.cookie().await;
    home.owner(
        &cookie,
        "POST",
        "/api/v1/admin/providers/local/key",
        Some(json!({"api_key": "sk-local-test"})),
    )
    .await;
    let discovery = body(
        home.read(&cookie, "/api/v1/admin/providers/local/models")
            .await,
    )
    .await;
    let size = |id: &str| {
        let models = discovery["models"].as_array().unwrap();
        let model = models.iter().find(|model| model["id"] == id).unwrap();
        model.get("context_window").and_then(Value::as_u64)
    };
    assert_eq!(size("openrouter"), Some(1000));
    assert_eq!(size("groq"), Some(2000));
    assert_eq!(size("mistral"), Some(3000));
    assert_eq!(size("vllm"), Some(4000));
    assert_eq!(size("anthropic"), Some(5000));
    assert_eq!(size("llamacpp"), Some(6000));
    for unknown in ["older-llamacpp", "openai", "zero"] {
        assert_eq!(size(unknown), None, "{unknown}");
    }
}

// Given an imported home
// When a key is stored, then cleared
// Then the state reports it, the body never holds it, the file is private, and clearing restores
//   the missing state
#[tokio::test]
async fn a_key_is_stored_privately_and_never_returned() {
    let home = Home::new("http://127.0.0.1:9/v1").await;
    let cookie = home.cookie().await;
    let stored = home
        .owner(
            &cookie,
            "POST",
            "/api/v1/admin/providers/local/key",
            Some(json!({"api_key": "sk-host-test"})),
        )
        .await;
    assert_eq!(stored.status(), StatusCode::OK);
    let answer = body(stored).await;
    assert_eq!(answer["credential"], json!("stored"));
    assert!(!answer.to_string().contains("sk-host-test"));
    let auth: Value =
        serde_json::from_slice(&std::fs::read(home.dirs().config_dir.join("auth.json")).unwrap())
            .unwrap();
    assert_eq!(auth["local"]["api_key"], json!("sk-host-test"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(home.dirs().config_dir.join("auth.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "a stored key is readable by its owner alone");
    }
    let cleared = home
        .owner(
            &cookie,
            "POST",
            "/api/v1/admin/providers/local/key/clear",
            None,
        )
        .await;
    assert_eq!(cleared.status(), StatusCode::NO_CONTENT);
    let state = body(home.read(&cookie, "/api/v1/admin").await).await;
    assert_eq!(state["providers"][0]["credential"], json!("missing"));
    assert!(!state.to_string().contains("sk-host-test"));
}

// Given a stored key
// When a form takes back the key it typed while another one is stored, then the one that is
// Then the first is refused and changes nothing, and the second clears it
#[tokio::test]
async fn a_key_is_taken_back_only_while_it_is_the_one_stored() {
    let home = Home::new("http://127.0.0.1:1/v1").await;
    let cookie = home.cookie().await;
    let key = "/api/v1/admin/providers/local/key";
    let clear = "/api/v1/admin/providers/local/key/clear";
    let of = |key: &str| Some(json!({ "api_key": key }));
    home.owner(&cookie, "POST", key, of("sk-of-another-tab"))
        .await;
    let refused = home.owner(&cookie, "POST", clear, of("sk-typed")).await;
    assert_eq!(refused.status(), StatusCode::CONFLICT);
    assert_eq!(body(refused).await["code"], "key_changed");
    let state = body(home.read(&cookie, "/api/v1/admin").await).await;
    assert_eq!(state["providers"][0]["credential"], json!("stored"));
    let malformed = home
        .owner(&cookie, "POST", clear, Some(json!({"key": "sk-typed"})))
        .await;
    assert_eq!(malformed.status(), StatusCode::BAD_REQUEST);
    let cleared = home
        .owner(&cookie, "POST", clear, of(" sk-of-another-tab "))
        .await;
    assert_eq!(cleared.status(), StatusCode::NO_CONTENT);
    let state = body(home.read(&cookie, "/api/v1/admin").await).await;
    assert_eq!(state["providers"][0]["credential"], json!("missing"));
}

// Given a stored key
// When a form takes it back at the very moment another tab replaces it, many times over
// Then the key of the other tab is always the one that stays
#[tokio::test]
async fn a_key_stored_while_another_is_taken_back_is_kept() {
    let home = Home::new("http://127.0.0.1:1/v1").await;
    for round in 0..200 {
        home.engine.store_admin_key("local", "sk-typed").unwrap();
        let start = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                start.wait();
                // Storing reads the catalogue first: a later start each round crosses its write.
                let from = std::time::Instant::now();
                while from.elapsed() < std::time::Duration::from_micros(20 * round) {}
                home.engine
                    .clear_admin_key("local", Some("sk-typed"))
                    .unwrap();
            });
            scope.spawn(|| {
                start.wait();
                home.engine.store_admin_key("local", "sk-other").unwrap();
            });
        });
        assert_eq!(
            home.engine
                .clear_admin_key("local", Some("sk-other"))
                .unwrap(),
            AdminKeyOutcome::Cleared,
            "round {round}"
        );
    }
}

// Given a connection with a stored key
// When the key is stored again, then the connection is moved to another base URL and saved without
//   consent, then with it
// Then the rotation is accepted at once, the move is a 409 asking for consent and changes nothing,
//   and the confirmed move is accepted
#[tokio::test]
async fn a_key_rotation_is_immediate_and_a_redirection_asks_first() {
    let home = Home::new("http://127.0.0.1:9/v1").await;
    let cookie = home.cookie().await;
    let stored = home
        .owner(
            &cookie,
            "POST",
            "/api/v1/admin/providers/local/key",
            Some(json!({"api_key": "sk-one"})),
        )
        .await;
    assert_eq!(stored.status(), StatusCode::OK);
    // Same connection, same address: a rotation, not a redirection.
    let rotated = home
        .owner(
            &cookie,
            "POST",
            "/api/v1/admin/providers/local/key",
            Some(json!({"api_key": "sk-two"})),
        )
        .await;
    assert_eq!(rotated.status(), StatusCode::OK);
    let auth = std::fs::read_to_string(home.dirs().config_dir.join("auth.json")).unwrap();
    assert!(auth.contains("sk-two"));
    assert!(!auth.contains("sk-one"));

    // Moving that connection elsewhere would send the stored key to another host.
    let state = body(home.read(&cookie, "/api/v1/admin").await).await;
    let revision = state["revision"].as_u64().unwrap();
    let mut moved = catalogue("https://elsewhere.example/v1");
    let asked = home
        .owner(
            &cookie,
            "POST",
            "/api/v1/admin/catalogue",
            Some(json!({"revision": revision, "catalogue": moved.clone()})),
        )
        .await;
    assert_eq!(asked.status(), StatusCode::CONFLICT);
    let problem = body(asked).await;
    assert_eq!(problem["code"], json!("redirect_unconfirmed"));
    assert!(
        problem["errors"]
            .as_array()
            .unwrap()
            .iter()
            .any(|error| error["path"] == json!("/providers/local/base_url")),
        "{problem}"
    );
    let unchanged = body(home.read(&cookie, "/api/v1/admin").await).await;
    assert_eq!(
        unchanged["providers"][0]["base_url"],
        json!("http://127.0.0.1:9/v1")
    );
    assert_eq!(unchanged["revision"], json!(revision));

    moved["providers"]["local"]["base_url"] = json!("https://elsewhere.example/v1");
    let confirmed = home
        .owner(
            &cookie,
            "POST",
            "/api/v1/admin/catalogue",
            Some(json!({"revision": revision, "catalogue": moved, "confirm_redirect": true})),
        )
        .await;
    assert_eq!(confirmed.status(), StatusCode::OK);
    let file: Value =
        serde_json::from_slice(&std::fs::read(home.dirs().models_path()).unwrap()).unwrap();
    assert_eq!(
        file["providers"]["local"]["base_url"],
        json!("https://elsewhere.example/v1")
    );
}

// Given an imported home
// When the usage of a model is read
// Then the role that names it is reported, and an unknown path or a malformed body is refused
#[tokio::test]
async fn usage_and_malformed_bodies_are_answered_as_the_contract_says() {
    let home = Home::new("http://127.0.0.1:9/v1").await;
    let cookie = home.cookie().await;
    let usage = home
        .read(&cookie, "/api/v1/admin/models/usage?alias=local/probe")
        .await;
    assert_eq!(usage.status(), StatusCode::OK);
    let usage = body(usage).await;
    assert_eq!(usage["alias"], json!("local/probe"));
    assert_eq!(usage["roles"], json!(["agents.assistant"]));

    for (path, body_value) in [
        ("/api/v1/admin/catalogue", json!({"revision": 1})),
        (
            "/api/v1/admin/catalogue",
            json!({"revision": 1, "catalogue": {}, "extra": 1}),
        ),
        ("/api/v1/admin/catalogue", json!([1, 2])),
        (
            "/api/v1/admin/assignments",
            json!({"revision": "one", "assignments": {}}),
        ),
    ] {
        let response = home
            .owner(&cookie, "POST", path, Some(body_value.clone()))
            .await;
        assert_eq!(
            response.status(),
            StatusCode::BAD_REQUEST,
            "{path} {body_value}"
        );
    }
    let missing = home
        .owner(
            &cookie,
            "POST",
            "/api/v1/admin/providers/absent/key",
            Some(json!({"api_key": "k"})),
        )
        .await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
}

// Given a catalogue whose assistant role names a chat model
// When the owner previews a replacement with a System One model
// Then the API refuses it without changing settings or runtime files
#[tokio::test]
async fn replacement_preview_rejects_a_different_api_kind() {
    let home = Home::new("http://127.0.0.1:9/v1").await;
    let cookie = home.cookie().await;
    let before = body(home.read(&cookie, "/api/v1/admin").await).await;
    let models = std::fs::read(home.dirs().models_path()).unwrap();
    let response = home
        .owner(
            &cookie,
            "POST",
            "/api/v1/admin/models/local%2Fprobe/replace-preview",
            Some(json!({"to": "local/openrouter/typesafe/jev-1.14"})),
        )
        .await;
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body(response).await["errors"][0]["code"], "wrong_api");
    assert_eq!(
        body(home.read(&cookie, "/api/v1/admin").await).await,
        before
    );
    assert_eq!(std::fs::read(home.dirs().models_path()).unwrap(), models);
}

// Given an imported home
// When the owner applies a replacement from a stale revision
// Then the server refuses it without advancing the revision or rewriting the runtime files
#[tokio::test]
async fn replacement_apply_refuses_a_stale_revision() {
    let home = Home::new("http://127.0.0.1:9/v1").await;
    let cookie = home.cookie().await;
    let before = body(home.read(&cookie, "/api/v1/admin").await).await;
    let files = [
        home.dirs().models_path(),
        home.dirs().config_dir.join("config.json"),
    ];
    let bytes = files.each_ref().map(|file| std::fs::read(file).unwrap());
    let response = home
        .owner(
            &cookie,
            "POST",
            "/api/v1/admin/models/local%2Fprobe/replace",
            Some(json!({"to": "local/probe", "revision": 0})),
        )
        .await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(body(response).await["code"], "settings_changed");
    assert_eq!(
        body(home.read(&cookie, "/api/v1/admin").await).await,
        before
    );
    assert_eq!(
        files.each_ref().map(|file| std::fs::read(file).unwrap()),
        bytes
    );
}

// Given an assigned chat model and a second chat model
// When the owner replaces it and uses the returned token
// Then the runtime assignment changes once and is restored, and the token cannot be reused
#[tokio::test]
async fn replacement_round_trip_and_owner_boundary() {
    let home = Home::new("http://127.0.0.1:9/v1").await;
    let cookie = home.cookie().await;
    let before = home.engine.admin_state().unwrap();
    let path = "/api/v1/admin/models/local%2Fprobe/replace";
    let request = json!({"to": "local/replacement", "revision": before.revision});
    assert_eq!(
        home.bearer("POST", path, Some(request.clone()))
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    let wrong = home
        .owner(
            &cookie,
            "POST",
            path,
            Some(json!({"to": "local/openrouter/typesafe/jev-1.14", "revision": before.revision})),
        )
        .await;
    assert_eq!(wrong.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body(wrong).await["errors"][0]["code"], "wrong_api");
    assert_eq!(home.engine.admin_state().unwrap(), before);
    let result = home.owner(&cookie, "POST", path, Some(request)).await;
    assert_eq!(result.status(), StatusCode::OK);
    let result = body(result).await;
    assert_eq!(result["revision"], before.revision + 1);
    assert_eq!(result["card_ids"], json!([]));
    let config = home.dirs().config_dir.join("config.json");
    let assignment = || {
        serde_json::from_slice::<Value>(&std::fs::read(&config).unwrap()).unwrap()["agents"]["assistant"]["model"].clone()
    };
    assert_eq!(assignment(), "local/replacement");
    let undo = format!(
        "/api/v1/admin/models/replace/{}/undo",
        result["undo_token"].as_str().unwrap()
    );
    assert_eq!(
        home.bearer("POST", &undo, None).await.status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        home.owner(&cookie, "POST", &undo, None).await.status(),
        StatusCode::OK
    );
    assert_eq!(assignment(), "local/probe");
    assert_eq!(
        home.owner(&cookie, "POST", &undo, None).await.status(),
        StatusCode::NOT_FOUND
    );
}

/// The two decision models the host offers a workflow; nothing is ever decided in these tests.
struct Decisions;

impl Models for Decisions {
    fn supports(&self, model: &str) -> bool {
        [DECISION, OTHER_DECISION].contains(&model)
    }
    fn decide(&self, _: DecideRequest) -> ModelFuture<'_, Decision> {
        Box::pin(async {
            ModelCall {
                result: Err(ModelError::Unavailable),
                usage: Usage::default(),
                elapsed: std::time::Duration::ZERO,
            }
        })
    }
    fn complete(&self, _: CompleteRequest) -> ModelFuture<'_, Value> {
        Box::pin(async {
            ModelCall {
                result: Err(ModelError::Unavailable),
                usage: Usage::default(),
                elapsed: std::time::Duration::ZERO,
            }
        })
    }
}

/// The decision model the approved workflows below run on, and the one they are moved to.
const DECISION: &str = "local/openrouter/typesafe/jev-1.14";
const OTHER_DECISION: &str = "local/decide-other";

/// A workflow `id` of Budget's whose only decision runs on `model`; woken by the owner's notes,
/// or once at `at` when given.
fn decision_workflow(id: &str, model: &str, at: Option<&str>) -> Value {
    let subscribe = at.map_or_else(
        || json!([{"event": "owner.note@1"}]),
        |at| json!([{"event": "clock.once@1", "at": at}]),
    );
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget", "mode": "parallel",
        "sensitivity": "private", "inputs": [], "subscribe": subscribe,
        "limits": {"allowance_s": 60}, "outputs": {"label": {"type": "string"}},
        "steps": [
            {"id": "triage", "model": model, "decide": {
                "question": "Which category?",
                "answers": {"first": [], "second": [], "unsure": []}}},
            {"id": "keep", "output": {"label": "triage.decision"}}
        ]
    })
}

fn replace_path(alias: &str) -> String {
    format!("/api/v1/admin/models/{}/replace", alias.replace('/', "%2F"))
}

impl Home {
    /// Proposes `definition` and approves it as the owner would; returns the definition as the
    /// approval card showed it, which is the approved version's canonical text.
    async fn approve_workflow(&self, definition: &Value) -> String {
        let proposal = self
            .engine
            .propose_workflow(serde_json::to_vec(definition).unwrap())
            .await
            .unwrap();
        let Proposal::Proposed { card, .. } = proposal else {
            panic!("workflow refused: {proposal:?}");
        };
        let shown = card.change.as_ref().unwrap().definition.clone();
        self.engine
            .answer_card(&card.id, &card.binding, "approve", Surface::Web)
            .await
            .unwrap();
        shown
    }

    /// The cards the web app lists in `state`.
    async fn cards(&self, cookie: &str, state: &str) -> Vec<Value> {
        let page = body(
            self.read(cookie, &format!("/api/v1/cards?state={state}"))
                .await,
        )
        .await;
        page["items"].as_array().unwrap().clone()
    }

    /// The active version number of workflow `id`, as the workflow route reads it.
    async fn active_version(&self, cookie: &str, id: &str) -> Value {
        let detail = body(self.read(cookie, &format!("/api/v1/workflows/{id}")).await).await;
        detail["active_version"].clone()
    }

    async fn replace_decision(&self, cookie: &str) -> Value {
        let revision = self.engine.admin_state().unwrap().revision;
        let response = self
            .owner(
                cookie,
                "POST",
                &replace_path(DECISION),
                Some(json!({"to": OTHER_DECISION, "revision": revision})),
            )
            .await;
        let status = response.status();
        let result = body(response).await;
        assert_eq!(status, StatusCode::OK, "{result}");
        result
    }
}

/// `definition` (canonical JSON text) with the decision step's model set to `model`.
fn on_model(definition: &str, model: &str) -> Value {
    let mut document: Value = serde_json::from_str(definition).unwrap();
    document["steps"][0]["model"] = json!(model);
    document
}

// Given two approved workflows that decide on one model, and a second decision model
// When the owner replaces the first model by the second
// Then exactly two pending cards exist, each proposing the approved definition unchanged but for
//   that model; both approved versions stay the active ones until a card is approved
#[tokio::test]
async fn replacing_a_model_proposes_each_affected_workflow_and_activates_none() {
    let home = Home::deciding("http://127.0.0.1:9/v1").await;
    let cookie = home.cookie().await;
    let approved = [
        (
            "tri-a",
            home.approve_workflow(&decision_workflow("tri-a", DECISION, None))
                .await,
        ),
        (
            "tri-b",
            home.approve_workflow(&decision_workflow("tri-b", DECISION, None))
                .await,
        ),
    ];
    assert!(home.cards(&cookie, "pending").await.is_empty());

    let result = home.replace_decision(&cookie).await;

    assert_eq!(result["not_changed"], json!([]));
    let pending = home.cards(&cookie, "pending").await;
    assert_eq!(pending.len(), 2, "{pending:?}");
    let mut proposed_ids = pending
        .iter()
        .map(|card| card["id"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    proposed_ids.sort();
    let mut reported = result["card_ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|id| id.as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    reported.sort();
    assert_eq!(reported, proposed_ids, "the answer names the cards it made");
    for (id, shown) in &approved {
        let card = pending
            .iter()
            .find(|card| card["change"]["target_id"] == *id)
            .unwrap_or_else(|| panic!("no pending card for {id}: {pending:?}"));
        let change = &card["change"];
        assert_eq!(
            serde_json::from_str::<Value>(change["definition"].as_str().unwrap()).unwrap(),
            on_model(shown, OTHER_DECISION),
            "{id}: the proposal differs from the approved version by the model alone"
        );
        assert_eq!(change["base_definition"].as_str(), Some(shown.as_str()));
        assert_eq!(change["base_version"], json!(1));
        assert_eq!(change["version"], json!(2));
        assert_eq!(home.active_version(&cookie, id).await, json!(1));
    }

    // Approval is the normal one: it alone moves a workflow to the replacement.
    let first = pending
        .iter()
        .find(|card| card["change"]["target_id"] == "tri-a")
        .unwrap();
    let answered = home
        .owner(
            &cookie,
            "POST",
            &format!("/api/v1/cards/{}/answer", first["id"].as_str().unwrap()),
            Some(json!({"option": "approve", "binding": first["binding"]})),
        )
        .await;
    assert_eq!(answered.status(), StatusCode::OK);
    assert_eq!(home.active_version(&cookie, "tri-a").await, json!(2));
    assert_eq!(home.active_version(&cookie, "tri-b").await, json!(1));
}

// Given an approved one-shot workflow whose instant has passed, and an ordinary approved workflow,
//   both deciding on one model
// When the owner previews and applies the replacement of that model
// Then the one-shot is listed as `one_shot_past` in both answers and gets no card, while the
//   ordinary workflow is proposed as usual
#[tokio::test]
async fn a_past_one_shot_workflow_is_listed_apart_and_gets_no_card() {
    let home = Home::deciding("http://127.0.0.1:9/v1").await;
    let cookie = home.cookie().await;
    let at = (time::OffsetDateTime::now_utc() + time::Duration::hours(1))
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap();
    home.approve_workflow(&decision_workflow("once", DECISION, Some(&at)))
        .await;
    home.approve_workflow(&decision_workflow("daily", DECISION, None))
        .await;
    let preview_path = format!("{}-preview", replace_path(DECISION));
    let ahead = body(
        home.owner(
            &cookie,
            "POST",
            &preview_path,
            Some(json!({"to": OTHER_DECISION})),
        )
        .await,
    )
    .await;
    assert_eq!(ahead["workflows"], json!(["daily", "once"]));
    assert_eq!(ahead["not_changed"], json!([]));
    home.clock.advance(std::time::Duration::from_secs(2 * 3600));
    let excluded = json!([{"workflow": "once", "reason": "one_shot_past"}]);

    let preview = home
        .owner(
            &cookie,
            "POST",
            &preview_path,
            Some(json!({"to": OTHER_DECISION})),
        )
        .await;
    assert_eq!(preview.status(), StatusCode::OK);
    let preview = body(preview).await;
    assert_eq!(preview["workflows"], json!(["daily"]));
    assert_eq!(preview["not_changed"], excluded);

    let result = home.replace_decision(&cookie).await;

    assert_eq!(result["not_changed"], excluded);
    assert_eq!(result["changed"]["workflows"], json!(["daily"]));
    assert_eq!(result["card_ids"].as_array().unwrap().len(), 1);
    let pending = home.cards(&cookie, "pending").await;
    assert_eq!(pending.len(), 1, "{pending:?}");
    assert_eq!(pending[0]["change"]["target_id"], "daily");
    let approved = home.cards(&cookie, "approved").await;
    assert_eq!(
        approved
            .iter()
            .filter(|card| card["change"]["target_id"] == "once")
            .count(),
        1,
        "the one-shot keeps only the card its own approval answered"
    );
    assert_eq!(home.active_version(&cookie, "once").await, json!(1));
}

// Given a replacement that proposed two workflows, one of which the owner approved
// When the owner undoes the replacement
// Then the still-pending card is withdrawn and named in the answer, the approved card and its
//   activated version are left alone, and the token cannot be used again
#[tokio::test]
async fn undo_withdraws_the_pending_cards_and_leaves_an_approved_one() {
    let home = Home::deciding("http://127.0.0.1:9/v1").await;
    let cookie = home.cookie().await;
    for id in ["tri-a", "tri-b"] {
        home.approve_workflow(&decision_workflow(id, DECISION, None))
            .await;
    }
    let result = home.replace_decision(&cookie).await;
    let pending = home.cards(&cookie, "pending").await;
    let card_of = |id: &str| {
        pending
            .iter()
            .find(|card| card["change"]["target_id"] == id)
            .unwrap()
            .clone()
    };
    let (approved, left) = (card_of("tri-a"), card_of("tri-b"));
    let answered = home
        .owner(
            &cookie,
            "POST",
            &format!("/api/v1/cards/{}/answer", approved["id"].as_str().unwrap()),
            Some(json!({"option": "approve", "binding": approved["binding"]})),
        )
        .await;
    assert_eq!(answered.status(), StatusCode::OK);

    let undo = format!(
        "/api/v1/admin/models/replace/{}/undo",
        result["undo_token"].as_str().unwrap()
    );
    let undone = home.owner(&cookie, "POST", &undo, None).await;
    assert_eq!(undone.status(), StatusCode::OK);
    let undone = body(undone).await;

    assert_eq!(undone["withdrawn_card_ids"], json!([left["id"]]));
    let card_state = |id: &Value| {
        let id = id.as_str().unwrap().to_owned();
        let cookie = cookie.clone();
        let home = &home;
        async move {
            body(home.read(&cookie, &format!("/api/v1/cards/{id}")).await).await["state"].clone()
        }
    };
    assert_eq!(card_state(&left["id"]).await, json!("withdrawn"));
    assert_eq!(card_state(&approved["id"]).await, json!("approved"));
    let withdrawn = body(
        home.read(
            &cookie,
            &format!("/api/v1/cards/{}", left["id"].as_str().unwrap()),
        )
        .await,
    )
    .await;
    assert_eq!(
        withdrawn["withdrawal"], "invalidated",
        "the proposal's replacement was undone, so it no longer stands; it was not a cancelled run"
    );
    assert_eq!(home.active_version(&cookie, "tri-a").await, json!(2));
    assert_eq!(home.active_version(&cookie, "tri-b").await, json!(1));
    assert!(home.cards(&cookie, "pending").await.is_empty());
    assert_eq!(
        home.owner(&cookie, "POST", &undo, None).await.status(),
        StatusCode::NOT_FOUND
    );
}

// Given an imported home
// When a catalogue the runtime would refuse is written
// Then it is a 422 naming the file problem and the runtime's file is untouched
#[tokio::test]
async fn a_catalogue_the_runtime_refuses_never_reaches_the_file() {
    let home = Home::new("http://127.0.0.1:9/v1").await;
    let cookie = home.cookie().await;
    let revision = body(home.read(&cookie, "/api/v1/admin").await).await["revision"]
        .as_u64()
        .unwrap();
    let before = std::fs::read(home.dirs().models_path()).unwrap();
    let mut broken = catalogue("http://127.0.0.1:9/v1");
    // An identity the provider crate refuses: the key does not name its own gateway.
    broken["models"][0]["provider"] = json!("elsewhere");
    let response = home
        .owner(
            &cookie,
            "POST",
            "/api/v1/admin/catalogue",
            Some(json!({"revision": revision, "catalogue": broken})),
        )
        .await;
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(std::fs::read(home.dirs().models_path()).unwrap(), before);
    assert_eq!(
        home.engine.admin_state().unwrap().revision,
        revision,
        "a refused catalogue never advances the revision"
    );
}

// Given two homes with their own files
// When each writes its own catalogue
// Then neither home's file holds the other's connection
#[tokio::test]
async fn two_homes_keep_their_own_files() {
    let first = Home::new("http://127.0.0.1:9/v1").await;
    let second = Home::new("http://127.0.0.1:8/v1").await;
    for (home, base) in [
        (&first, "http://127.0.0.1:9/v1"),
        (&second, "http://127.0.0.1:8/v1"),
    ] {
        let cookie = home.cookie().await;
        let revision = body(home.read(&cookie, "/api/v1/admin").await).await["revision"]
            .as_u64()
            .unwrap();
        let response = home
            .owner(
                &cookie,
                "POST",
                "/api/v1/admin/catalogue",
                Some(json!({"revision": revision, "catalogue": catalogue(base)})),
            )
            .await;
        assert_eq!(response.status(), StatusCode::OK);
        let written: Value =
            serde_json::from_slice(&std::fs::read(Path::new(&home.dirs().models_path())).unwrap())
                .unwrap();
        assert_eq!(written["providers"]["local"]["base_url"], json!(base));
    }
}

// Given an owner's paired browser on an imported home
// When a named secret is stored, listed, replaced and deleted, and a bearer asks the same routes
// Then the list shows its name and set time and never its value, the file is private, the
//   replacement replaces it, deleting removes it (a second delete is 404), and the bearer gets
//   403 owner_only
#[tokio::test]
async fn named_secrets_are_stored_listed_replaced_and_deleted_without_being_returned() {
    const FIRST: &str = "sk-host-secret-never-echoed";
    const SECOND: &str = "sk-host-secret-replacement";
    let home = Home::new("http://127.0.0.1:9/v1").await;
    let cookie = home.cookie().await;
    let put = home
        .owner(
            &cookie,
            "PUT",
            "/api/v1/admin/secrets/gateway_token",
            Some(json!({"value": FIRST})),
        )
        .await;
    assert_eq!(put.status(), StatusCode::NO_CONTENT);
    assert!(
        put.into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .is_empty(),
        "a stored secret answers an empty 204"
    );
    let listed = home.read(&cookie, "/api/v1/admin/secrets").await;
    assert_eq!(listed.status(), StatusCode::OK);
    let answer = body(listed).await;
    assert_eq!(answer["state"], json!("unlocked"));
    assert_eq!(answer["items"].as_array().unwrap().len(), 1);
    assert_eq!(answer["items"][0]["name"], json!("gateway_token"));
    assert!(
        answer["items"][0]["set_at"]
            .as_str()
            .is_some_and(|at| !at.is_empty()),
        "{answer}"
    );
    assert!(!answer.to_string().contains(FIRST));

    let path = home.dirs().config_dir.join(assistant::vault::FILE);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            mode, 0o600,
            "the secret vault is readable by its owner alone"
        );
    }
    let stored = std::fs::read_to_string(&path).unwrap();
    assert!(
        !stored.contains(FIRST) && !stored.contains(SECOND),
        "the vault never holds a plaintext secret"
    );
    assert_eq!(
        assistant::secrets::get(&home.dirs().config_dir, "gateway_token").unwrap(),
        Some(FIRST.to_owned())
    );

    let replaced = home
        .owner(
            &cookie,
            "PUT",
            "/api/v1/admin/secrets/gateway_token",
            Some(json!({"value": SECOND})),
        )
        .await;
    assert_eq!(replaced.status(), StatusCode::NO_CONTENT);
    let answer = body(home.read(&cookie, "/api/v1/admin/secrets").await).await;
    assert_eq!(answer["items"].as_array().unwrap().len(), 1);
    assert!(!answer.to_string().contains(SECOND));
    let stored = std::fs::read_to_string(&path).unwrap();
    assert!(!stored.contains(SECOND) && !stored.contains(FIRST));
    assert_eq!(
        assistant::secrets::get(&home.dirs().config_dir, "gateway_token").unwrap(),
        Some(SECOND.to_owned())
    );

    let deleted = home
        .owner(
            &cookie,
            "DELETE",
            "/api/v1/admin/secrets/gateway_token",
            None,
        )
        .await;
    assert_eq!(deleted.status(), StatusCode::NO_CONTENT);
    let again = home
        .owner(
            &cookie,
            "DELETE",
            "/api/v1/admin/secrets/gateway_token",
            None,
        )
        .await;
    assert_eq!(again.status(), StatusCode::NOT_FOUND);
    let answer = body(home.read(&cookie, "/api/v1/admin/secrets").await).await;
    assert_eq!(answer["items"], json!([]));

    for (method, path, payload) in [
        ("GET", "/api/v1/admin/secrets", None),
        (
            "PUT",
            "/api/v1/admin/secrets/other_name",
            Some(json!({"value": "sk-bearer-must-not-store"})),
        ),
        ("DELETE", "/api/v1/admin/secrets/other_name", None),
    ] {
        let response = home.bearer(method, path, payload).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{method} {path}");
        let refused = body(response).await;
        assert_eq!(refused["code"], json!("owner_only"), "{method} {path}");
    }
}

// Given an owner's paired browser
// When a secret name holding a slash or a parent segment is sent, or an empty or too-long value
// Then each is refused 400 naming its field, and the refused value never appears in the answer
#[tokio::test]
async fn a_malformed_secret_name_or_value_names_the_field_without_echoing_it() {
    let home = Home::new("http://127.0.0.1:9/v1").await;
    let cookie = home.cookie().await;
    for name in ["a%2Fb", "..", "UPPER_CASE"] {
        let response = home
            .owner(
                &cookie,
                "PUT",
                &format!("/api/v1/admin/secrets/{name}"),
                Some(json!({"value": "ok"})),
            )
            .await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{name}");
        let problem = body(response).await;
        assert_eq!(
            problem["errors"][0]["path"],
            json!("name"),
            "{name}: {problem}"
        );
    }
    for value in [String::new(), format!("{}MARKER", "x".repeat(4097))] {
        let response = home
            .owner(
                &cookie,
                "PUT",
                "/api/v1/admin/secrets/valid_name",
                Some(json!({"value": value})),
            )
            .await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let problem = body(response).await;
        assert_eq!(problem["errors"][0]["path"], json!("value"), "{problem}");
        assert!(!problem.to_string().contains("MARKER"), "{problem}");
        assert!(!problem.to_string().contains(&"x".repeat(64)), "{problem}");
    }
    let at_limit = "x".repeat(4096);
    let accepted = home
        .owner(
            &cookie,
            "PUT",
            "/api/v1/admin/secrets/valid_name",
            Some(json!({"value": at_limit})),
        )
        .await;
    assert_eq!(accepted.status(), StatusCode::NO_CONTENT);
    let listed = body(home.read(&cookie, "/api/v1/admin/secrets").await).await;
    assert!(!listed.to_string().contains(&at_limit[..64]));
}

// Given an imported home with no settings files
// When the owner reads the settings, then saves new automatic-task bounds and no Telegram settings
// Then defaults are returned, the write creates only bosco.json, the bounds round-trip in a
//   fresh read, and the revision moves
#[tokio::test]
async fn settings_round_trip_writes_bosco_json_without_creating_telegram_json() {
    let home = Home::new("http://127.0.0.1:9/v1").await;
    let cookie = home.cookie().await;
    let first = home.read(&cookie, "/api/v1/admin/settings").await;
    assert_eq!(first.status(), StatusCode::OK);
    let first = body(first).await;
    let revision = first["revision"]
        .as_str()
        .expect("a revision string")
        .to_owned();
    assert_eq!(first["telegram"], json!(null));
    assert_eq!(
        first["auto_tasks"],
        json!({"per_persona": 1, "total": 4, "per_hour": 6})
    );
    assert_eq!(first["applies"], json!("restart"));

    let saved = home
        .owner(
            &cookie,
            "PUT",
            "/api/v1/admin/settings",
            Some(json!({
                "revision": revision,
                "telegram": null,
                "auto_tasks": {"per_persona": 2, "total": 5, "per_hour": 9}
            })),
        )
        .await;
    assert_eq!(saved.status(), StatusCode::OK);
    let saved = body(saved).await;
    assert_eq!(saved["telegram"], json!(null));
    assert_eq!(
        saved["auto_tasks"],
        json!({"per_persona": 2, "total": 5, "per_hour": 9})
    );
    assert_eq!(saved["applies"], json!("restart"));
    let new_revision = saved["revision"].as_str().unwrap().to_owned();
    assert_ne!(new_revision, revision);
    assert!(
        !home.dirs().config_dir.join("telegram.json").exists(),
        "telegram.json is never created when absent"
    );
    let written: Value =
        serde_json::from_slice(&std::fs::read(home.dirs().config_dir.join("bosco.json")).unwrap())
            .unwrap();
    assert_eq!(
        written["auto_tasks"],
        json!({"per_persona": 2, "total": 5, "per_hour": 9})
    );
    assert_eq!(
        home.dirs().configured().unwrap().auto_tasks,
        assistant::dirs::AutoTaskSettings {
            per_persona: 2,
            total: 5,
            per_hour: 9,
        }
    );
    let second = body(home.read(&cookie, "/api/v1/admin/settings").await).await;
    assert_eq!(second["revision"], json!(new_revision));
    assert_eq!(second["auto_tasks"], saved["auto_tasks"]);
}

// Given a home whose telegram.json sets notify and a web_url, and whose
//   bosco.json moves the persona roots
// When the owner reads the settings, then writes new Telegram settings and bounds
// Then the defaults show first, the write updates only the fields it owns, keeps the other
//   fields, the files parse for the next start, and the result carries the new values
#[tokio::test]
async fn settings_update_telegram_json_and_bosco_json_preserving_other_fields() {
    let home = Home::new("http://127.0.0.1:9/v1").await;
    let cookie = home.cookie().await;
    let roots = home.root.path().join("persona-roots");
    std::fs::write(
        home.dirs().config_dir.join("bosco.json"),
        serde_json::to_vec_pretty(&json!({"persona_roots": roots})).unwrap(),
    )
    .unwrap();
    std::fs::write(
        home.dirs().config_dir.join("telegram.json"),
        serde_json::to_vec_pretty(&json!({
            "owner_user_id": 7,
            "chat_id": 7,
            "notify": {"enabled": false, "max_per_hour": 3},
            "web_url": "https://old.example/"
        }))
        .unwrap(),
    )
    .unwrap();
    let first = body(home.read(&cookie, "/api/v1/admin/settings").await).await;
    assert_eq!(
        first["telegram"],
        json!({
            "quiet_start": "22:00",
            "quiet_end": "08:00",
            "notify_enabled": false,
            "max_per_hour": 3,
            "web_url": "https://old.example",
            "digest_at": "08:00"
        })
    );
    assert_eq!(
        first["auto_tasks"],
        json!({"per_persona": 1, "total": 4, "per_hour": 6})
    );
    let revision = first["revision"].as_str().unwrap().to_owned();
    let saved = home
        .owner(
            &cookie,
            "PUT",
            "/api/v1/admin/settings",
            Some(json!({
                "revision": revision,
                "telegram": {
                    "quiet_start": "21:30",
                    "quiet_end": "07:15",
                    "notify_enabled": true,
                    "max_per_hour": 12,
                    "web_url": "https://bosco.example/",
                    "digest_at": null
                },
                "auto_tasks": {"per_persona": 3, "total": 6, "per_hour": 10}
            })),
        )
        .await;
    assert_eq!(saved.status(), StatusCode::OK);
    let saved = body(saved).await;
    assert_eq!(
        saved["telegram"],
        json!({
            "quiet_start": "21:30",
            "quiet_end": "07:15",
            "notify_enabled": true,
            "max_per_hour": 12,
            "web_url": "https://bosco.example",
            "digest_at": null
        })
    );
    assert_eq!(saved["applies"], json!("restart"));
    let telegram: Value = serde_json::from_slice(
        &std::fs::read(home.dirs().config_dir.join("telegram.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(telegram["owner_user_id"], json!(7));
    assert_eq!(telegram["chat_id"], json!(7));
    assert_eq!(telegram["notify"]["enabled"], json!(true));
    assert_eq!(telegram["notify"]["max_per_hour"], json!(12));
    assert_eq!(telegram["web_url"], json!("https://bosco.example"));
    assert_eq!(telegram["quiet_start"], json!("21:30"));
    assert_eq!(telegram["quiet_end"], json!("07:15"));
    assert_eq!(telegram["digest_at"], json!(null));
    let written: Value =
        serde_json::from_slice(&std::fs::read(home.dirs().config_dir.join("bosco.json")).unwrap())
            .unwrap();
    assert_eq!(written["persona_roots"], json!(roots));
    assert_eq!(
        written["auto_tasks"],
        json!({"per_persona": 3, "total": 6, "per_hour": 10})
    );
    let parsed = assistant::telegram::config(&home.dirs().config_dir)
        .unwrap()
        .unwrap();
    assert!(parsed.notify.enabled);
    assert_eq!(parsed.notify.max_per_hour, 12);
    assert_eq!(parsed.web_url.as_deref(), Some("https://bosco.example"));
    let configured = home.dirs().configured().unwrap();
    assert_eq!(configured.persona_roots, roots);
    assert_eq!(
        configured.auto_tasks,
        assistant::dirs::AutoTaskSettings {
            per_persona: 3,
            total: 6,
            per_hour: 10,
        }
    );
}

// Given an owner's paired browser and a home with telegram.json
// When a settings write names a bad HH:MM time, equal quiet bounds, a bad bound, web address or
//   automatic-task value, or sends the wrong telegram shape
// Then each is refused 400 naming its field and nothing is written
#[tokio::test]
async fn settings_refuse_an_invalid_value_naming_its_field() {
    let home = Home::new("http://127.0.0.1:9/v1").await;
    let cookie = home.cookie().await;
    std::fs::write(
        home.dirs().config_dir.join("telegram.json"),
        serde_json::to_vec_pretty(&json!({"owner_user_id": 7, "chat_id": 7})).unwrap(),
    )
    .unwrap();
    let first = body(home.read(&cookie, "/api/v1/admin/settings").await).await;
    let revision = first["revision"].as_str().unwrap().to_owned();
    let telegram = |patch: Value| {
        let mut telegram = first["telegram"].clone();
        for (key, value) in patch.as_object().unwrap() {
            telegram[key] = value.clone();
        }
        telegram
    };
    let auto = json!({"per_persona": 1, "total": 4, "per_hour": 6});
    for (telegram, auto, path, field) in [
        (
            telegram(json!({"quiet_start": "25:00"})),
            auto.clone(),
            "/telegram/quiet_start",
            "quiet_start",
        ),
        (
            telegram(json!({"quiet_start": "21:30", "quiet_end": "21:30"})),
            auto.clone(),
            "/telegram/quiet_end",
            "quiet_end",
        ),
        (
            telegram(json!({"quiet_start": "22:00", "quiet_end": "08:00", "digest_at": "8:00"})),
            auto.clone(),
            "/telegram/digest_at",
            "digest_at",
        ),
        (
            telegram(json!({"max_per_hour": 0})),
            auto.clone(),
            "/telegram/max_per_hour",
            "max_per_hour",
        ),
        (
            telegram(json!({"web_url": "ftp://elsewhere"})),
            auto.clone(),
            "/telegram/web_url",
            "web_url",
        ),
        (
            first["telegram"].clone(),
            json!({"per_persona": 0, "total": 4, "per_hour": 6}),
            "/auto_tasks/per_persona",
            "per_persona",
        ),
        (json!(null), auto.clone(), "/telegram", "telegram"),
    ] {
        let response = home
            .owner(
                &cookie,
                "PUT",
                "/api/v1/admin/settings",
                Some(json!({"revision": revision, "telegram": telegram, "auto_tasks": auto})),
            )
            .await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{path}");
        let problem = body(response).await;
        assert_eq!(problem["code"], json!("invalid"), "{problem}");
        let finding = problem["errors"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["path"] == json!(path))
            .unwrap_or_else(|| panic!("no diagnostic at {path}: {problem}"));
        assert!(
            finding["message"]
                .as_str()
                .is_some_and(|message| message.contains(field)),
            "{path}: {finding}"
        );
    }
    assert!(!home.dirs().config_dir.join("bosco.json").exists());
    let telegram: Value = serde_json::from_slice(
        &std::fs::read(home.dirs().config_dir.join("telegram.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(telegram, json!({"owner_user_id": 7, "chat_id": 7}));
}

// Given an owner's paired browser and a home without telegram.json
// When a settings write names a Telegram object, the bearer reads or writes settings, or a second
//   write names the revision the first one replaced
// Then the object is refused 400, the bearer gets 403 owner_only, and the stale write gets 409
//   settings_changed with the files unchanged
#[tokio::test]
async fn settings_refuse_a_telegram_object_without_the_file_the_bearer_and_a_stale_revision() {
    let home = Home::new("http://127.0.0.1:9/v1").await;
    let cookie = home.cookie().await;
    let first = body(home.read(&cookie, "/api/v1/admin/settings").await).await;
    let revision = first["revision"].as_str().unwrap().to_owned();
    let auto = json!({"per_persona": 1, "total": 4, "per_hour": 6});
    let telegram = json!({
        "quiet_start": "22:00",
        "quiet_end": "08:00",
        "notify_enabled": false,
        "max_per_hour": 6,
        "web_url": null,
        "digest_at": "08:00"
    });
    let refused = home
        .owner(
            &cookie,
            "PUT",
            "/api/v1/admin/settings",
            Some(json!({"revision": revision, "telegram": telegram, "auto_tasks": auto})),
        )
        .await;
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
    let problem = body(refused).await;
    assert_eq!(problem["errors"][0]["path"], json!("/telegram"));

    for (method, payload) in [
        ("GET", None),
        (
            "PUT",
            Some(json!({
                "revision": revision,
                "telegram": null,
                "auto_tasks": {"per_persona": 1, "total": 4, "per_hour": 6}
            })),
        ),
    ] {
        let response = home.bearer(method, "/api/v1/admin/settings", payload).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{method}");
        assert_eq!(body(response).await["code"], json!("owner_only"));
    }

    let written = home
        .owner(
            &cookie,
            "PUT",
            "/api/v1/admin/settings",
            Some(json!({
                "revision": revision,
                "telegram": null,
                "auto_tasks": {"per_persona": 2, "total": 5, "per_hour": 9}
            })),
        )
        .await;
    assert_eq!(written.status(), StatusCode::OK);
    let before = std::fs::read(home.dirs().config_dir.join("bosco.json")).unwrap();
    let stale = home
        .owner(
            &cookie,
            "PUT",
            "/api/v1/admin/settings",
            Some(json!({
                "revision": revision,
                "telegram": null,
                "auto_tasks": {"per_persona": 9, "total": 9, "per_hour": 9}
            })),
        )
        .await;
    assert_eq!(stale.status(), StatusCode::CONFLICT);
    assert_eq!(body(stale).await["code"], json!("settings_changed"));
    assert_eq!(
        std::fs::read(home.dirs().config_dir.join("bosco.json")).unwrap(),
        before
    );
}

// A write that names no revision is malformed rather than a silent zero, so a client cannot wipe
// a document by forgetting a field.
#[tokio::test]
async fn a_write_without_a_revision_is_malformed() {
    let home = Home::new("http://127.0.0.1:9/v1").await;
    let cookie = home.cookie().await;
    let response = home
        .owner(
            &cookie,
            "POST",
            "/api/v1/admin/catalogue",
            Some(json!({"catalogue": catalogue("http://127.0.0.1:9/v1")})),
        )
        .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let write = home.engine.admin_state().unwrap();
    assert!(
        !write.models.is_empty(),
        "the imported catalogue holds the file's models"
    );
}

// Given an owner's home with a stored named secret, invalid secret writes, bearer calls, and a
//   Telegram file whose settings are read then written at the revision read
// When the owner tries each route
// Then invalid names and values change nothing and echo no value, the bearer gets 403, the
//   settings write at the old revision gets 409 leaving the file as saved, and the other fields
//   of telegram.json survive
#[tokio::test]
async fn secret_and_settings_writes_hold_their_files_and_revisions() {
    let home = Home::new("http://127.0.0.1:9/v1").await;
    let cookie = home.cookie().await;
    let config = home.dirs().config_dir.clone();
    let store = config.join(assistant::vault::FILE);
    let secrets = "/api/v1/admin/secrets";
    let name = format!("{secrets}/{}", "a".repeat(40));
    let secret = "é".repeat(2048);
    let stored = home
        .owner(&cookie, "PUT", &name, Some(json!({"value": secret})))
        .await;
    assert_eq!(stored.status(), StatusCode::NO_CONTENT);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&store).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    let before = std::fs::read(&store).unwrap();
    for (path, invalid) in [
        ("..", "a".to_owned()),
        ("x%2Fy", "a".to_owned()),
        ("%EF%BC%8F", "a".to_owned()),
        ("a", String::new()),
        ("a", format!("{secret}x")),
    ] {
        let response = home
            .owner(
                &cookie,
                "PUT",
                &format!("{secrets}/{path}"),
                Some(json!({"value": invalid})),
            )
            .await;
        assert!(response.status().is_client_error(), "{path}");
        let answer = body(response).await;
        assert!(!answer.to_string().contains(&secret), "{answer}");
        assert_eq!(std::fs::read(&store).unwrap(), before, "{path}");
    }
    assert_eq!(
        home.bearer("GET", secrets, None).await.status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        home.bearer("DELETE", &name, None).await.status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(std::fs::read(&store).unwrap(), before);

    let settings = "/api/v1/admin/settings";
    let telegram = config.join("telegram.json");
    std::fs::write(&telegram, r#"{"owner_user_id":7,"chat_id":7}"#).unwrap();
    let mut document = body(home.read(&cookie, settings).await).await;
    assert!(!document.to_string().contains(&secret));
    document.as_object_mut().unwrap().remove("applies");
    document["telegram"]["quiet_start"] = json!("00:01");
    assert_eq!(
        home.owner(&cookie, "PUT", settings, Some(document.clone()))
            .await
            .status(),
        StatusCode::OK
    );
    let saved = std::fs::read(&telegram).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&saved).unwrap()["chat_id"],
        json!(7)
    );
    assert_eq!(
        home.owner(&cookie, "PUT", settings, Some(document))
            .await
            .status(),
        StatusCode::CONFLICT
    );
    assert_eq!(std::fs::read(&telegram).unwrap(), saved);
}

// Given a home and a settings document read from the route
// When the read document is written back as is, then written with an invalid bound
// Then the read document is accepted and the invalid write is refused as 400
#[tokio::test]
async fn settings_accept_the_document_read_and_refuse_invalid_fields_as_bad_request() {
    let home = Home::new("http://127.0.0.1:9/v1").await;
    let cookie = home.cookie().await;
    let settings = "/api/v1/admin/settings";
    let mut document = body(home.read(&cookie, settings).await).await;
    let same = home
        .owner(&cookie, "PUT", settings, Some(document.clone()))
        .await;
    assert_eq!(same.status(), StatusCode::OK);
    document.as_object_mut().unwrap().remove("applies");
    document["auto_tasks"]["per_hour"] = json!(0);
    let bad = home.owner(&cookie, "PUT", settings, Some(document)).await;
    assert_eq!(bad.status(), StatusCode::BAD_REQUEST);
}

// Given a home with a stored secret, then its vault key replaced by another and removed
// When the owner lists, stores and deletes secrets over the admin routes
// Then the list reports the locked state and still shows the name (never a value), while
//   storing and deleting answer 409 vault_locked and change nothing
#[tokio::test]
async fn a_locked_vault_refuses_secret_writes_with_409_and_reports_its_state() {
    let home = Home::new("http://127.0.0.1:9/v1").await;
    let cookie = home.cookie().await;
    let config = home.dirs().config_dir.clone();
    let put = home
        .owner(
            &cookie,
            "PUT",
            "/api/v1/admin/secrets/gateway_token",
            Some(json!({"value": "first-secret-value"})),
        )
        .await;
    assert_eq!(put.status(), StatusCode::NO_CONTENT);

    vault_support::write_key(&home.key_path(), 0x32);
    let listed = body(home.read(&cookie, "/api/v1/admin/secrets").await).await;
    assert_eq!(listed["state"], json!("locked:key_wrong"));
    assert_eq!(listed["items"][0]["name"], json!("gateway_token"));
    assert!(!listed.to_string().contains("first-secret-value"));
    let refused = home
        .owner(
            &cookie,
            "PUT",
            "/api/v1/admin/secrets/other",
            Some(json!({"value": "second-secret-value"})),
        )
        .await;
    assert_eq!(refused.status(), StatusCode::CONFLICT);
    let problem = body(refused).await;
    assert_eq!(problem["code"], json!("vault_locked"), "{problem}");
    assert!(!problem.to_string().contains("second-secret-value"));
    let refused = home
        .owner(
            &cookie,
            "DELETE",
            "/api/v1/admin/secrets/gateway_token",
            None,
        )
        .await;
    assert_eq!(refused.status(), StatusCode::CONFLICT);
    assert_eq!(body(refused).await["code"], json!("vault_locked"));

    std::fs::remove_file(home.key_path()).unwrap();
    let listed = body(home.read(&cookie, "/api/v1/admin/secrets").await).await;
    assert_eq!(listed["state"], json!("locked:key_missing"));
    assert_eq!(listed["items"].as_array().unwrap().len(), 1);
    let refused = home
        .owner(
            &cookie,
            "PUT",
            "/api/v1/admin/secrets/other",
            Some(json!({"value": "third-secret-value"})),
        )
        .await;
    assert_eq!(refused.status(), StatusCode::CONFLICT);
    assert_eq!(body(refused).await["code"], json!("vault_locked"));
    let refused = home
        .owner(
            &cookie,
            "DELETE",
            "/api/v1/admin/secrets/gateway_token",
            None,
        )
        .await;
    assert_eq!(refused.status(), StatusCode::CONFLICT);
    assert_eq!(body(refused).await["code"], json!("vault_locked"));
    assert!(assistant::secrets::get(&config, "gateway_token").is_err());
}

fn decision_test_path(alias: &str) -> String {
    format!(
        "/api/v1/admin/models/{}/decision-test",
        alias.replace('/', "%2F")
    )
}

/// A home with a stored key and a scripted System One endpoint answering `choice`.
async fn decision_home(provider: &MockServer, key: bool) -> (Home, String) {
    let home = Home::new(&provider.uri()).await;
    let cookie = home.cookie().await;
    if key {
        let stored = home
            .owner(
                &cookie,
                "POST",
                "/api/v1/admin/providers/local/key",
                Some(json!({"api_key": "sk-decision-test-secret"})),
            )
            .await;
        assert_eq!(stored.status(), StatusCode::OK);
    }
    (home, cookie)
}

fn decision_answer(choice: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({"answers": {"decision": {
        "type": "choice", "choice": choice,
        "probabilities": {"yes": 0.9, "no": 0.05, "unsure": 0.05}, "confidence": 0.9
    }}}))
}

async fn decision_test(home: &Home, cookie: &str, alias: &str) -> Value {
    let response = home
        .owner(cookie, "POST", &decision_test_path(alias), None)
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let answer = body(response).await;
    let text = answer.to_string();
    assert!(!text.contains("sk-decision-test-secret"), "{text}");
    assert!(!text.contains("PROVIDER-RAW-TEXT"), "{text}");
    assert_eq!(answer["alias"], alias);
    assert!(answer["elapsed_ms"].is_u64(), "{text}");
    answer
}

#[tokio::test]
async fn a_saved_decision_model_is_tested_with_one_fixed_question() {
    let provider = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/systemone"))
        .respond_with(decision_answer("yes"))
        .expect(1)
        .mount(&provider)
        .await;
    let (home, cookie) = decision_home(&provider, true).await;
    let answer = decision_test(&home, &cookie, DECISION).await;
    assert_eq!(answer["ok"], true);
    assert_eq!(answer.get("reason"), None);
    let sent: Value =
        serde_json::from_slice(&provider.received_requests().await.unwrap()[0].body).unwrap();
    assert_eq!(sent["model"], "openrouter/typesafe/jev-1.14");
    assert_eq!(sent["state"], "{}");
}

#[tokio::test]
async fn a_decision_test_names_why_it_failed_without_the_providers_words() {
    for (template, reason) in [
        (decision_answer("no"), "wrong_answer"),
        (decision_answer("unsure"), "wrong_answer"),
        (
            ResponseTemplate::new(200).set_body_string("PROVIDER-RAW-TEXT"),
            "invalid_answer",
        ),
        (
            ResponseTemplate::new(500).set_body_string("PROVIDER-RAW-TEXT"),
            "provider_unavailable",
        ),
        (
            ResponseTemplate::new(400).set_body_string("PROVIDER-RAW-TEXT"),
            "provider_unavailable",
        ),
    ] {
        let provider = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/systemone"))
            .respond_with(template)
            .mount(&provider)
            .await;
        let (home, cookie) = decision_home(&provider, true).await;
        let answer = decision_test(&home, &cookie, DECISION).await;
        assert_eq!(answer["ok"], false, "{reason}");
        assert_eq!(answer["reason"], reason);
    }
}

#[tokio::test]
async fn a_decision_test_that_cannot_be_sent_calls_nothing() {
    let provider = MockServer::start().await;
    let (home, cookie) = decision_home(&provider, false).await;
    for (alias, reason) in [
        ("local/absent", "unknown_alias"),
        ("local/probe", "not_decision_model"),
        (DECISION, "no_key"),
    ] {
        let answer = decision_test(&home, &cookie, alias).await;
        assert_eq!(answer["ok"], false, "{alias}");
        assert_eq!(answer["reason"], reason, "{alias}");
    }
    let state = body(home.read(&cookie, "/api/v1/admin").await).await;
    let off = home
        .owner(
            &cookie,
            "POST",
            "/api/v1/admin/catalogue",
            Some(json!({"revision": state["revision"], "catalogue": {"version": 1,
                "providers": {"local": {"base_url": provider.uri(), "api_key_env": "ADMIN_TEST_KEY"}},
                "models": [
                    {"provider": "local", "model": "probe", "api": "chat"},
                    {"provider": "local", "model": "openrouter/typesafe/jev-1.14",
                     "api": "systemone", "enabled": false}
                ]}})),
        )
        .await;
    assert_eq!(off.status(), StatusCode::OK);
    let answer = decision_test(&home, &cookie, DECISION).await;
    assert_eq!(answer["reason"], "disabled");
    assert!(provider.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn only_one_decision_test_runs_at_a_time_and_only_the_owner_may_ask() {
    let provider = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/systemone"))
        .respond_with(decision_answer("yes").set_delay(std::time::Duration::from_millis(600)))
        .expect(2)
        .mount(&provider)
        .await;
    let (home, cookie) = decision_home(&provider, true).await;
    let target = decision_test_path(DECISION);
    let (first, second) = tokio::join!(home.owner(&cookie, "POST", &target, None), async {
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        home.owner(&cookie, "POST", &target, None).await
    });
    assert_eq!(first.status(), StatusCode::OK);
    assert_eq!(second.status(), StatusCode::CONFLICT);
    assert_eq!(body(second).await["code"], "test_running");
    // The slot is free again once the first one has answered.
    assert_eq!(
        decision_test(&home, &cookie, DECISION).await["ok"],
        json!(true)
    );

    let bearer = home
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(&target)
                .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bearer.status(), StatusCode::FORBIDDEN);
}

// The sentence the page shows when the built-in model is missing from the catalogue rests on this.
#[tokio::test]
async fn an_unavailable_default_decision_model_refuses_proposals_until_one_is_chosen() {
    let home = Home::deciding("http://127.0.0.1:9").await;
    let mut definition = decision_workflow("unnamed", DECISION, None);
    definition["steps"][0]
        .as_object_mut()
        .unwrap()
        .remove("model");
    let bytes = serde_json::to_vec(&definition).unwrap();
    let refused = home.engine.propose_workflow(bytes.clone()).await;
    let text = format!("{refused:?}");
    assert!(text.contains("unavailable_model"), "{text}");

    let cookie = home.cookie().await;
    let state = body(home.read(&cookie, "/api/v1/admin").await).await;
    let chosen = home
        .owner(
            &cookie,
            "POST",
            "/api/v1/admin/assignments",
            Some(json!({"revision": state["revision"], "assignments": {
                "version": 1, "agents": {}, "workflow_decision": DECISION}})),
        )
        .await;
    assert_eq!(chosen.status(), StatusCode::OK);
    let accepted = home.engine.propose_workflow(bytes).await;
    let text = format!("{accepted:?}");
    assert!(!text.contains("unavailable_model"), "{text}");
}

const CONVERSATIONS: &str = "/api/v1/admin/conversations";

fn config_json(home: &Home) -> Value {
    serde_json::from_slice(&std::fs::read(home.dirs().config_dir.join("config.json")).unwrap())
        .unwrap()
}

async fn put_conversations(
    home: &Home,
    cookie: &str,
    review: Value,
    writer: Value,
    chunk_tokens: Value,
    confirm: bool,
) -> Response {
    let revision = body(home.read(cookie, CONVERSATIONS).await).await["revision"].clone();
    home.owner(
        cookie,
        "PUT",
        CONVERSATIONS,
        Some(
            json!({"revision": revision, "review": review, "compaction_writer": writer,
                    "chunk_tokens": chunk_tokens, "confirm_review": confirm}),
        ),
    )
    .await
}

// Given a config.json that sets no conversation setting
// When the owner reads them
// Then each is the harness's default, marked unset, and only the owner may read
#[tokio::test]
async fn conversation_settings_default_to_the_harness_values() {
    let home = Home::new("http://127.0.0.1:9/v1").await;
    let response = home.read(&home.cookie().await, CONVERSATIONS).await;
    assert_eq!(response.status(), StatusCode::OK);
    let state = body(response).await;
    assert_eq!(state["review"], "on");
    assert_eq!(state["compaction_writer"], "metacognition");
    assert_eq!(state["chunk_tokens"], 64_000);
    assert_eq!(state["set"], json!([]));
    assert_eq!(
        state["defaults"],
        json!({"review": "on", "compaction_writer": "metacognition", "chunk_tokens": 64000})
    );
    assert_eq!(state["metacognition_assigned"], false);
    assert_eq!(state["applies"], "new_conversations");
    assert_eq!(
        home.bearer("GET", CONVERSATIONS, None).await.status(),
        StatusCode::FORBIDDEN
    );
}

// Given a config.json holding keys of other clients and of the administration
// When the owner saves conversation settings, then returns them to their defaults
// Then only those keys change, and a null removes the key
#[tokio::test]
async fn a_saved_conversation_setting_keeps_every_other_key_and_null_restores_the_default() {
    let home = Home::new("http://127.0.0.1:9/v1").await;
    let cookie = home.cookie().await;
    let before = config_json(&home);
    let response = put_conversations(
        &home,
        &cookie,
        json!("shadow"),
        json!("session"),
        json!(32000),
        false,
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let state = body(response).await;
    assert_eq!(
        state["set"],
        json!(["review", "compaction_writer", "chunk_tokens"])
    );
    let file = config_json(&home);
    assert_eq!(file["permissions"]["review"], "shadow");
    assert_eq!(file["compaction"]["writer"], "session");
    assert_eq!(file["compaction"]["chunk_tokens"], 32000);
    assert_eq!(file["agents"], before["agents"]);
    assert_eq!(file["tui"], before["tui"]);
    let response =
        put_conversations(&home, &cookie, Value::Null, Value::Null, Value::Null, true).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body(response).await["set"], json!([]));
    assert!(config_json(&home)["permissions"].get("review").is_none());
}

// Given values the harness refuses, a stale revision, or a caller that is not the owner's page
// When a save is sent
// Then it is refused and config.json keeps its bytes
#[tokio::test]
async fn a_refused_conversation_save_leaves_the_file_untouched() {
    let home = Home::new("http://127.0.0.1:9/v1").await;
    let cookie = home.cookie().await;
    let path = home.dirs().config_dir.join("config.json");
    let bytes = std::fs::read(&path).unwrap();
    for (review, writer, chunk, at) in [
        (json!("never"), Value::Null, Value::Null, "/review"),
        (Value::Null, json!("me"), Value::Null, "/compaction_writer"),
        (Value::Null, Value::Null, json!(0), "/chunk_tokens"),
    ] {
        let response = put_conversations(&home, &cookie, review, writer, chunk, true).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{at}");
        let problem = body(response).await;
        assert_eq!(problem["code"], "invalid");
        assert_eq!(problem["errors"][0]["path"], at);
    }
    let stale = json!({"revision": "absent", "review": "shadow", "compaction_writer": null,
                       "chunk_tokens": null, "confirm_review": false});
    let response = home
        .owner(&cookie, "PUT", CONVERSATIONS, Some(stale.clone()))
        .await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(body(response).await["code"], "settings_changed");
    assert_eq!(
        home.bearer("PUT", CONVERSATIONS, Some(stale))
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
}

// Given the permission review left at its default
// When a save turns it off, or later back on
// Then each needs the owner's confirmation; shadow, which never answers a question, does not
#[tokio::test]
async fn switching_the_review_off_or_on_needs_a_confirmation() {
    let home = Home::new("http://127.0.0.1:9/v1").await;
    let cookie = home.cookie().await;
    for (review, needs) in [(json!("off"), true), (json!("shadow"), false)] {
        let response = put_conversations(
            &home,
            &cookie,
            review.clone(),
            Value::Null,
            Value::Null,
            false,
        )
        .await;
        if needs {
            assert_eq!(response.status(), StatusCode::CONFLICT, "{review}");
            assert_eq!(body(response).await["code"], "confirmation_required");
            assert!(config_json(&home).get("permissions").is_none());
        } else {
            assert_eq!(response.status(), StatusCode::OK, "{review}");
        }
    }
    // Back to the default `on`: a model may allow a call again.
    let response =
        put_conversations(&home, &cookie, Value::Null, Value::Null, Value::Null, false).await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(config_json(&home)["permissions"]["review"], "shadow");
}

// Given conversation settings saved in the shared config.json
// When the administration reads its state and then saves assignments
// Then its files are still in sync and the conversation settings survive
#[tokio::test]
async fn conversation_settings_and_assignments_share_config_json_without_conflict() {
    let home = Home::new("http://127.0.0.1:9/v1").await;
    let cookie = home.cookie().await;
    let response = put_conversations(
        &home,
        &cookie,
        json!("shadow"),
        Value::Null,
        json!(32000),
        false,
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let admin = body(home.read(&cookie, "/api/v1/admin").await).await;
    assert_eq!(admin["files_in_sync"], true);
    let response = home
        .owner(
            &cookie,
            "POST",
            "/api/v1/admin/assignments",
            Some(json!({"revision": admin["revision"], "assignments": {
                "version": 1, "default_agent": "assistant",
                "agents": {"assistant": {"model": "local/replacement"}}, "layers": {}
            }})),
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let file = config_json(&home);
    assert_eq!(file["permissions"]["review"], "shadow");
    assert_eq!(file["compaction"]["chunk_tokens"], 32000);
}

// Given another writer holding the settings lock
// When the administration materialises its documents
// Then it waits for the lock
#[test]
fn the_administration_writes_config_json_under_the_settings_lock() {
    use assistant_engine::ports::admin::AdminEnvironment;
    let root = tempfile::tempdir().unwrap();
    let dirs = AssistantDirs::under(root.path()).unwrap();
    dirs.create().unwrap();
    let admin = HostAdmin::new(
        dirs.config_dir.clone(),
        dirs.models_path(),
        dirs.personas_dir.clone(),
        Roster::builtin(),
        BTreeMap::new(),
    );
    let lock = withnav_harness::settings::lock(&dirs.config_dir).unwrap();
    let (done, finished) = std::sync::mpsc::channel();
    let thread = std::thread::spawn(move || {
        let catalogue = json!({"providers": {}, "models": {}});
        let _ = admin.install_documents(&catalogue, &json!({}));
        done.send(()).unwrap();
    });
    assert!(
        finished
            .recv_timeout(std::time::Duration::from_millis(300))
            .is_err()
    );
    drop(lock);
    finished
        .recv_timeout(std::time::Duration::from_secs(10))
        .unwrap();
    thread.join().unwrap();
}

// Given an administration save followed by a conversation setting
// When the save is rolled back
// Then the assignments return and the later setting is kept
#[test]
fn rolling_back_a_save_keeps_a_setting_written_after_it() {
    use assistant_engine::ports::admin::AdminEnvironment;
    let root = tempfile::tempdir().unwrap();
    let dirs = AssistantDirs::under(root.path()).unwrap();
    dirs.create().unwrap();
    let path = dirs.config_dir.join("config.json");
    std::fs::write(&path, r#"{"default_agent":"assistant","tui":{}}"#).unwrap();
    let admin = HostAdmin::new(
        dirs.config_dir.clone(),
        dirs.models_path(),
        dirs.personas_dir.clone(),
        Roster::builtin(),
        BTreeMap::new(),
    );
    let previous = admin
        .install_documents(
            &json!({"providers": {}, "models": {}}),
            &json!({"default_agent": "coordinator"}),
        )
        .unwrap();
    withnav_harness::settings::update::<_, withnav_harness::settings::SettingsError>(
        &dirs.config_dir,
        |settings, _| {
            settings.set_dotted("permissions.review", json!("shadow"));
            Ok(())
        },
    )
    .unwrap();
    admin.restore_documents(&previous).unwrap();
    let file: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(file["default_agent"], "assistant");
    assert_eq!(file["permissions"]["review"], "shadow");
}

// Given a home that never saved the retention setting, with one run finished 31 days ago and one
//   10 days ago
// When the bearer asks, the owner reads it, saves out of bounds, malformed, shorter without and
//   with his agreement, and at a revision already used
// Then only the owner is served; the default is 30 days, on; the bad saves are refused naming the
//   reason; a shorter duration is refused with the number of runs until it is confirmed; and the
//   last purge and the erased runs are shown, the runs still served and marked
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retention_is_read_and_saved_by_the_owner_with_a_confirmation_when_shorter() {
    let home = Home::new("http://127.0.0.1:9/v1").await;
    let cookie = home.cookie().await;
    let path = "/api/v1/admin/retention";
    assert_eq!(
        home.bearer("GET", path, None).await.status(),
        StatusCode::FORBIDDEN
    );
    let read = async || body(home.read(&cookie, path).await).await;
    assert_eq!(
        read().await,
        json!({"revision": 0, "enabled": true, "days": 30, "last_purge": null, "erased_runs": 0,
               "suspended": null})
    );
    let Proposal::Proposed { card, .. } = home
        .engine
        .propose_workflow(
            json!({
                "lang": 1, "kind": "workflow", "id": "classe", "persona": "budget",
                "mode": "parallel", "sensitivity": "private", "inputs": [], "subscribe": [],
                "limits": {"allowance_s": 60},
                "callable": {"description": "Renvoie sa référence.", "allow": ["coordinator"],
                    "input": {"type": "object", "required": ["reference"],
                              "properties": {"reference": {"type": "string"}}}},
                "outputs": {"echo": {"type": "string"}},
                "steps": [{"id": "reply", "output": {"echo": "event.payload.reference"}}]
            })
            .to_string()
            .into_bytes(),
        )
        .await
        .unwrap()
    else {
        panic!("the workflow is refused");
    };
    home.engine
        .answer_card(&card.id, &card.binding, "approve", Surface::Web)
        .await
        .unwrap();
    let day = std::time::Duration::from_secs(24 * 60 * 60);
    let mut runs = Vec::new();
    let mut erased = 0;
    for (request, then) in [("old", 21), ("recent", 10)] {
        let WorkflowCall::Admitted { run_id } = home
            .engine
            .call_workflow("coordinator", request, "classe", json!({"reference": "R"}))
            .await
            .unwrap()
        else {
            panic!("the call is refused");
        };
        home.engine.drain_runs().await.unwrap();
        runs.push(run_id);
        // Days as an engine that keeps running lives them, with its daily purge.
        for _ in 0..then {
            home.clock.advance(day);
            erased += home.engine.purge_finished_runs().await.unwrap();
        }
    }
    assert_eq!(erased, 1);
    let state = read().await;
    assert_eq!(state["last_purge"]["runs"], 1);
    assert!(state["last_purge"]["at"].is_string());
    let old = body(
        home.read(&cookie, &format!("/api/v1/runs/{}", runs[0]))
            .await,
    )
    .await;
    assert!(old["detail_erased_at"].is_string(), "{old}");
    assert_eq!(old["state"], "succeeded");
    let recent = body(
        home.read(&cookie, &format!("/api/v1/runs/{}", runs[1]))
            .await,
    )
    .await;
    assert!(recent.get("detail_erased_at").is_none(), "{recent}");

    let save = async |document: Value| {
        let response = home.owner(&cookie, "PUT", path, Some(document)).await;
        (response.status(), body(response).await)
    };
    let (status, refused) = save(json!({"revision": 0, "enabled": true, "days": 0})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(refused["errors"][0]["path"], "/days");
    let (status, refused) = save(json!({"revision": 0, "enabled": true})).await;
    assert_eq!(
        (status, refused["code"].as_str()),
        (StatusCode::BAD_REQUEST, Some("malformed"))
    );
    let (status, refused) = save(json!({"revision": 0, "enabled": true, "days": 5})).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(refused["code"], "retention_unconfirmed");
    assert_eq!(refused["errors"][0]["message"], "1");
    assert_eq!(read().await["revision"], 0);
    let confirmed = json!({"revision": 0, "enabled": true, "days": 5, "confirmed_runs": 1});
    let (status, saved) = save(confirmed.clone()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        (saved["revision"].as_u64(), saved["days"].as_u64()),
        (Some(1), Some(5))
    );
    let (status, stale) = save(confirmed).await;
    assert_eq!(
        (status, stale["code"].as_str()),
        (StatusCode::CONFLICT, Some("settings_changed"))
    );

    // The machine's date jumps a year ahead: suspended until the owner confirms the date shown.
    let resume = async |document: Value| {
        let response = home
            .owner(&cookie, "POST", &format!("{path}/resume"), Some(document))
            .await;
        (response.status(), body(response).await)
    };
    home.clock.advance(365 * day);
    assert_eq!(home.engine.purge_finished_runs().await.unwrap(), 0);
    let state = read().await;
    let shown = state["suspended"].clone();
    for date in ["since", "trusted_at", "clock_at"] {
        assert!(shown[date].is_string(), "{state}");
    }
    let (status, refused) = resume(json!({"clock_at": shown["trusted_at"]})).await;
    assert_eq!(
        (status, refused["code"].as_str()),
        (StatusCode::CONFLICT, Some("clock_moved"))
    );
    for bad in [json!({"clock_at": "demain"}), json!({})] {
        assert_eq!(resume(bad).await.0, StatusCode::BAD_REQUEST);
    }
    assert_eq!(read().await["erased_runs"], 1);
    let (status, resumed) = resume(json!({"clock_at": shown["clock_at"]})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(resumed["suspended"], json!(null));
    assert_eq!(home.engine.purge_finished_runs().await.unwrap(), 1);
}

// Given a chunk size too small to hold one full tool result
// When the page saves it, then when a hand-written file already holds one
// Then a new low value is refused, and the existing one is shown and kept by other saves
#[tokio::test]
async fn a_chunk_size_below_the_floor_is_refused_unless_the_file_already_holds_it() {
    let home = Home::new("http://127.0.0.1:9/v1").await;
    let cookie = home.cookie().await;
    let save = |chunk: u64| {
        put_conversations(
            &home,
            &cookie,
            Value::Null,
            Value::Null,
            json!(chunk),
            false,
        )
    };
    let response = save(19_999).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(body(response).await["errors"][0]["path"], "/chunk_tokens");
    assert!(config_json(&home).get("compaction").is_none());
    assert_eq!(save(20_000).await.status(), StatusCode::OK);
    let path = home.dirs().config_dir.join("config.json");
    std::fs::write(&path, r#"{"compaction":{"chunk_tokens":1}}"#).unwrap();
    let state = body(home.read(&cookie, CONVERSATIONS).await).await;
    assert_eq!(
        (&state["chunk_tokens"], &state["chunk_tokens_min"]),
        (&json!(1), &json!(20_000))
    );
    let response = put_conversations(
        &home,
        &cookie,
        json!("shadow"),
        Value::Null,
        json!(1),
        false,
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let response = put_conversations(
        &home,
        &cookie,
        json!("shadow"),
        Value::Null,
        json!(2),
        false,
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

/// A workflow of Budget's woken every day at 14:00 in `timezone`.
fn daily_workflow(id: &str, timezone: &str) -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "clock.cron@1", "expression": "0 14 * * *", "timezone": timezone}],
        "limits": {"allowance_s": 60},
        "outputs": {"seen": {"type": "boolean"}},
        "steps": [{"id": "seen", "output": {"seen": "True"}}]
    })
}

// Given a home whose owner chose no zone, with active schedules in Europe/Paris and Asia/Tokyo
// When the owner reads the setting, chooses Asia/Tokyo, then writes at a moved revision, an
//   unknown name, and the other settings
// Then Europe/Paris shows first; the choice applies at once, is written in bosco.json and
//   names the workflows that keep another zone; refused writes change nothing; saving the other
//   settings keeps the zone
#[tokio::test]
async fn the_owner_chooses_a_time_zone_that_applies_at_once() {
    const PATH: &str = "/api/v1/admin/timezone";
    let home = Home::new("http://127.0.0.1:9/v1").await;
    let cookie = home.cookie().await;
    for (id, zone) in [("paris", "Europe/Paris"), ("tokyo", "Asia/Tokyo")] {
        let bytes = serde_json::to_vec(&daily_workflow(id, zone)).unwrap();
        let Proposal::Proposed { card, .. } = home.engine.propose_workflow(bytes).await.unwrap()
        else {
            panic!("{id} is refused");
        };
        home.engine
            .answer_card(&card.id, &card.binding, "approve", Surface::Web)
            .await
            .unwrap();
    }

    let first = home.read(&cookie, PATH).await;
    assert_eq!(first.status(), StatusCode::OK);
    let first = body(first).await;
    assert_eq!(first["timezone"], "Europe/Paris");
    assert_eq!(
        first["differing"],
        json!([{"id": "tokyo", "timezone": "Asia/Tokyo"}])
    );
    let zones = first["zones"].as_array().unwrap();
    assert!(zones.contains(&json!({"name": "Asia/Tokyo", "offset_minutes": 540})));
    assert!(!zones.iter().any(|zone| zone["name"] == "US/Eastern"));
    let settings = body(home.read(&cookie, "/api/v1/admin/settings").await).await;

    let saved = home
        .owner(
            &cookie,
            "PUT",
            PATH,
            Some(json!({"revision": first["revision"], "timezone": "Asia/Tokyo"})),
        )
        .await;
    assert_eq!(saved.status(), StatusCode::OK);
    let saved = body(saved).await;
    assert_eq!(saved["timezone"], "Asia/Tokyo");
    assert_eq!(
        saved["differing"],
        json!([{"id": "paris", "timezone": "Europe/Paris"}])
    );
    assert_ne!(saved["revision"], first["revision"]);
    assert_eq!(home.engine.owner_zone().0, "Asia/Tokyo");
    let file = home.dirs().config_dir.join("bosco.json");
    let written = std::fs::read(&file).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&written).unwrap()["timezone"],
        "Asia/Tokyo"
    );
    home.dirs().configured().expect("the next start reads it");

    for (payload, status, code) in [
        (
            json!({"revision": first["revision"], "timezone": "UTC"}),
            StatusCode::CONFLICT,
            "settings_changed",
        ),
        (
            json!({"revision": saved["revision"], "timezone": "US/Eastern"}),
            StatusCode::BAD_REQUEST,
            "invalid",
        ),
    ] {
        let refused = home.owner(&cookie, "PUT", PATH, Some(payload)).await;
        assert_eq!(refused.status(), status);
        assert_eq!(body(refused).await["code"], code);
        assert_eq!(std::fs::read(&file).unwrap(), written);
        assert_eq!(home.engine.owner_zone().0, "Asia/Tokyo");
    }
    let bearer = home.bearer("GET", PATH, None).await;
    assert_eq!(bearer.status(), StatusCode::FORBIDDEN);
    assert_eq!(body(bearer).await["code"], "owner_only");

    // The other settings share the file: their earlier revision is stale now.
    let current = body(home.read(&cookie, "/api/v1/admin/settings").await).await;
    assert_ne!(current["revision"], settings["revision"]);
    let kept = home
        .owner(
            &cookie,
            "PUT",
            "/api/v1/admin/settings",
            Some(json!({
                "revision": current["revision"],
                "telegram": null,
                "auto_tasks": {"per_persona": 2, "total": 5, "per_hour": 9}
            })),
        )
        .await;
    assert_eq!(kept.status(), StatusCode::OK);
    assert_eq!(
        body(home.read(&cookie, PATH).await).await["timezone"],
        "Asia/Tokyo"
    );
}
