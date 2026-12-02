//! The HTTP views of the agent and layer assignments, through the server's routes: status codes,
//! the JSON shape and what never leaks into it (endpoint URLs, credentials, raw catalogue keys).
//! The assignment rules themselves are tested beside them in the harness.

use std::path::Path;

use crate::provider::assignments::Layer;
use crate::provider::config::load_models;
use crate::session::store::{AgentOverride, AgentVariantOverride};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

#[tokio::test]
async fn current_pinned_override_survives_catalog_model_and_variant_removal_live_and_stopped() {
    let (root, state) = fixture(json!({"agents":{"build":{"model":"mock/combo/chat"}}}));
    crate::provider::auth::set_key(&state.config().config_dir, "mock", "test").unwrap();
    let id = state
        .create_session_with(
            root.path(),
            Some("mock/combo/chat"),
            false,
            crate::session::VariantChoice::Exact("low".into()),
            None,
        )
        .await
        .unwrap();
    let path = state.config().models_path.as_ref().unwrap();
    let mut catalog: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    catalog["models"]
        .as_object_mut()
        .unwrap()
        .retain(|_, model| model["model"] != "combo/chat");
    catalog["models"]["mock/replacement"] =
        json!({"provider":"mock","model":"replacement","context_window":128000});
    std::fs::write(path, catalog.to_string()).unwrap();
    std::fs::write(
        state.config().config_dir.join("config.json"),
        json!({"agents":{"build":{"model":"mock/replacement"}}}).to_string(),
    )
    .unwrap();
    for stopped in [false, true] {
        if stopped {
            state.close_session(id).await.unwrap();
        }
        let (status, body) = get(&state, root.path(), "agents", &format!("&session_id={id}")).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let build = body["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["id"] == "build")
            .unwrap();
        assert_eq!(build["effective"]["model"], "mock/combo/chat");
        assert_eq!(build["effective"]["variant"], "low");
        assert_eq!(build["effective"]["source"], "override");
    }
}

#[tokio::test]
async fn pinned_selection_survives_model_removal_without_retargeting_config_live_and_stopped() {
    for overridden in [false, true] {
        let settings = json!({"agents":{"build":{"model":"mock/combo/chat","variant":"low"}}});
        let (root, state) = fixture(settings.clone());
        crate::provider::auth::set_key(&state.config().config_dir, "mock", "test-only-secret")
            .unwrap();
        let id = state
            .create_session_with(
                root.path(),
                overridden.then_some("mock/combo/chat"),
                false,
                if overridden {
                    crate::session::VariantChoice::Exact("low".into())
                } else {
                    crate::session::VariantChoice::Default
                },
                None,
            )
            .await
            .unwrap();
        state
            .history()
            .update_agent_override(
                id,
                "lux",
                AgentOverride {
                    model: Some("mock/combo/chat".into()),
                    variant: AgentVariantOverride::Named("low".into()),
                },
            )
            .await
            .unwrap();
        let path = state.config().models_path.as_ref().unwrap();
        let mut catalog: Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        catalog["models"]
            .as_object_mut()
            .unwrap()
            .retain(|_, model| model["model"] != "combo/chat");
        std::fs::write(path, catalog.to_string()).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(
                &std::fs::read_to_string(state.config().config_dir.join("config.json")).unwrap()
            )
            .unwrap(),
            settings
        );
        for stopped in [false, true] {
            if stopped {
                state.close_session(id).await.unwrap();
            }
            let (status, body) =
                get(&state, root.path(), "agents", &format!("&session_id={id}")).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            let build = agent(&body, "build");
            assert!(build["assignment"].is_null());
            assert_eq!(build["effective"]["model"], "mock/combo/chat");
            assert_eq!(build["effective"]["variant"], "low");
            let source = if overridden { "override" } else { "config" };
            assert_eq!(build["effective"]["source"], source);
            assert_eq!(build["effective"]["variant_source"], source);
            assert!(
                build["warning"]
                    .as_str()
                    .unwrap()
                    .contains("mock/combo/chat")
            );
            assert!(
                build["warning"]
                    .as_str()
                    .unwrap()
                    .contains("no usable fallback")
            );
            assert!(agent(&body, "lux")["effective"].is_null());
            assert!(!agent(&body, "lux")["warning"].is_null());
            assert!(agent(&body, "plan")["effective"].is_null());
            assert!(!agent(&body, "plan")["warning"].is_null());
            assert_eq!(
                agent(&body, "child")["effective"]["model"],
                "mock/combo/chat"
            );
            assert_eq!(agent(&body, "child")["effective"]["source"], "parent");
            for secret in [
                "url-secret",
                "AUTH_SECRET",
                "header-secret",
                "test-only-secret",
            ] {
                assert!(!body.to_string().contains(secret));
            }
            let (status, _) = get(&state, root.path(), "agents", "").await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
        }
        let connection = rusqlite::Connection::open(&state.config().history_db).unwrap();
        connection
            .execute(
                "UPDATE sessions SET model_resolution=?1 WHERE id=?2",
                rusqlite::params!["{malformed-secret", id.to_string()],
            )
            .unwrap();
        let (status, body) = get(&state, root.path(), "agents", &format!("&session_id={id}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(!body.to_string().contains("malformed-secret"));
    }
}

fn fixture(settings: Value) -> (tempfile::TempDir, crate::server::AppState) {
    let root = tempfile::tempdir().unwrap();
    let config_dir = root.path().join("cfg");
    std::fs::create_dir_all(config_dir.join("agents")).unwrap();
    std::fs::write(config_dir.join("config.json"), settings.to_string()).unwrap();
    let models = json!({"providers":{"mock":{"base_url":"https://url-secret.invalid/v1", "api_key_env":"AUTH_SECRET", "headers":{"Authorization":"header-secret"}}},"models":{
        "mock/combo/chat":{"provider":"mock","model":"combo/chat","api":"chat","context_window":128000,"supports_tools":true,"variants":{"low":{"reasoning_effort":"low"},"high":{"reasoning_effort":"high"}},"default_variant":"high"},
        "mock/fim":{"provider":"mock","model":"fim","api":"fim"},
        "mock/instinct":{"provider":"mock","model":"instinct","api":"systemone"}
    }});
    std::fs::write(config_dir.join("models.json"), models.to_string()).unwrap();
    for (name, header) in [
        ("lux", "mode: primary\nmodel: mock/combo/chat"),
        ("broken", "mode: primary\nmodel: mock/missing"),
        ("child", "mode: subagent"),
    ] {
        std::fs::write(
            config_dir.join("agents").join(format!("{name}.md")),
            format!("---\ndescription: Test role\n{header}\n---\nPrompt"),
        )
        .unwrap();
    }
    let state = crate::server::AppState::new(
        crate::server::ServerConfig {
            bind: "127.0.0.1:0".parse().unwrap(),
            models_path: Some(config_dir.join("models.json")),
            config_dir,
            allow_non_loopback: false,
            bearer_token: None,
            history_db: root.path().join("history.db"),
            data_dir: root.path().join("data"),
            rules_roots: Default::default(),
            web: None,
        },
        std::sync::Arc::new(crate::provider::openai::ClientCache::new()),
    )
    .unwrap();
    (root, state)
}

async fn get(
    state: &crate::server::AppState,
    root: &Path,
    route: &str,
    extra: &str,
) -> (StatusCode, Value) {
    let uri = format!(
        "/v1/{route}?workspace={}{}",
        {
            let mut url = reqwest::Url::parse("http://localhost").unwrap();
            url.query_pairs_mut()
                .append_pair("workspace", &root.to_string_lossy());
            url.query()
                .unwrap()
                .strip_prefix("workspace=")
                .unwrap()
                .to_owned()
        },
        extra
    );
    let response = crate::server::routes::app(state.clone())
        .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap())
}

fn agent<'a>(body: &'a Value, id: &str) -> &'a Value {
    body["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["id"] == id)
        .unwrap()
}

#[tokio::test]
async fn http_layers_are_three_validated_assignments_not_connections() {
    let (root, state) = fixture(
        json!({"layers":{"reflex":"mock/fim","instinct":"mock/combo/chat","metacognition":"mock/combo/chat"}}),
    );
    let (status, body) = get(&state, root.path(), "layers", "").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["layers"].as_array().unwrap().len(), 3);
    assert_eq!(body["layers"][0]["status"], "usable");
    assert_eq!(body["layers"][1]["status"], "disabled");
    assert!(
        body["layers"][1]["reason"]
            .as_str()
            .unwrap()
            .contains("systemone")
    );
    assert_eq!(body["layers"][2]["variant"], "low");
    let text = body.to_string();
    for secret in [
        "url-secret",
        "AUTH_SECRET",
        "header-secret",
        "legacy-chat",
        "Authorization",
    ] {
        assert!(!text.contains(secret));
    }
    std::fs::write(
        state.config().config_dir.join("config.json"),
        json!({"layers":{"metacognition":{"model":"mock/combo/chat","variant":null}}}).to_string(),
    )
    .unwrap();
    let (_, body) = get(&state, root.path(), "layers", "").await;
    assert_eq!(body["layers"][0]["status"], "disabled");
    assert_eq!(body["layers"][2]["status"], "usable");
    assert!(body["layers"][2]["variant"].is_null());
}

#[tokio::test]
async fn http_agents_expose_config_header_fallback_and_parent_inheritance() {
    let (root, state) = fixture(json!({"agents":{"build":{"model":"mock/combo/chat"}}}));
    let (status, body) = get(&state, root.path(), "agents", "").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["default_agent"], "build");
    assert_eq!(agent(&body, "build")["assignment"]["source"], "config");
    assert_eq!(agent(&body, "lux")["assignment"]["source"], "header");
    assert_eq!(
        agent(&body, "broken")["assignment"]["source"],
        "default_agent"
    );
    assert!(!agent(&body, "broken")["warning"].is_null());
    assert!(agent(&body, "child")["assignment"].is_null());
    assert!(agent(&body, "child")["effective"].is_null());
    assert_eq!(agent(&body, "child")["inherits_parent"], true);
    assert!(agent(&body, "build").get("override").is_none());
    assert!(!body.to_string().contains("legacy-chat"));
    assert!(!agent(&body, "plan")["warning"].is_null());
}

#[tokio::test]
async fn http_session_views_use_durable_identity_and_reject_foreign_workspace() {
    let (root, state) = fixture(json!({"agents":{"build":{"model":"mock/combo/chat"}}}));
    let id = ulid::Ulid::generate();
    state
        .history()
        .record_session(id, root.path().to_str().unwrap(), "legacy-chat", false)
        .await
        .unwrap();
    let resolution = crate::provider::catalog::ModelResolution {
        version: crate::provider::catalog::RESOLUTION_VERSION,
        provider: "mock".into(),
        model: "combo/chat".into(),
        api: "chat".into(),
        endpoint: "https://url-secret.invalid/v1".into(),
        bounds: crate::provider::catalog::Bounds {
            context_window: 128000,
            max_input_tokens: None,
            reported_output: None,
        },
        history_policy: "preserve".into(),
        provenance: crate::provider::catalog::Provenance {
            context_window: "models.json".into(),
            max_input_tokens: String::new(),
            reported_output: String::new(),
            images: String::new(),
        },
        images: None,
    };
    state
        .history()
        .set_model_resolution(id, &resolution)
        .await
        .unwrap();
    state
        .history()
        .update_agent_override(
            id,
            "build",
            AgentOverride {
                model: Some("mock/combo/chat".into()),
                variant: AgentVariantOverride::Off,
            },
        )
        .await
        .unwrap();
    let (status, body) = get(&state, root.path(), "agents", &format!("&session_id={id}")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(agent(&body, "build")["effective"]["source"], "override");
    assert!(agent(&body, "build")["effective"]["variant"].is_null());
    assert!(agent(&body, "build")["override"]["variant"].is_null());
    assert_eq!(agent(&body, "child")["effective"]["source"], "parent");
    assert!(!body.to_string().contains("url-secret"));
    let other = tempfile::tempdir().unwrap();
    let (status, body) = get(&state, other.path(), "agents", &format!("&session_id={id}")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        body["error"]
            .as_str()
            .unwrap()
            .contains("different workspace")
    );
    let (status, _) = get(
        &state,
        root.path(),
        "agents",
        &format!("&session_id={}", ulid::Ulid::generate()),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn http_invalid_defaults_malformed_settings_and_legacy_sessions_are_diagnostic() {
    let (root, state) =
        fixture(json!({"default_agent":"child","agents":{"build":{"model":"mock/combo/chat"}}}));
    let (status, body) = get(&state, root.path(), "agents", "").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body["error"].as_str().unwrap().contains("not primary"));
    std::fs::write(state.config().config_dir.join("config.json"), "{invalid").unwrap();
    let (status, body) = get(&state, root.path(), "layers", "").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body["error"].as_str().unwrap().contains("config.json"));
    std::fs::write(
        state.config().config_dir.join("config.json"),
        json!({"agents":{"build":{"model":"mock/combo/chat"}}}).to_string(),
    )
    .unwrap();
    let id = ulid::Ulid::generate();
    state
        .history()
        .record_session(id, root.path().to_str().unwrap(), "legacy-chat", false)
        .await
        .unwrap();
    let (status, body) = get(&state, root.path(), "agents", &format!("&session_id={id}")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        body["error"]
            .as_str()
            .unwrap()
            .contains("no durable model identity")
    );
}

#[tokio::test]
async fn http_unknown_models_and_alias_requests_never_choose_arbitrary_models() {
    let (root, state) = fixture(
        json!({"layers":{"reflex":"mock/missing","instinct":"legacy-instinct"},"agents":{"build":{"model":"legacy-chat"}}}),
    );
    let (_, body) = get(&state, root.path(), "layers", "").await;
    assert_eq!(body["layers"][0]["status"], "disabled");
    assert_eq!(body["layers"][0]["model"], "mock/missing");
    assert!(body["layers"][1]["model"].is_null());
    let (status, body) = get(&state, root.path(), "agents", "").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body["error"].as_str().unwrap().contains("default_agent"));
    std::fs::write(state.config().config_dir.join("config.json"), json!({"agents":{"build":{"model":"mock/combo/chat"},"lux":{"model":"mock/combo/chat","variant":null}}}).to_string()).unwrap();
    let (_, body) = get(&state, root.path(), "agents", "").await;
    assert_eq!(agent(&body, "lux")["assignment"]["source"], "config");
    assert_eq!(
        agent(&body, "lux")["assignment"]["variant_source"],
        "config"
    );
    assert!(agent(&body, "lux")["assignment"]["variant"].is_null());
}

#[tokio::test]
async fn layer_non_chat_variants_match_runtime_and_discovery_is_explicitly_unresolved() {
    let (root, state) = fixture(
        json!({"layers":{"reflex":{"model":"mock/fim","variant":"low"},"instinct":{"model":"mock/instinct","variant":"low"},"metacognition":"mock/combo/chat"}}),
    );
    let path = state.config().models_path.as_ref().unwrap();
    let mut catalog: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    for key in ["mock/fim", "mock/instinct"] {
        catalog["models"][key]["variants"] = json!({"low":{"reasoning_effort":"low"}});
    }
    catalog["models"]["mock/combo/chat"]
        .as_object_mut()
        .unwrap()
        .remove("variants");
    catalog["models"]["mock/combo/chat"]
        .as_object_mut()
        .unwrap()
        .remove("default_variant");
    catalog["providers"]["mock"]["catalog_format"] = json!("omniroute");
    std::fs::write(path, catalog.to_string()).unwrap();
    let models = load_models(Some(path), root.path(), &state.config().config_dir)
        .unwrap()
        .0;
    let (_, body) = get(&state, root.path(), "layers", "").await;
    for (index, layer) in [(0, Layer::Reflex), (1, Layer::Instinct)] {
        assert_eq!(body["layers"][index]["status"], "disabled");
        let error = crate::provider::layers::assigned(&models, &state.config().config_dir, layer)
            .unwrap_err();
        assert_eq!(body["layers"][index]["reason"], error.to_string());
    }
    assert!(body["layers"][2]["variant"].is_null());
    assert!(
        body["layers"][2]["variant_diagnostic"]
            .as_str()
            .unwrap()
            .contains("unresolved")
    );
}

#[tokio::test]
async fn ambiguous_catalog_keys_and_url_overrides_are_not_exposed() {
    let (root, state) = fixture(
        json!({"layers":{"metacognition":"mock/combo/chat"},"agents":{"build":{"model":"mock/combo/chat"}}}),
    );
    let path = state.config().models_path.as_ref().unwrap();
    let mut catalog: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    catalog["models"]["https://raw-key-secret.invalid"] =
        catalog["models"]["mock/combo/chat"].clone();
    std::fs::write(path, catalog.to_string()).unwrap();
    for route in ["layers", "agents"] {
        let (_, body) = get(&state, root.path(), route, "").await;
        assert!(!body.to_string().contains("raw-key-secret"));
    }

    let (root, state) = fixture(json!({"agents":{"build":{"model":"mock/combo/chat"}}}));
    let secret = "https://user:synthetic-secret@host";
    for name in [secret, "missing-agent"] {
        let id = ulid::Ulid::generate();
        state
            .history()
            .record_session(id, root.path().to_str().unwrap(), "legacy-chat", false)
            .await
            .unwrap();
        state
            .history()
            .set_primary_agent(id, Some(name))
            .await
            .unwrap();
        let (status, body) = get(&state, root.path(), "agents", &format!("&session_id={id}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(!body.to_string().contains(secret));
        assert!(!body.to_string().contains("synthetic-secret"));
        assert_eq!(
            body["error"],
            if name == secret {
                "malformed request body: saved session agent is not a valid agent id".to_string()
            } else {
                format!("malformed request body: saved session agent '{name}' is unavailable")
            }
        );

        state
            .history()
            .set_primary_agent(id, Some("build"))
            .await
            .unwrap();
        state
            .history()
            .update_agent_override(id, name, AgentOverride::default())
            .await
            .unwrap();
        let (status, body) = get(&state, root.path(), "agents", &format!("&session_id={id}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(!body.to_string().contains(secret));
        assert!(!body.to_string().contains("synthetic-secret"));
        assert_eq!(
            body["error"],
            if name == secret {
                "malformed request body: saved override agent is not a valid agent id".to_string()
            } else {
                format!("malformed request body: saved override agent '{name}' is unavailable")
            }
        );

        // Unknown saved fields can be quoted verbatim by serde's history error.
        let connection = rusqlite::Connection::open(&state.config().history_db).unwrap();
        connection
            .execute(
                "UPDATE sessions SET agent_overrides=?1 WHERE id=?2",
                rusqlite::params![json!({"build": {secret: null}}).to_string(), id.to_string()],
            )
            .unwrap();
        assert!(state.history().meta(id).await.unwrap_err().contains(secret));
        let (status, body) = get(&state, root.path(), "agents", &format!("&session_id={id}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(
            body["error"],
            "malformed request body: saved session assignment unavailable: history could not be read"
        );
        assert!(!body.to_string().contains(secret));
        assert!(!body.to_string().contains("synthetic-secret"));
    }
}

#[tokio::test]
async fn live_session_uses_pinned_definitions_after_agent_file_removal() {
    let (root, state) = fixture(json!({"agents":{"build":{"model":"mock/combo/chat"}}}));
    crate::provider::auth::set_key(&state.config().config_dir, "mock", "test-only-secret").unwrap();
    let id = state
        .create_session_as(root.path(), Some("mock/combo/chat"), false, Some("lux"))
        .await
        .unwrap();
    let before = state
        .session_handle(id)
        .unwrap()
        .status
        .selection
        .agents()
        .get("lux")
        .cloned()
        .unwrap();
    std::fs::remove_file(state.config().config_dir.join("agents/lux.md")).unwrap();
    let (status, body) = get(&state, root.path(), "agents", &format!("&session_id={id}")).await;
    assert_eq!(status, StatusCode::OK);
    let lux = body["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|agent| agent["id"] == "lux")
        .unwrap();
    assert_eq!(lux["effective"]["source"], "override");
    assert_eq!(
        state
            .session_handle(id)
            .unwrap()
            .status
            .selection
            .agents()
            .get("lux")
            .unwrap()
            .as_ref(),
        before.as_ref()
    );
    state.close_all().await;
}
