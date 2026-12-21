//! The coordinator served through WithNav's `/v1` session API on a real loopback socket, against
//! a scripted fake model. Every directory is a temporary one: no owner data, no real model, no
//! real credential.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use assistant_poc_coordinator::{
    CONTRACT, Coordinator, CoordinatorDirs, InstinctBridge, ModelBridge, TOOLS, composition,
    instinct_unavailable, prepare_settings,
};
use serde_json::{Value, json};
use wiremock::matchers::{body_string_contains, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const FAKE_KEY: &str = "fake-test-key-not-a-credential";

struct Fixture {
    _root: tempfile::TempDir,
    root: PathBuf,
    dirs: CoordinatorDirs,
    workspace: PathBuf,
    base: String,
    token: String,
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    served: Option<tokio::task::JoinHandle<anyhow::Result<()>>>,
}

impl Fixture {
    async fn start(provider: &MockServer) -> Self {
        Self::start_with(provider, None).await
    }

    /// `coordinator_model`: the coordinator's own model name at the same endpoint, as
    /// `ASSISTANT_POC_COORDINATOR_MODEL` sets it; `None` is the single-model configuration.
    async fn start_with(provider: &MockServer, coordinator_model: Option<&str>) -> Self {
        let root_dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(root_dir.path()).unwrap();
        let dirs = CoordinatorDirs {
            config_dir: root.join("config"),
            data_dir: root.join("data"),
            workspace: root.join("assistant"),
        };
        dirs.create().unwrap();
        let bridge = ModelBridge::new(
            &format!("{}/v1/chat/completions", provider.uri()),
            "fake-model",
        )
        .unwrap();
        let bridge = match coordinator_model {
            Some(model) => bridge.with_coordinator(model).unwrap(),
            None => bridge,
        };
        bridge.write(&dirs).unwrap();
        // The bridged catalogue reads its key from the environment; a test must not set a
        // process variable, so the fake key goes to this temporary home's auth store instead.
        withnav::provider::auth::set_key(&dirs.config_dir, "assistant-poc", FAKE_KEY).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bind = listener.local_addr().unwrap();
        let token = withnav::server::owner::generate_token().unwrap();
        let coordinator = Coordinator::start(
            &dirs,
            bind,
            token.clone(),
            Some(bridge.coordinator_alias()),
            Arc::new(withnav::provider::openai::ClientCache::new()),
        )
        .unwrap();
        let workspace = coordinator.workspace().to_path_buf();
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let served = tokio::spawn(coordinator.serve(listener, async {
            let _ = rx.await;
        }));
        Self {
            _root: root_dir,
            root,
            dirs,
            workspace,
            base: format!("http://{bind}"),
            token,
            shutdown: Some(tx),
            served: Some(served),
        }
    }

    fn client(&self) -> reqwest::Client {
        reqwest::Client::builder().no_proxy().build().unwrap()
    }

    fn post(&self, route: &str, body: &Value) -> reqwest::RequestBuilder {
        self.client()
            .post(format!("{}{route}", self.base))
            .bearer_auth(&self.token)
            .json(body)
    }

    async fn create_session(&self) -> String {
        let response = self
            .post("/v1/sessions", &json!({"workspace": self.workspace}))
            .send()
            .await
            .unwrap();
        let status = response.status();
        let body: Value = response.json().await.unwrap();
        assert_eq!(status, 200, "{body}");
        body["session_id"].as_str().unwrap().to_owned()
    }

    async fn say(&self, id: &str, text: &str) {
        let response = self
            .post(
                &format!("/v1/sessions/{id}/messages"),
                &json!({"target_actor_id": "agent:main", "mode": "next-turn",
                        "content": [{"type": "text", "text": text}]}),
            )
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200, "{:?}", response.text().await);
    }

    async fn events(
        &self,
        id: &str,
        until: impl Fn(&[(String, String)]) -> bool,
    ) -> Vec<(String, String)> {
        read_events(self.base.clone(), self.token.clone(), id.to_owned(), until).await
    }

    async fn stop(mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        if let Some(served) = self.served.take() {
            tokio::time::timeout(Duration::from_secs(20), served)
                .await
                .expect("the server stops")
                .unwrap()
                .unwrap();
        }
    }
}

/// Reads a session's event stream until `until` holds for its `(kind, data)` frames.
async fn read_events(
    base: String,
    token: String,
    id: String,
    until: impl Fn(&[(String, String)]) -> bool,
) -> Vec<(String, String)> {
    let mut response = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .get(format!("{base}/v1/sessions/{id}/events"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let mut buffer = String::new();
    let mut frames = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let chunk = tokio::time::timeout_at(deadline, response.chunk())
            .await
            .unwrap_or_else(|_| panic!("no expected event in time: {frames:?}"))
            .unwrap();
        let Some(chunk) = chunk else {
            panic!("stream ended early: {frames:?}");
        };
        buffer.push_str(&String::from_utf8_lossy(&chunk));
        while let Some(end) = buffer.find("\n\n") {
            let raw: String = buffer.drain(..end + 2).collect();
            let data: String = raw
                .lines()
                .filter_map(|l| l.strip_prefix("data:"))
                .map(str::trim)
                .collect();
            if let Ok(value) = serde_json::from_str::<Value>(&data)
                && let Some(kind) = value["kind"].as_str()
            {
                frames.push((kind.to_owned(), data.clone()));
                if until(&frames) {
                    return frames;
                }
            }
        }
    }
}

fn has(frames: &[(String, String)], kind: &str) -> bool {
    frames.iter().any(|(k, _)| k == kind)
}

fn says(text: &str) -> ResponseTemplate {
    let chunk = json!({"choices": [{"index": 0, "finish_reason": "stop",
        "delta": {"content": text}}]});
    ResponseTemplate::new(200).set_body_raw(
        format!("data: {chunk}\n\ndata: [DONE]\n\n"),
        "text/event-stream",
    )
}

fn calls(tool: &str, args: Value) -> ResponseTemplate {
    let chunk = json!({"choices": [{"index": 0, "finish_reason": "tool_calls",
        "delta": {"tool_calls": [{"index": 0, "id": "call_1",
            "function": {"name": tool, "arguments": args.to_string()}}]}}]});
    ResponseTemplate::new(200).set_body_raw(
        format!("data: {chunk}\n\ndata: [DONE]\n\n"),
        "text/event-stream",
    )
}

async fn chat_requests(provider: &MockServer) -> Vec<(Value, Option<String>)> {
    provider
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.method.as_str() == "POST")
        .map(|r| {
            let auth = r
                .headers
                .get("authorization")
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            (serde_json::from_slice(&r.body).unwrap(), auth)
        })
        .collect()
}

// Given a coordinator served on loopback with a fake model
// When the owner talks to it through WithNav's session API
// Then the reply streams as WithNav events, replays from history, and the request carried the
//   French persona, the registry tools and only the fake key
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_conversation_runs_through_the_withnav_session_api() {
    let provider = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(says("Bonjour, je suis votre coordinateur."))
        .mount(&provider)
        .await;
    let fixture = Fixture::start(&provider).await;

    // No token: refused. A session outside the coordinator's workspace: refused.
    let anonymous = fixture
        .client()
        .get(format!("{}/v1/sessions", fixture.base))
        .query(&[("workspace", fixture.workspace.to_str().unwrap())])
        .send()
        .await
        .unwrap();
    assert_eq!(anonymous.status(), 401);
    let elsewhere = fixture
        .post("/v1/sessions", &json!({"workspace": fixture.root}))
        .send()
        .await
        .unwrap();
    assert_eq!(elsewhere.status(), 403);
    let anonymous_create = fixture
        .client()
        .post(format!("{}/v1/sessions", fixture.base))
        .json(&json!({"workspace": fixture.workspace}))
        .send()
        .await
        .unwrap();
    assert_eq!(anonymous_create.status(), 401);

    let id = fixture.create_session().await;
    let reader = tokio::spawn(read_events(
        fixture.base.clone(),
        fixture.token.clone(),
        id.clone(),
        |f| has(f, "turn.end"),
    ));
    tokio::time::sleep(Duration::from_millis(200)).await;
    fixture.say(&id, "Bonjour").await;
    let live = reader.await.unwrap();
    assert!(
        live.iter()
            .any(|(_, data)| data.contains("Bonjour, je suis votre coordinateur.")),
        "{live:?}"
    );

    // History: a fresh connection replays the stored turn from the start.
    let replayed = fixture.events(&id, |f| has(f, "turn.end")).await;
    assert_eq!(replayed[0].0, "session.start");
    assert!(
        replayed
            .iter()
            .any(|(_, data)| data.contains("Bonjour, je suis votre coordinateur."))
    );
    let listed: Value = fixture
        .client()
        .get(format!("{}/v1/sessions", fixture.base))
        .bearer_auth(&fixture.token)
        .query(&[("workspace", fixture.workspace.to_str().unwrap())])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(listed.to_string().contains(&id), "{listed}");

    let requests = chat_requests(&provider).await;
    assert_eq!(requests.len(), 1, "{requests:?}");
    let (request, auth) = &requests[0];
    assert_eq!(auth.as_deref(), Some(&*format!("Bearer {FAKE_KEY}")));
    assert_eq!(request["model"], "fake-model");
    let system = request["messages"][0]["content"].to_string();
    assert!(system.contains("Tu es le coordinateur"), "{system}");
    let tools: Vec<&str> = request["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["function"]["name"].as_str())
        .collect();
    for tool in ["read", "write", "edit", "grep", "glob", "fetch", "bash"] {
        assert!(tools.contains(&tool), "{tool} missing from {tools:?}");
    }
    assert!(tools.iter().all(|t| TOOLS.contains(t)), "{tools:?}");

    // Pairing: the owner token mints a code, the browser exchanges it once for its own
    // credential, which reaches the session routes but not the owner-only ones.
    let minted: Value = fixture
        .post("/v1/pair", &json!({"workspaces": [fixture.workspace]}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let code = minted["code"].as_str().unwrap();
    let exchange = |code: String| {
        fixture
            .client()
            .post(format!("{}/v1/pair/exchange", fixture.base))
            .json(&json!({"code": code}))
            .send()
    };
    // A page on another origin (the prototype's own port, any site) cannot exchange a code,
    // and gets no CORS grant: the code stays usable by the coordinator's own origin only.
    let port = fixture.base.rsplit(':').next().unwrap().to_owned();
    for foreign in [
        "http://127.0.0.1:8790",
        "http://localhost:8790",
        "https://evil.example",
        "null",
    ] {
        let refused = fixture
            .client()
            .post(format!("{}/v1/pair/exchange", fixture.base))
            .header("origin", foreign)
            .json(&json!({"code": code}))
            .send()
            .await
            .unwrap();
        assert_eq!(refused.status(), 403, "{foreign}");
        assert!(
            refused
                .headers()
                .get("access-control-allow-origin")
                .is_none()
        );
    }
    let wrong_host = fixture
        .client()
        .post(format!("{}/v1/pair/exchange", fixture.base))
        .header("host", "evil.example")
        .json(&json!({"code": code}))
        .send()
        .await
        .unwrap();
    assert_eq!(wrong_host.status(), 421);
    let same_origin = fixture
        .client()
        .post(format!("{}/v1/pair/exchange", fixture.base))
        .header("origin", format!("http://127.0.0.1:{port}"))
        .json(&json!({"code": code}))
        .send()
        .await
        .unwrap();
    assert_eq!(same_origin.status(), 200);
    let exchanged: Value = same_origin.json().await.unwrap();
    let credential = exchanged["credential"].as_str().unwrap().to_owned();
    assert_eq!(exchange(code.to_owned()).await.unwrap().status(), 403);
    let as_browser = fixture
        .client()
        .get(format!("{}/v1/sessions", fixture.base))
        .bearer_auth(&credential)
        .query(&[("workspace", fixture.workspace.to_str().unwrap())])
        .send()
        .await
        .unwrap();
    assert_eq!(as_browser.status(), 200);
    let browser_mints = fixture
        .client()
        .post(format!("{}/v1/pair", fixture.base))
        .bearer_auth(&credential)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(browser_mints.status(), 401);

    // The permission bypass is refused, by its route and by its command.
    let bypass = fixture
        .post(
            &format!("/v1/sessions/{id}/bypass"),
            &json!({"enabled": true}),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(bypass.status(), 403);
    let command = fixture
        .post(
            &format!("/v1/sessions/{id}/commands"),
            &json!({"name": "bypass", "arguments": "on"}),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(command.status(), 403);

    // The key never reached the coordinator's files.
    // (auth.json is this test's own stand-in for the environment variable.)
    for dir in [&fixture.dirs.config_dir, &fixture.dirs.data_dir] {
        assert_key_absent(dir);
    }
    fixture.stop().await;
}

// Given a coordinator whose model asks to write in its workspace, or to read outside it
// When the turn reaches the tool call
// Then WithNav asks the owner and nothing runs before an answer
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_write_or_an_outside_read_asks_the_owner() {
    let provider = MockServer::start().await;
    let fixture_root = tempfile::tempdir().unwrap();
    let outside = std::fs::canonicalize(fixture_root.path())
        .unwrap()
        .join("secret.txt");
    std::fs::write(&outside, "outside").unwrap();
    let fixture = Fixture::start(&provider).await;
    let note = fixture.workspace.join("note.txt");
    Mock::given(method("POST"))
        .and(body_string_contains("MARK_WRITE"))
        .respond_with(calls(
            "write",
            json!({"path": note, "content": "écrit sans accord"}),
        ))
        .mount(&provider)
        .await;
    Mock::given(method("POST"))
        .and(body_string_contains("MARK_READ_OUTSIDE"))
        .respond_with(calls("read", json!({"path": outside})))
        .mount(&provider)
        .await;

    for (marker, tool) in [("MARK_WRITE", "write"), ("MARK_READ_OUTSIDE", "read")] {
        let id = fixture.create_session().await;
        fixture.say(&id, marker).await;
        let frames = fixture
            .events(&id, |f| {
                has(f, "permission.requested") || has(f, "turn.end")
            })
            .await;
        let asked = frames
            .iter()
            .find(|(kind, _)| kind == "permission.requested")
            .unwrap_or_else(|| panic!("{tool}: no permission asked: {frames:?}"));
        let asked: Value = serde_json::from_str(&asked.1).unwrap();
        assert_eq!(asked["payload"]["tool"], tool, "{asked}");
        assert_eq!(asked["payload"]["agent"], "coordinator", "{asked}");
        assert!(!has(&frames, "tool.post_call"), "{frames:?}");
        let stopped = fixture
            .post(&format!("/v1/sessions/{id}/stop"), &json!({}))
            .send()
            .await
            .unwrap();
        assert!(stopped.status().is_success(), "{}", stopped.status());
    }
    assert!(!note.exists(), "the write ran without the owner's answer");
    fixture.stop().await;
}

fn assert_key_absent(dir: &Path) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            assert_key_absent(&path);
        } else if path.file_name().is_some_and(|n| n != "auth.json") {
            let bytes = std::fs::read(&path).unwrap_or_default();
            assert!(
                !String::from_utf8_lossy(&bytes).contains(FAKE_KEY),
                "{} holds the key",
                path.display()
            );
        }
    }
}

#[test]
fn the_composition_holds_the_persona_and_only_the_registry_tools() {
    let host = composition(Some("assistant-poc/m".into()));
    assert_eq!(&*host.contract, CONTRACT);
    assert!(!host.local_instructions);
    for tool in TOOLS {
        assert!(host.permits(tool), "{tool}");
    }
    for tool in ["task", "mcp__thunderbird__read", "secret", "anything"] {
        assert!(!host.permits(tool), "{tool}");
    }
    let agents = host.agents.as_ref().unwrap();
    let agent = agents.get("coordinator").unwrap();
    assert_eq!(agent.model.as_deref(), Some("assistant-poc/m"));
    assert_eq!(agents.all().count(), 1);
}

#[test]
fn the_model_bridge_names_the_key_variable_and_refuses_an_unknown_url() {
    let bridge = ModelBridge::new("http://127.0.0.1:9/v1/chat/completions", "m").unwrap();
    assert_eq!(bridge.base_url, "http://127.0.0.1:9/v1");
    assert_eq!(bridge.alias(), "assistant-poc/m");
    let catalog = bridge.catalog().to_string();
    assert!(catalog.contains("ASSISTANT_POC_API_KEY"));
    assert!(!catalog.contains("api_key\""), "{catalog}");
    assert!(ModelBridge::new("http://127.0.0.1:9/v1", "m").is_err());
    assert!(ModelBridge::new("http://127.0.0.1:9/v1/chat/completions", " ").is_err());
    // Without a coordinator model the coordinator runs on the one bridged model.
    assert_eq!(bridge.coordinator_alias(), "assistant-poc/m");
}

// Given the bridged mail model and a separate coordinator model at the same endpoint
// When the catalogue is built
// Then both chat models are in it on the one provider and key variable, the coordinator alias
//   names the coordinator model, the mail model keeps its alias, and a blank name is refused
#[test]
fn a_coordinator_model_joins_the_catalogue_beside_the_mail_model() {
    let bridge = ModelBridge::new("http://127.0.0.1:9/v1/chat/completions", "mail")
        .unwrap()
        .with_coordinator(" strong ")
        .unwrap();
    assert_eq!(bridge.alias(), "assistant-poc/mail");
    assert_eq!(bridge.coordinator_alias(), "assistant-poc/strong");
    let catalog = bridge.catalog();
    for (alias, model) in [
        ("assistant-poc/mail", "mail"),
        ("assistant-poc/strong", "strong"),
    ] {
        let entry = &catalog["models"][alias];
        assert_eq!(entry["model"], model, "{catalog}");
        assert_eq!(entry["provider"], "assistant-poc", "{catalog}");
        assert_eq!(entry["supports_tools"], true, "{catalog}");
    }
    assert_eq!(
        catalog["providers"].as_object().unwrap().len(),
        1,
        "{catalog}"
    );
    assert!(
        ModelBridge::new("http://127.0.0.1:9/v1/chat/completions", "mail")
            .unwrap()
            .with_coordinator("  ")
            .is_err()
    );
}

// Given a coordinator whose catalogue holds a mail model and a separate coordinator model
// When the owner talks to it
// Then the request goes to the coordinator model, not the mail model
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_coordinator_runs_on_its_own_model_when_one_is_set() {
    let provider = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(says("Bonjour."))
        .mount(&provider)
        .await;
    let fixture = Fixture::start_with(&provider, Some("fake-coordinator-model")).await;
    let id = fixture.create_session().await;
    fixture.say(&id, "Bonjour").await;
    fixture.events(&id, |f| has(f, "turn.end")).await;
    let requests = chat_requests(&provider).await;
    assert_eq!(requests.len(), 1, "{requests:?}");
    assert_eq!(requests[0].0["model"], "fake-coordinator-model");
    fixture.stop().await;
}

// Given the owner's decision model opted in beside the chat model
// When the catalogue is written and config.json does or does not assign it to the Instinct layer
// Then the decision model joins with the systemone API on its own provider and key variable, a
//   chat URL is refused as its endpoint, and the layer resolves only once the owner assigns it
#[test]
fn the_decision_model_joins_the_catalogue_but_runs_only_once_assigned() {
    assert!(InstinctBridge::new("http://127.0.0.1:9/v1/chat/completions", "d").is_err());
    assert!(InstinctBridge::new("http://127.0.0.1:9/v1/systemone", " ").is_err());
    let instinct = InstinctBridge::new("http://127.0.0.1:9/v1/systemone/", "d").unwrap();
    assert_eq!(instinct.base_url, "http://127.0.0.1:9/v1");
    let bridge = ModelBridge::new("http://127.0.0.1:9/v1/chat/completions", "m")
        .unwrap()
        .with_instinct(instinct.clone());
    let catalog = bridge.catalog();
    let model = &catalog["models"][instinct.alias()];
    assert_eq!(model["api"], "systemone", "{catalog}");
    assert_eq!(
        catalog["providers"][model["provider"].as_str().unwrap()]["api_key_env"],
        "ASSISTANT_POC_INSTINCT_API_KEY"
    );
    assert!(catalog["models"]["assistant-poc/m"].get("api").is_none());

    let root = tempfile::tempdir().unwrap();
    let dirs = CoordinatorDirs {
        config_dir: root.path().join("config"),
        data_dir: root.path().join("data"),
        workspace: root.path().join("assistant"),
    };
    dirs.create().unwrap();
    bridge.write(&dirs).unwrap();
    prepare_settings(&dirs).unwrap();
    let reason = instinct_unavailable(&dirs).expect("no layer assigned");
    assert!(reason.contains("instinct"), "{reason}");
    std::fs::write(
        dirs.config_dir.join("config.json"),
        json!({"default_agent": "coordinator", "layers": {"instinct": instinct.alias()}})
            .to_string(),
    )
    .unwrap();
    assert_eq!(instinct_unavailable(&dirs), None);
}

#[test]
fn settings_refuse_yolo_and_another_default_agent() {
    let root = tempfile::tempdir().unwrap();
    let dirs = CoordinatorDirs {
        config_dir: root.path().join("config"),
        data_dir: root.path().join("data"),
        workspace: root.path().join("assistant"),
    };
    dirs.create().unwrap();
    prepare_settings(&dirs).unwrap();
    let config = dirs.config_dir.join("config.json");
    std::fs::write(&config, r#"{"default_agent":"coordinator","yolo":true}"#).unwrap();
    assert!(prepare_settings(&dirs).is_err());
    std::fs::write(&config, r#"{"default_agent":"build"}"#).unwrap();
    assert!(prepare_settings(&dirs).is_err());
}

#[test]
fn directories_must_stay_apart_from_withnav() {
    let dirs = CoordinatorDirs {
        config_dir: PathBuf::from("/x/config/withnav/sub"),
        data_dir: PathBuf::from("/x/data"),
        workspace: PathBuf::from("/x/ws"),
    };
    assert!(
        dirs.check_apart_from(&[PathBuf::from("/x/config/withnav")])
            .is_err()
    );
    assert!(dirs.check_apart_from(&[PathBuf::from("/y")]).is_ok());
    assert!(dirs.check_apart_from(&[PathBuf::from("/x")]).is_err());
}

#[cfg(unix)]
#[test]
fn created_directories_are_private() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let dirs = CoordinatorDirs {
        config_dir: root.path().join("config"),
        data_dir: root.path().join("data"),
        workspace: root.path().join("assistant"),
    };
    dirs.create().unwrap();
    for dir in [&dirs.config_dir, &dirs.data_dir, &dirs.workspace] {
        let mode = std::fs::metadata(dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700, "{}", dir.display());
    }
}

#[test]
fn bridged_catalog_is_written_private() {
    let root = tempfile::tempdir().unwrap();
    let dirs = CoordinatorDirs {
        config_dir: root.path().join("config"),
        data_dir: root.path().join("data"),
        workspace: root.path().join("assistant"),
    };
    dirs.create().unwrap();
    ModelBridge::new("http://127.0.0.1:9/v1/chat/completions", "m")
        .unwrap()
        .write(&dirs)
        .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dirs.models_path())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }
}
