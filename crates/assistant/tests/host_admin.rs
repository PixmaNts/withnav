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
use assistant_engine::Engine;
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

const TOKEN: &str = "0123456789abcdef0123456789abcdef";
const ORIGIN: &str = "http://127.0.0.1:8711";

struct Home {
    root: tempfile::TempDir,
    app: axum::Router,
    engine: Engine,
}

impl Home {
    /// A home whose files already name one connection, and whose engine has adopted them.
    async fn new(api: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let dirs = AssistantDirs::under(root.path()).unwrap();
        dirs.create().unwrap();
        let models = json!({
            "providers": {"local": {"base_url": api, "api_key_env": "ADMIN_TEST_KEY"}},
            "models": {
                "local/probe": {"provider": "local", "model": "probe", "api": "chat",
                                "supports_tools": true, "context_window": 32000,
                                "max_output_tokens": 4000},
                "local/openrouter/typesafe/jev-1.14": {
                    "provider": "local", "model": "openrouter/typesafe/jev-1.14", "api": "systemone"
                }
            }
        });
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
        let engine = Engine::open(dirs.engine_db()).unwrap();
        engine.set_personas(["coordinator", "budget"]);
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
            app: router(state),
            engine,
        }
    }

    fn dirs(&self) -> AssistantDirs {
        AssistantDirs::under(self.root.path()).unwrap()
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
        ["local/openrouter/typesafe/jev-1.14", "local/probe"],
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
    assert_eq!(answer["items"].as_array().unwrap().len(), 1);
    assert_eq!(answer["items"][0]["name"], json!("gateway_token"));
    assert!(
        answer["items"][0]["set_at"]
            .as_str()
            .is_some_and(|at| !at.is_empty()),
        "{answer}"
    );
    assert!(!answer.to_string().contains(FIRST));

    let path = home.dirs().config_dir.join("secrets.json");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            mode, 0o600,
            "the secret store is readable by its owner alone"
        );
    }
    assert!(std::fs::read_to_string(&path).unwrap().contains(FIRST));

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
    assert!(stored.contains(SECOND) && !stored.contains(FIRST));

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
