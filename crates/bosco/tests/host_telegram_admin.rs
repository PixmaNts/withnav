//! Setting the Telegram channel up from Administration: the bot token, `config/telegram.json`,
//! the connection test and the chat detection, through the host's router, against a local fake
//! of the Bot API. Nothing here contacts Telegram or sends a message.

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use bosco::BoscoDirs;
use bosco::pairing::PairingStore;
use bosco::persona_host::PersonaHost;
use bosco::personas::Persona;
use bosco::telegram::{OuterSource, OuterToken, TelegramRuntime};
use bosco::web::{Conversations, HostConfig, HostState, router};
use bosco_engine::Engine;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, ResponseTemplate};

#[path = "support/logs.rs"]
mod logs;
#[path = "support/vault.rs"]
mod vault_support;

const BEARER: &str = "0123456789abcdef0123456789abcdef";
const ORIGIN: &str = "http://127.0.0.1:8711";
const BOT_TOKEN: &str = "123456:fake-bot-token-never-shown";
const STATE: &str = "/api/v1/admin/telegram";
const TOKEN_PATH: &str = "/api/v1/admin/telegram/token";
const TEST_PATH: &str = "/api/v1/admin/telegram/test";
const DETECT_PATH: &str = "/api/v1/admin/telegram/detect";

/// A local Bot API: `answer` is what every call gets.
async fn fake_bot(status: u16, answer: Value) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(status).set_body_json(answer))
        .mount(&server)
        .await;
    server
}

struct Host {
    _dir: tempfile::TempDir,
    dirs: BoscoDirs,
    app: Router,
    cookie: String,
    _personas: PersonaHost,
    engine: Engine,
    runtime: std::sync::Arc<TelegramRuntime>,
}

struct Start {
    /// `persona-mcp.json` as written, its server `keyed` granted to Budget.
    keyed: Option<String>,
    outer: OuterToken,
    api: Option<String>,
    /// The base address of a model the personas answer from.
    model: Option<String>,
    running: bool,
    file: Option<String>,
    failure: Option<String>,
}

impl Default for Start {
    fn default() -> Self {
        Self {
            keyed: None,
            outer: Ok(None),
            api: None,
            model: None,
            running: false,
            file: None,
            failure: None,
        }
    }
}

impl Host {
    async fn new(start: Start) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let dirs = BoscoDirs::under(&dir.path().join("home")).unwrap();
        dirs.create().unwrap();
        vault_support::install_key(&dirs.config_dir, &dir.path().join("keys/vault.key"), 0x33);
        if let Some(file) = &start.file {
            std::fs::write(dirs.config_dir.join("telegram.json"), file).unwrap();
        }
        if let Some(base) = &start.model {
            let models = json!({
                "providers": {"mock": {"base_url": format!("{base}/v1"),
                    "api_key_env": "BOSCO_TEST_KEY_NEVER_SET", "headers": {}}},
                "models": {"mock/model": {"provider": "mock", "model": "model",
                    "context_window": 128000, "supports_tools": true}}
            });
            let agent = bosco::profile::AGENT;
            let config = json!({"default_agent": agent,
                "agents": {agent: {"model": "mock/model"}}});
            std::fs::write(dirs.models_path(), models.to_string()).unwrap();
            std::fs::write(dirs.config_dir.join("config.json"), config.to_string()).unwrap();
            withnav_harness::provider::auth::set_key(&dirs.config_dir, "mock", "test-key").unwrap();
        }
        if let Some(declared) = &start.keyed {
            std::fs::write(dirs.config_dir.join("persona-mcp.json"), declared).unwrap();
            std::fs::create_dir_all(&dirs.personas_dir).unwrap();
            let budget = include_str!("../assets/personas/budget.md").replacen(
                "tools:\n",
                "mcp:\n  - server: keyed\n    tool: search\ntools:\n",
                1,
            );
            std::fs::write(dirs.personas_dir.join("budget.md"), budget).unwrap();
        }
        let engine = Engine::open(dir.path().join("engine.db")).unwrap();
        let personas = PersonaHost::start(&dirs, None, &engine).unwrap();
        let browser_db = dir.path().join("browser.db");
        let config = HostConfig {
            listen: "127.0.0.1:8711".parse().unwrap(),
            public_origin: None,
        };
        let runtime = TelegramRuntime::new(start.outer, start.api.map(Into::into), start.running)
            .with_start_problem(start.failure);
        let runtime = std::sync::Arc::new(runtime);
        let state = HostState::new(engine.clone(), browser_db.clone(), BEARER.into(), &config)
            .unwrap()
            .with_conversations(Conversations::from_host(&personas))
            .with_bosco_dirs(&dirs)
            .with_telegram(runtime.clone());
        let app = router(state);
        let now = i64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis(),
        )
        .unwrap();
        let code = PairingStore::open(&browser_db)
            .unwrap()
            .mint_code(now)
            .unwrap();
        let exchanged = app
            .clone()
            .oneshot(
                Request::post("/api/v1/pair/exchange")
                    .header(header::ORIGIN, ORIGIN)
                    .header("x-bosco-request", "1")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(json!({ "code": code }).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let cookie = exchanged.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        Self {
            _dir: dir,
            dirs,
            app,
            cookie,
            _personas: personas,
            engine,
            runtime,
        }
    }

    /// One owner request; no answer may carry the token.
    async fn send(&self, method: &str, path: &str, body: Option<Value>) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::COOKIE, &self.cookie)
            .header(header::ORIGIN, ORIGIN)
            .header("x-bosco-request", "1")
            .header(header::CONTENT_TYPE, "application/json")
            .body(body.map_or_else(Body::empty, |body| Body::from(body.to_string())))
            .unwrap();
        let response = self.app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let text = String::from_utf8_lossy(&bytes).into_owned();
        assert!(!text.contains("never-shown"), "{text}");
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    async fn state(&self) -> Value {
        let (status, body) = self.send("GET", STATE, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    async fn save(&self, mut channel: Value) -> (StatusCode, Value) {
        if channel.get("revision").is_none() {
            channel["revision"] = self.state().await["revision"].clone();
        }
        self.send("PUT", STATE, Some(channel)).await
    }

    fn file(&self) -> Option<Value> {
        std::fs::read(self.dirs.config_dir.join("telegram.json"))
            .ok()
            .map(|bytes| serde_json::from_slice(&bytes).unwrap())
    }

    fn secret(&self) -> Option<String> {
        bosco::secrets::get(&self.dirs.config_dir, "telegram_bot_token").unwrap()
    }
}

fn channel() -> Value {
    json!({
        "enabled": true,
        "owner_user_id": 4242,
        "chat_id": 4242,
        "forum": {"chat_id": -1001234567890_i64, "topics": [{"topic": 3, "persona": "budget"}]},
    })
}

fn code(body: &Value) -> &str {
    body["code"].as_str().unwrap_or("")
}

#[tokio::test]
async fn a_bearer_is_never_the_owner_of_the_channel_routes() {
    let host = Host::new(Start::default()).await;
    for (method, path) in [
        ("GET", STATE),
        ("PUT", STATE),
        ("PUT", TOKEN_PATH),
        ("DELETE", TOKEN_PATH),
        ("POST", TEST_PATH),
        ("POST", DETECT_PATH),
    ] {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::AUTHORIZATION, format!("Bearer {BEARER}"))
            .body(Body::empty())
            .unwrap();
        let response = host.app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{method} {path}");
    }
}

#[tokio::test]
async fn a_typed_token_is_stored_in_the_vault_and_never_returned() {
    let host = Host::new(Start::default()).await;
    let before = host.state().await;
    assert_eq!(before["token"]["source"], "none");
    assert_eq!(before["token"]["editable"], true);
    let (status, body) = host
        .send("PUT", TOKEN_PATH, Some(json!({"token": BOT_TOKEN})))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["token"]["source"], "secret");
    assert_eq!(host.secret().as_deref(), Some(BOT_TOKEN));
}

#[tokio::test]
async fn a_token_that_is_not_a_bot_token_is_refused_without_being_echoed() {
    let host = Host::new(Start::default()).await;
    for token in [
        "",
        "never-shown/../x",
        "never-shown token",
        "never-shown?a=1",
    ] {
        let (status, body) = host
            .send("PUT", TOKEN_PATH, Some(json!({"token": token})))
            .await;
        assert_eq!((status, code(&body)), (StatusCode::BAD_REQUEST, "invalid"));
    }
    assert_eq!(host.secret(), None);
}

#[tokio::test]
async fn a_token_given_by_the_service_wins_and_a_typed_one_is_not_accepted() {
    for (source, name) in [
        (OuterSource::Credential, "credential"),
        (OuterSource::Environment, "environment"),
    ] {
        let host = Host::new(Start {
            outer: Ok(Some((source, BOT_TOKEN.to_owned()))),
            ..Start::default()
        })
        .await;
        let state = host.state().await;
        assert_eq!(state["token"]["source"], name);
        assert_eq!(state["token"]["editable"], false);
        let (status, body) = host
            .send("PUT", TOKEN_PATH, Some(json!({"token": BOT_TOKEN})))
            .await;
        assert_eq!(
            (status, code(&body)),
            (StatusCode::CONFLICT, "token_overridden")
        );
        assert_eq!(host.secret(), None);
    }
}

#[tokio::test]
async fn the_stored_token_is_removed_and_a_second_removal_is_not_found() {
    let host = Host::new(Start::default()).await;
    host.send("PUT", TOKEN_PATH, Some(json!({"token": BOT_TOKEN})))
        .await;
    let (status, body) = host.send("DELETE", TOKEN_PATH, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["token"]["source"], "none");
    assert_eq!(host.secret(), None);
    let (status, _) = host.send("DELETE", TOKEN_PATH, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn the_channel_is_created_from_the_page_as_a_private_file() {
    let host = Host::new(Start::default()).await;
    let empty = host.state().await;
    assert_eq!(empty["configured"], false);
    assert!(
        empty["personas"]
            .as_array()
            .unwrap()
            .contains(&json!("budget"))
    );
    let (status, body) = host.save(channel()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["configured"], true);
    assert_eq!(
        body["forum"]["topics"][0],
        json!({"topic": 3, "persona": "budget"})
    );
    let read = bosco::telegram::config(&host.dirs.config_dir)
        .unwrap()
        .unwrap();
    assert_eq!(read.owner_user_id, 4242);
    assert_eq!(read.forum.unwrap().topics[&3], "budget");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let file = host.dirs.config_dir.join("telegram.json");
        let mode = std::fs::metadata(file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[tokio::test]
async fn the_web_link_is_saved_with_the_channel() {
    let host = Host::new(Start {
        file: Some(
            json!({"owner_user_id": 1, "chat_id": 1, "web_url": "https://a.example/"}).to_string(),
        ),
        ..Start::default()
    })
    .await;
    assert_eq!(host.state().await["web_url"], "https://a.example");
    let mut document = channel();
    document["web_url"] = json!("https://b.example/");
    let (status, body) = host.save(document).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["web_url"], "https://b.example");
    let file = host.file().unwrap();
    assert_eq!(file["owner_user_id"], 4242);
    assert!(file.get("enabled").is_none(), "{file}");
}

#[tokio::test]
async fn a_document_the_loader_would_refuse_is_never_written() {
    let host = Host::new(Start::default()).await;
    let topics = |topics: Value| json!({"chat_id": -100_i64, "topics": topics});
    for (field, value) in [
        ("owner_user_id", json!(0)),
        ("chat_id", json!(7)),
        ("web_url", json!("ftp://elsewhere")),
        ("forum", json!({"chat_id": 100, "topics": []})),
        ("forum", topics(json!([{"topic": 1, "persona": "budget"}]))),
        ("forum", topics(json!([{"topic": 3, "persona": ""}]))),
        ("forum", topics(json!([{"topic": 3, "persona": "nobody"}]))),
        (
            "forum",
            topics(json!([{"topic": 3, "persona": "budget"}, {"topic": 3, "persona": "ops"}])),
        ),
    ] {
        let mut document = channel();
        document[field] = value.clone();
        let (status, body) = host.save(document).await;
        assert_eq!(
            (status, code(&body)),
            (StatusCode::BAD_REQUEST, "invalid"),
            "{field} {value}"
        );
        assert_eq!(host.file(), None, "{field} {value}");
        if field == "web_url" {
            assert_eq!(body["errors"][0]["path"], "/web_url");
        }
    }
    let mut nowhere = channel();
    nowhere["chat_id"] = Value::Null;
    nowhere["forum"] = Value::Null;
    let (status, _) = host.save(nowhere).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(host.file(), None);
}

#[tokio::test]
async fn a_file_the_loader_refuses_is_reported_and_left_as_it_is() {
    let written = r#"{"owner_user_id": 1, "chat_id": 1, "mine": true}"#;
    let host = Host::new(Start {
        file: Some(written.to_owned()),
        ..Start::default()
    })
    .await;
    let state = host.state().await;
    assert!(state["problem"].is_string(), "{state}");
    let (status, body) = host.save(channel()).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "telegram_file_invalid")
    );
    let file = host.dirs.config_dir.join("telegram.json");
    assert_eq!(std::fs::read_to_string(file).unwrap(), written);
}

#[tokio::test]
async fn a_moved_revision_refuses_the_save() {
    let host = Host::new(Start::default()).await;
    let revision = host.state().await["revision"].clone();
    host.save(channel()).await;
    let mut second = channel();
    second["revision"] = revision;
    second["owner_user_id"] = json!(5);
    second["chat_id"] = json!(5);
    let (status, body) = host.save(second).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "settings_changed")
    );
    assert_eq!(host.file().unwrap()["owner_user_id"], 4242);
}

#[tokio::test]
async fn a_channel_turned_off_keeps_its_file_and_does_not_start() {
    let host = Host::new(Start::default()).await;
    let mut off = channel();
    off["enabled"] = json!(false);
    let (status, body) = host.save(off).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["enabled"], false);
    assert_eq!(host.file().unwrap()["enabled"], false);
    let channel_off = host
        ._personas
        .telegram(Some(BOT_TOKEN.to_owned()), None)
        .unwrap();
    assert!(channel_off.is_none());
    let (status, _) = host.save(channel()).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        host._personas
            .telegram(Some(BOT_TOKEN.to_owned()), None)
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn the_connection_test_asks_only_get_me() {
    let bot = fake_bot(
        200,
        json!({"ok": true, "result": {"id": 9, "is_bot": true, "username": "my_bot"}}),
    )
    .await;
    let host = Host::new(Start {
        outer: Ok(Some((OuterSource::Environment, BOT_TOKEN.to_owned()))),
        api: Some(bot.uri()),
        ..Start::default()
    })
    .await;
    let (status, body) = host.send("POST", TEST_PATH, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({"ok": true, "bot": "my_bot"}));
    let requests = bot.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].url.path(), format!("/bot{BOT_TOKEN}/getMe"));
}

#[tokio::test]
async fn a_refused_token_or_an_unreachable_api_is_reported_without_it() {
    let bot = fake_bot(
        401,
        json!({"ok": false, "error_code": 401, "description": format!("Unauthorized {BOT_TOKEN}")}),
    )
    .await;
    for (api, reason) in [
        (bot.uri(), "unauthorized"),
        ("http://127.0.0.1:1".to_owned(), "unreachable"),
    ] {
        let host = Host::new(Start {
            outer: Ok(Some((OuterSource::Environment, BOT_TOKEN.to_owned()))),
            api: Some(api),
            ..Start::default()
        })
        .await;
        let (status, body) = host.send("POST", TEST_PATH, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, json!({"ok": false, "reason": reason}));
    }
    let host = Host::new(Start {
        api: Some(bot.uri()),
        ..Start::default()
    })
    .await;
    let (_, body) = host.send("POST", TEST_PATH, None).await;
    assert_eq!(body, json!({"ok": false, "reason": "no_token"}));
}

fn said(id: i64, from: i64, chat: Value, topic: Option<i64>) -> Value {
    let mut message = json!({"message_id": id, "date": 1, "text": "private words",
        "from": {"id": from, "is_bot": false, "first_name": "Ada", "username": "ada"},
        "chat": chat});
    if let Some(topic) = topic {
        message["is_topic_message"] = json!(true);
        message["message_thread_id"] = json!(topic);
    }
    json!({"update_id": id, "message": message})
}

#[tokio::test]
async fn detection_lists_who_wrote_without_confirming_or_saving_anything() {
    let forum = json!({"id": -1005, "type": "supergroup", "title": "Home"});
    let bot = fake_bot(
        200,
        json!({"ok": true, "result": [
            said(1, 7, json!({"id": 7, "type": "private"}), None),
            said(2, 7, json!({"id": 7, "type": "private"}), None),
            said(3, 8, forum, Some(5)),
        ]}),
    )
    .await;
    let host = Host::new(Start {
        outer: Ok(Some((OuterSource::Environment, BOT_TOKEN.to_owned()))),
        api: Some(bot.uri()),
        ..Start::default()
    })
    .await;
    let (status, body) = host.send("POST", DETECT_PATH, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["ok"], true);
    let found = body["candidates"].as_array().unwrap();
    assert_eq!(found.len(), 2, "{body}");
    assert_eq!(found[0]["user_id"], 7);
    assert_eq!(found[0]["chat_type"], "private");
    assert_eq!(found[1]["chat_title"], "Home");
    assert_eq!(found[1]["topic"], 5);
    assert!(!body.to_string().contains("private words"));
    assert_eq!(host.file(), None);
    let requests = bot.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].url.path().ends_with("/getUpdates"));
    let sent: Value = serde_json::from_slice(&requests[0].body).unwrap();
    assert!(sent.get("offset").is_none(), "{sent}");
    assert_eq!(sent["timeout"], 0);
}

#[tokio::test]
async fn detection_is_refused_while_the_channel_polls() {
    let bot = fake_bot(200, json!({"ok": true, "result": []})).await;
    let host = Host::new(Start {
        outer: Ok(Some((OuterSource::Environment, BOT_TOKEN.to_owned()))),
        api: Some(bot.uri()),
        running: true,
        ..Start::default()
    })
    .await;
    let (status, body) = host.send("POST", DETECT_PATH, None).await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "channel_running")
    );
    assert!(bot.received_requests().await.unwrap().is_empty());
    assert_eq!(host.state().await["channel_running"], true);
}

#[tokio::test]
async fn no_log_line_carries_the_token() {
    let log = logs::Capture::start();
    let bot = fake_bot(
        401,
        json!({"ok": false, "error_code": 401, "description": format!("no {BOT_TOKEN}")}),
    )
    .await;
    // The stored token, through every call that reads it.
    let host = Host::new(Start {
        api: Some(bot.uri()),
        ..Start::default()
    })
    .await;
    host.send("PUT", TOKEN_PATH, Some(json!({"token": BOT_TOKEN})))
        .await;
    host.send("POST", TEST_PATH, None).await;
    host.send("POST", DETECT_PATH, None).await;
    host.send("DELETE", TOKEN_PATH, None).await;
    tracing::warn!("the log is captured");
    let text = log.text();
    assert!(text.contains("the log is captured"), "{text}");
    assert!(!text.contains("never-shown"), "{text}");
}

#[tokio::test]
async fn a_locked_vault_refuses_the_typed_token() {
    let host = Host::new(Start::default()).await;
    host.send("PUT", TOKEN_PATH, Some(json!({"token": BOT_TOKEN})))
        .await;
    vault_support::write_key(&host._dir.path().join("keys/vault.key"), 0x44);
    let state = host.state().await;
    assert_eq!(state["token"]["vault"], "locked:key_wrong");
    for (method, body) in [("PUT", Some(json!({"token": BOT_TOKEN}))), ("DELETE", None)] {
        let (status, body) = host.send(method, TOKEN_PATH, body).await;
        assert_eq!(
            (status, code(&body)),
            (StatusCode::CONFLICT, "vault_locked")
        );
    }
}

async fn detected(updates: Vec<Value>, request: Option<Value>) -> Value {
    let bot = fake_bot(200, json!({"ok": true, "result": updates})).await;
    let host = Host::new(Start {
        outer: Ok(Some((OuterSource::Environment, BOT_TOKEN.to_owned()))),
        api: Some(bot.uri()),
        ..Start::default()
    })
    .await;
    let (status, body) = host.send("POST", DETECT_PATH, request).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

fn private(id: i64, from: i64, text: &str) -> Value {
    let mut update = said(id, from, json!({"id": from, "type": "private"}), None);
    update["message"]["text"] = json!(text);
    update
}

#[tokio::test]
async fn a_name_cannot_hide_direction_or_invisible_characters_or_run_long() {
    let mut update = private(1, 7, "hi");
    update["message"]["from"]["first_name"] = json!(format!(
        "Ma\u{202e}x\u{200b}i\u{2066}me\u{feff}\u{2028}{}",
        "x".repeat(100)
    ));
    update["message"]["from"]["username"] = json!("ev\u{202e}il, identifiant 4242");
    let body = detected(vec![update], None).await;
    let name = body["candidates"][0]["name"].as_str().unwrap();
    assert!(name.starts_with("Maximex"), "{name:?}");
    assert_eq!(name.chars().count(), 64);
    assert_eq!(body["candidates"][0]["username"], "evilidentifiant4242");
}

#[tokio::test]
async fn detection_marks_only_the_private_chat_that_sent_exactly_the_code() {
    let group = json!({"id": -1005, "type": "supergroup", "title": "Home"});
    let mut in_group = said(3, 9, group, None);
    in_group["message"]["text"] = json!("K7QX2M");
    let updates = vec![
        private(1, 7, "hello"),
        private(2, 7, " K7QX2M "),
        in_group,
        private(4, 8, "the code is K7QX2M"),
    ];
    let body = detected(updates, Some(json!({"code": "K7QX2M"}))).await;
    let marks: Vec<(i64, bool)> = body["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["user_id"].as_i64().unwrap(),
                c["sent_code"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(marks, [(7, true), (9, false), (8, false)]);
    assert!(!body.to_string().contains("hello"), "{body}");
    assert!(!body.to_string().contains("K7QX2M"), "{body}");
}

#[tokio::test]
async fn detection_ignores_what_the_channel_ignores_as_relayed() {
    let mut updates = Vec::new();
    for (index, (field, value)) in [
        ("sender_chat", json!({"id": -1, "type": "channel"})),
        ("is_automatic_forward", json!(true)),
        ("via_bot", json!({"id": 2})),
        ("forward_origin", json!({"type": "user"})),
    ]
    .into_iter()
    .enumerate()
    {
        let id = i64::try_from(index).unwrap() + 1;
        let mut update = private(id, id + 100, "hi");
        update["message"][field] = value;
        updates.push(update);
    }
    let body = detected(updates, None).await;
    assert_eq!(body["candidates"], json!([]));
}

/// The offset each `getUpdates` asked for, in order.
async fn offsets(bot: &MockServer) -> Vec<Value> {
    bot.received_requests()
        .await
        .unwrap()
        .iter()
        .map(|request| serde_json::from_slice::<Value>(&request.body).unwrap()["offset"].clone())
        .collect()
}

async fn poll(host: &Host, bot: &MockServer, token: &str) {
    host._personas
        .telegram_at(
            Some(token.to_owned()),
            &bot.uri(),
            std::time::Duration::ZERO,
        )
        .unwrap()
        .unwrap()
        .poll_once()
        .await
        .unwrap();
}

#[tokio::test]
async fn the_saved_offset_belongs_to_one_bot() {
    let bot = fake_bot(200, json!({"ok": true, "result": []})).await;
    let host = Host::new(Start {
        file: Some(json!({"owner_user_id": 7, "chat_id": 7}).to_string()),
        ..Start::default()
    })
    .await;
    let state = host.dirs.data_dir.join("telegram-state.json");
    // A state written before the bot was recorded keeps its offset.
    std::fs::write(&state, r#"{"offset": 50}"#).unwrap();
    poll(&host, &bot, "111:aaa").await;
    // The same bot with a new secret keeps it too.
    poll(&host, &bot, "111:bbb").await;
    // Another bot numbers its updates on its own.
    poll(&host, &bot, "222:ccc").await;
    assert_eq!(offsets(&bot).await, [json!(50), json!(50), json!(-1)]);
}

#[tokio::test]
async fn the_reason_of_a_failed_start_is_shown() {
    let host = Host::new(Start {
        failure: Some("the secret telegram_bot_token cannot be read".to_owned()),
        ..Start::default()
    })
    .await;
    assert_eq!(
        host.state().await["start_problem"],
        "the secret telegram_bot_token cannot be read"
    );
}

/// A Bot API that refuses the token `refused` and answers every other call with nothing.
async fn live_bot() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(|request: &wiremock::Request| {
            if request.url.path().contains("/bot999:") {
                return ResponseTemplate::new(401).set_body_json(
                    json!({"ok": false, "error_code": 401, "description": "Unauthorized"}),
                );
            }
            let result = if request.url.path().ends_with("/getUpdates") {
                json!([])
            } else {
                json!({"id": 9, "username": "my_bot"})
            };
            ResponseTemplate::new(200)
                .set_body_json(json!({"ok": true, "result": result}))
                .set_delay(std::time::Duration::from_millis(30))
        })
        .mount(&server)
        .await;
    server
}

/// The `getUpdates` calls made with `token` so far.
async fn polls(bot: &MockServer, token: &str) -> usize {
    let path = format!("/bot{token}/getUpdates");
    let requests = bot.received_requests().await.unwrap();
    requests.iter().filter(|r| r.url.path() == path).count()
}

async fn until_polled(bot: &MockServer, token: &str, more_than: usize) {
    for _ in 0..200 {
        if polls(bot, token).await > more_than {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("the channel does not read with {token}");
}

// Given a running host with no channel
// When the owner sets Telegram up, changes the token, gives a refused one, then turns it off
// Then the channel starts, is replaced and stops on each save without a restart; the former
//   token is read no more; a refused token leaves the settings saved with the reason shown
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_channel_follows_what_the_owner_saves() {
    let bot = live_bot().await;
    let host = Host::new(Start {
        api: Some(bot.uri()),
        ..Start::default()
    })
    .await;
    let supervisor = tokio::spawn(
        host.runtime
            .clone()
            .supervise(&host._personas, host.engine.clone()),
    );
    let token = |value: &str| Some(json!({ "token": value }));
    let (status, body) = host
        .send("PUT", TOKEN_PATH, token("111:first-never-shown"))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, saved) = host.save(channel()).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["channel_running"], true, "{saved} {body}");
    until_polled(&bot, "111:first-never-shown", 0).await;

    let (_, changed) = host
        .send("PUT", TOKEN_PATH, token("222:second-never-shown"))
        .await;
    assert_eq!(changed["channel_running"], true, "{changed}");
    let former = polls(&bot, "111:first-never-shown").await;
    until_polled(&bot, "222:second-never-shown", 1).await;
    assert_eq!(polls(&bot, "111:first-never-shown").await, former);

    let (status, refused) = host
        .send("PUT", TOKEN_PATH, token("999:refused-never-shown"))
        .await;
    assert_eq!(status, StatusCode::OK, "{refused}");
    // The channel that worked goes on, and the answer says which one runs and why.
    assert_eq!(refused["channel_running"], true, "{refused}");
    assert!(
        refused["start_problem"]
            .as_str()
            .is_some_and(|why| why.contains("Unauthorized")),
        "{refused}"
    );
    assert_eq!(refused["enabled"], true, "{refused}");
    until_polled(
        &bot,
        "222:second-never-shown",
        polls(&bot, "222:second-never-shown").await + 1,
    )
    .await;
    assert_eq!(polls(&bot, "999:refused-never-shown").await, 0);

    // The same token stored from Administration › Secrets reaches the channel too.
    let stored = json!({"value": "333:third-never-shown"});
    let secret = "/api/v1/admin/secrets/telegram_bot_token";
    let (status, _) = host.send("PUT", secret, Some(stored)).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    until_polled(&bot, "333:third-never-shown", 1).await;

    host.send("PUT", TOKEN_PATH, token("222:second-never-shown"))
        .await;
    let mut off = channel();
    off["enabled"] = json!(false);
    let (_, off) = host.save(off).await;
    assert_eq!(off["channel_running"], false, "{off}");
    let last = polls(&bot, "222:second-never-shown").await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(polls(&bot, "222:second-never-shown").await, last);
    supervisor.abort();
}

// Given a channel that answered a message
// When it is replaced, then another message arrives
// Then the first is not answered again and the second is answered once
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_replaced_channel_neither_repeats_nor_loses_a_message() {
    let bot = MockServer::start().await;
    let queue: std::sync::Arc<std::sync::Mutex<Vec<Value>>> = Default::default();
    let listed = queue.clone();
    Mock::given(method("POST"))
        .respond_with(move |request: &wiremock::Request| {
            let body: Value = serde_json::from_slice(&request.body).unwrap_or_default();
            let result = if request.url.path().ends_with("/getUpdates") {
                let from = body["offset"].as_i64().unwrap_or(0);
                let waiting = listed.lock().unwrap();
                Value::Array(
                    waiting
                        .iter()
                        .filter(|u| u["update_id"].as_i64().unwrap() >= from)
                        .cloned()
                        .collect(),
                )
            } else {
                json!({})
            };
            ResponseTemplate::new(200)
                .set_body_json(json!({"ok": true, "result": result}))
                .set_delay(std::time::Duration::from_millis(30))
        })
        .mount(&bot)
        .await;
    let host = Host::new(Start {
        api: Some(bot.uri()),
        ..Start::default()
    })
    .await;
    let supervisor = tokio::spawn(
        host.runtime
            .clone()
            .supervise(&host._personas, host.engine.clone()),
    );
    let token = |value: &str| Some(json!({ "token": value }));
    host.send("PUT", TOKEN_PATH, token("111:a-never-shown"))
        .await;
    host.save(channel()).await;
    until_polled(&bot, "111:a-never-shown", 1).await;
    let message = |id: i64| {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        json!({"update_id": id, "message": {"message_id": id, "date": now, "text": "/new",
            "chat": {"id": 4242, "type": "private"}, "from": {"id": 4242, "is_bot": false}}})
    };
    let answers = async || {
        let requests = bot.received_requests().await.unwrap();
        requests
            .iter()
            .filter(|r| r.url.path().ends_with("/sendMessage"))
            .filter(|r| String::from_utf8_lossy(&r.body).contains("Conversation closed."))
            .count()
    };
    let until = async |count: usize| {
        for _ in 0..200 {
            if answers().await >= count {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        panic!("no answer {count}");
    };
    queue.lock().unwrap().push(message(10));
    until(1).await;
    host.send("PUT", TOKEN_PATH, token("111:b-never-shown"))
        .await;
    until_polled(&bot, "111:b-never-shown", 2).await;
    assert_eq!(answers().await, 1);
    queue.lock().unwrap().push(message(11));
    until(2).await;
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert_eq!(answers().await, 2);
    supervisor.abort();
}

// Given a channel whose sends to Telegram never come back
// When the owner turns it off while one is under way
// Then the save answers at once
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn saving_never_waits_for_what_is_being_sent() {
    let bot = MockServer::start().await;
    let queue: std::sync::Arc<std::sync::Mutex<Vec<Value>>> = Default::default();
    let listed = queue.clone();
    Mock::given(method("POST"))
        .respond_with(move |request: &wiremock::Request| {
            if request.url.path().ends_with("/sendMessage") {
                return ResponseTemplate::new(200).set_delay(std::time::Duration::from_secs(60));
            }
            if request.url.path().ends_with("/chat/completions") {
                let chunk = json!({"choices": [{"index": 0, "finish_reason": "stop",
                    "delta": {"content": "Noté."}}]});
                return ResponseTemplate::new(200).set_body_raw(
                    format!("data: {chunk}\n\ndata: [DONE]\n\n"),
                    "text/event-stream",
                );
            }
            let body: Value = serde_json::from_slice(&request.body).unwrap_or_default();
            let from = body["offset"].as_i64().unwrap_or(0);
            let result = if request.url.path().ends_with("/getUpdates") {
                let waiting = listed.lock().unwrap();
                let fresh = waiting
                    .iter()
                    .filter(|u| u["update_id"].as_i64().unwrap() >= from);
                Value::Array(fresh.cloned().collect())
            } else {
                json!({})
            };
            ResponseTemplate::new(200)
                .set_body_json(json!({"ok": true, "result": result}))
                .set_delay(std::time::Duration::from_millis(30))
        })
        .mount(&bot)
        .await;
    let host = Host::new(Start {
        api: Some(bot.uri()),
        model: Some(bot.uri()),
        ..Start::default()
    })
    .await;
    let supervisor = tokio::spawn(
        host.runtime
            .clone()
            .supervise(&host._personas, host.engine.clone()),
    );
    host.send(
        "PUT",
        TOKEN_PATH,
        Some(json!({"token": "111:a-never-shown"})),
    )
    .await;
    host.save(channel()).await;
    until_polled(&bot, "111:a-never-shown", 1).await;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    queue
        .lock()
        .unwrap()
        .push(json!({"update_id": 10, "message": {"message_id": 10,
        "date": now, "text": "Bonjour", "chat": {"id": 4242, "type": "private"},
        "from": {"id": 4242, "is_bot": false}}}));
    let sending = async {
        loop {
            let requests = bot.received_requests().await.unwrap();
            // The persona's answer, which the follower sends.
            if requests.iter().any(|r| {
                r.url.path().ends_with("/sendMessage")
                    && String::from_utf8_lossy(&r.body).contains("Noté.")
            }) {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), sending)
        .await
        .expect("something is being sent");
    let mut off = channel();
    off["enabled"] = json!(false);
    let (_, off) = tokio::time::timeout(std::time::Duration::from_secs(5), host.save(off))
        .await
        .expect("the save does not wait for the send");
    assert_eq!(off["channel_running"], false, "{off}");
    supervisor.abort();
}

// Given a tool server whose header names the bot token's secret
// When the owner replaces or forgets the token on the Telegram screen
// Then each is refused naming the server until confirmed, then put in service there too
#[tokio::test]
async fn a_token_something_else_names_is_changed_on_confirmation_only() {
    let declared = json!({"keyed": {"withnav": {"type": "http", "url": "http://127.0.0.1:9/mcp",
        "headers": {"Authorization": "Bearer {secret:telegram_bot_token}"}}}});
    let host = Host::new(Start {
        keyed: Some(declared.to_string()),
        ..Start::default()
    })
    .await;
    bosco::secrets::set(&host.dirs.config_dir, "telegram_bot_token", "111:first").unwrap();
    let held = || {
        host._personas
            .service(&Persona::Budget)
            .unwrap()
            .mcp_statuses()
            .iter()
            .any(|server| server.server_id == "keyed")
    };
    let stored = || bosco::secrets::get(&host.dirs.config_dir, "telegram_bot_token").unwrap();
    let body = || Some(json!({"token": "222:second"}));
    for (method, body) in [("PUT", body()), ("DELETE", None)] {
        let (status, refused) = host.send(method, TOKEN_PATH, body).await;
        assert_eq!(status, StatusCode::CONFLICT, "{method}: {refused}");
        assert_eq!(refused["code"], "secret_in_use", "{refused}");
        assert_eq!(refused["errors"][0]["message"], "keyed", "{refused}");
        assert_eq!(stored().as_deref(), Some("111:first"));
    }
    let confirmed = format!("{TOKEN_PATH}?confirm=true");
    let (status, said) = host
        .send("PUT", &confirmed, self::body_of("222:second"))
        .await;
    assert_eq!(status, StatusCode::OK, "{said}");
    assert!(held(), "connected again with the new value");
    let (status, said) = host.send("DELETE", &confirmed, None).await;
    assert_eq!(status, StatusCode::OK, "{said}");
    assert_eq!(stored(), None);
    assert!(!held(), "the server naming it is withdrawn");
}

fn body_of(token: &str) -> Option<Value> {
    Some(json!({ "token": token }))
}
