//! The prototype's MCP bridge, end to end: a prototype `App` (on a temporary state file, with a
//! fake model) serves its read-only tools on a loopback socket; a coordinator started with the
//! bridge reaches them through WithNav's MCP manager, inside a `/v1` session driven by a
//! scripted fake model, and only after the owner's answer to WithNav's permission request.
//! Every directory is temporary: no owner data, no real model, no real credential.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use assistant_poc_app::test_support::{Harness, NOW};
use assistant_poc_coordinator::bridge::{self, BridgeLink};
use assistant_poc_coordinator::{Coordinator, CoordinatorDirs, InstinctBridge, ModelBridge, n1};
use serde_json::{Value, json};
use wiremock::matchers::{body_string_contains, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const FAKE_KEY: &str = "fake-test-key-not-a-credential";
/// A workflow name only the prototype's `App` holds: seeing it in a tool result proves the
/// result was read from that instance.
const MARKER: &str = "Marqueur-du-pont-7Q4";

struct Fixture {
    _root: tempfile::TempDir,
    dirs: CoordinatorDirs,
    harness: Harness,
    workspace: PathBuf,
    base: String,
    token: String,
    poc_base: String,
    bridge_token: String,
    poc_port: u16,
}

impl Fixture {
    async fn start(provider: &MockServer) -> Self {
        Self::start_with(provider, None, None).await
    }

    /// `n1_prefix`: declare N1 (this package's binary, `n1-mcp`), naming its scopes with it.
    async fn start_with(
        provider: &MockServer,
        thunderbird: Option<Value>,
        n1_prefix: Option<&str>,
    ) -> Self {
        Self::start_full(provider, thunderbird, n1_prefix, None, None).await
    }

    /// `owner_mcp`: the `mcp` object written to the coordinator's `config.json`, the owner's
    /// own servers; each one is awaited until ready. `instinct`: a System One endpoint URL whose
    /// decision model joins the catalogue and is assigned to `layers.instinct` in `config.json`.
    async fn start_full(
        provider: &MockServer,
        thunderbird: Option<Value>,
        n1_prefix: Option<&str>,
        owner_mcp: Option<Value>,
        instinct: Option<String>,
    ) -> Self {
        let root_dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(root_dir.path()).unwrap();
        let dirs = CoordinatorDirs {
            config_dir: root.join("config"),
            data_dir: root.join("data"),
            workspace: root.join("assistant"),
        };
        dirs.create().unwrap();
        let owner_servers: Vec<String> = owner_mcp
            .as_ref()
            .and_then(Value::as_object)
            .map(|servers| servers.keys().cloned().collect())
            .unwrap_or_default();
        let instinct =
            instinct.map(|url| InstinctBridge::new(&url, "fake-decision-model").unwrap());
        if owner_mcp.is_some() || instinct.is_some() {
            let mut config = json!({"default_agent": "coordinator"});
            if let Some(servers) = owner_mcp {
                config["mcp"] = servers;
            }
            if let Some(instinct) = &instinct {
                config["layers"] = json!({"instinct": instinct.alias()});
            }
            std::fs::write(dirs.config_dir.join("config.json"), config.to_string()).unwrap();
        }

        // The prototype side: its App, and the bridge over that same instance.
        let harness = Harness::new(&root.join("state.sqlite3"), NOW).await;
        let bridge_token = bridge::load_or_create_token(&dirs).unwrap();
        let poc_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let poc_port = poc_listener.local_addr().unwrap().port();
        let poc_router = bridge::router(harness.app.clone(), bridge_token.clone(), poc_port);
        tokio::spawn(async move { axum::serve(poc_listener, poc_router).await });

        // The coordinator side, which reads the same token file.
        let model = ModelBridge::new(
            &format!("{}/v1/chat/completions", provider.uri()),
            "fake-model",
        )
        .unwrap();
        let model = match instinct {
            Some(instinct) => model.with_instinct(instinct),
            None => model,
        };
        model.write(&dirs).unwrap();
        withnav::provider::auth::set_key(&dirs.config_dir, "assistant-poc", FAKE_KEY).unwrap();
        withnav::provider::auth::set_key(&dirs.config_dir, "assistant-poc-instinct", FAKE_KEY)
            .unwrap();
        let mut link =
            BridgeLink::new(poc_port, bridge::load_or_create_token(&dirs).unwrap()).unwrap();
        let expect_thunderbird = thunderbird.is_some();
        if let Some(declaration) = thunderbird {
            link = link.with_thunderbird(declaration);
        }
        if let Some(prefix) = n1_prefix {
            link = link.with_n1(vec![
                env!("CARGO_BIN_EXE_assistant-poc-coordinator").to_owned(),
                "n1-mcp".into(),
                "--unit-prefix".into(),
                prefix.to_owned(),
            ]);
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bind = listener.local_addr().unwrap();
        let token = withnav::server::owner::generate_token().unwrap();
        let coordinator = Coordinator::start_with_bridge(
            &dirs,
            bind,
            token.clone(),
            Some(model.alias()),
            Arc::new(withnav::provider::openai::ClientCache::new()),
            &link,
        )
        .unwrap();
        let workspace = coordinator.workspace().to_path_buf();
        tokio::spawn(coordinator.serve(listener, std::future::pending()));
        let fixture = Self {
            _root: root_dir,
            dirs: dirs.clone(),
            harness,
            workspace,
            base: format!("http://{bind}"),
            token,
            poc_base: format!("http://127.0.0.1:{poc_port}"),
            bridge_token,
            poc_port,
        };
        fixture
            .wait_ready(bridge::SERVER, bridge::TOOLS.len())
            .await;
        if expect_thunderbird {
            fixture
                .wait_ready(bridge::THUNDERBIRD, bridge::THUNDERBIRD_TOOLS.len())
                .await;
        }
        if n1_prefix.is_some() {
            fixture.wait_ready(n1::SERVER, 1).await;
        }
        for id in &owner_servers {
            fixture.wait_ready(id, 1).await;
        }
        fixture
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

    async fn wait_ready(&self, id: &str, tools: usize) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            let status: Value = self
                .client()
                .get(format!("{}/v1/mcp", self.base))
                .bearer_auth(&self.token)
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            let server = status["servers"]
                .as_array()
                .and_then(|s| s.iter().find(|s| s["server_id"] == id).cloned());
            if let Some(server) = &server
                && server["state"] == "ready"
            {
                assert_eq!(server["tool_count"], tools, "{server}");
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the bridge never became ready: {status}"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    async fn create_session(&self) -> String {
        let response = self
            .post("/v1/sessions", &json!({"workspace": self.workspace}))
            .send()
            .await
            .unwrap();
        let body: Value = response.json().await.unwrap();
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
        until: impl Fn(&[(String, Value)]) -> bool,
    ) -> Vec<(String, Value)> {
        let mut response = self
            .client()
            .get(format!("{}/v1/sessions/{id}/events", self.base))
            .bearer_auth(&self.token)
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
                .unwrap()
                .unwrap_or_else(|| panic!("stream ended early: {frames:?}"));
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
                    frames.push((kind.to_owned(), value.clone()));
                    if until(&frames) {
                        return frames;
                    }
                }
            }
        }
    }

    /// Runs one turn whose model calls `tool`, answers WithNav's permission request with
    /// `decision`, and returns the permission request and the tool message the model got back.
    async fn turn(
        &self,
        provider: &MockServer,
        marker: &str,
        tool: &str,
        decision: &str,
    ) -> (Value, String) {
        let id = self.create_session().await;
        self.say(&id, marker).await;
        let frames = self
            .events(&id, |f| {
                has(f, "permission.requested") || has(f, "turn.end")
            })
            .await;
        let asked = frames
            .iter()
            .find(|(kind, _)| kind == "permission.requested")
            .map(|(_, v)| v.clone())
            .unwrap_or_else(|| panic!("{tool}: no permission asked: {frames:?}"));
        assert!(!has(&frames, "tool.post_call"), "{frames:?}");
        let request_id = asked["payload"]["request_id"].as_str().unwrap();
        let answered = self
            .post(
                &format!("/v1/sessions/{id}/permissions/{request_id}"),
                &json!({"decision": decision}),
            )
            .send()
            .await
            .unwrap();
        assert!(answered.status().is_success(), "{}", answered.status());
        // The replay starts with the turn that yielded to the permission request.
        self.events(&id, finished).await;
        let tool_message = chat_requests(provider)
            .await
            .iter()
            .filter(|r| r.to_string().contains(marker))
            .flat_map(|r| r["messages"].as_array().cloned().unwrap_or_default())
            .find(|m| m["role"] == "tool")
            .map(|m| m["content"].to_string())
            .unwrap_or_else(|| panic!("{tool}: no tool result reached the model"));
        (asked, tool_message)
    }
}

/// Whether a turn ended other than by yielding to a permission request.
fn finished(frames: &[(String, Value)]) -> bool {
    frames
        .iter()
        .any(|(k, v)| k == "turn.end" && v["payload"]["outcome"] != "yielded")
}

fn has(frames: &[(String, Value)], kind: &str) -> bool {
    frames.iter().any(|(k, _)| k == kind)
}

fn sse(chunk: Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(
        format!("data: {chunk}\n\ndata: [DONE]\n\n"),
        "text/event-stream",
    )
}

fn says(text: &str) -> ResponseTemplate {
    sse(json!({"choices": [{"index": 0, "finish_reason": "stop",
        "delta": {"content": text}}]}))
}

fn calls(tool: &str, args: &Value) -> ResponseTemplate {
    sse(
        json!({"choices": [{"index": 0, "finish_reason": "tool_calls",
        "delta": {"tool_calls": [{"index": 0, "id": "call_1",
            "function": {"name": tool, "arguments": args.to_string()}}]}}]}),
    )
}

async fn chat_requests(provider: &MockServer) -> Vec<Value> {
    provider
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.method.as_str() == "POST")
        .filter_map(|r| serde_json::from_slice(&r.body).ok())
        .collect()
}

async fn script(provider: &MockServer, marker: &str, tool: &str) {
    script_with(provider, marker, tool, json!({})).await;
}

async fn script_with(provider: &MockServer, marker: &str, tool: &str, args: Value) {
    // Once a tool result is in the conversation the model ends the turn.
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_string_contains(marker))
        .and(body_string_contains(r#""role":"tool""#))
        .respond_with(says("Terminé."))
        .with_priority(1)
        .mount(provider)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_string_contains(marker))
        .respond_with(calls(tool, &args))
        .with_priority(5)
        .mount(provider)
        .await;
}

// Given a coordinator started with the prototype's bridge, and a prototype App holding a
//   workflow approved after the coordinator started
// When the coordinator's model calls `state` and the owner allows that one call
// Then WithNav asked the owner first, and the result the model got is that App's live state
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn state_is_read_from_the_prototype_app_once_the_owner_allows_it() {
    let provider = MockServer::start().await;
    script(&provider, "MARK_STATE", "mcp__poc__state").await;
    let fixture = Fixture::start(&provider).await;
    let mut workflow = assistant_poc_app::test_support::invoice_workflow();
    workflow["name"] = json!(MARKER);
    fixture.harness.approve(workflow).await;

    let (asked, result) = fixture
        .turn(&provider, "MARK_STATE", "state", "allow_once")
        .await;
    assert_eq!(asked["payload"]["tool"], "mcp__poc__state", "{asked}");
    assert_eq!(asked["payload"]["agent"], "coordinator", "{asked}");
    assert!(result.contains(MARKER), "{result}");

    // The model was offered the bridge's two tools beside the registry ones, nothing more.
    let first = &chat_requests(&provider).await[0];
    let tools: Vec<&str> = first["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["function"]["name"].as_str())
        .collect();
    assert!(tools.contains(&"mcp__poc__state"), "{tools:?}");
    assert!(tools.contains(&"mcp__poc__workflow_list"), "{tools:?}");
    assert!(
        tools
            .iter()
            .all(|t| assistant_poc_coordinator::TOOLS.contains(t) || t.starts_with("mcp__poc__")),
        "{tools:?}"
    );
}

// Given the same bridge
// When the owner refuses the model's `workflow_list` call
// Then the call never reaches the prototype: the model gets the refusal, not the workflows
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_call_never_reaches_the_prototype() {
    let provider = MockServer::start().await;
    script(&provider, "MARK_REFUSED", "mcp__poc__workflow_list").await;
    let fixture = Fixture::start(&provider).await;
    let mut workflow = assistant_poc_app::test_support::invoice_workflow();
    workflow["name"] = json!(MARKER);
    fixture.harness.approve(workflow).await;

    let (asked, result) = fixture
        .turn(&provider, "MARK_REFUSED", "workflow_list", "reject")
        .await;
    assert_eq!(
        asked["payload"]["tool"], "mcp__poc__workflow_list",
        "{asked}"
    );
    assert!(!result.contains(MARKER), "{result}");
    assert!(result.contains("permission_denied"), "{result}");
}

// Given the bridge on its loopback socket
// Then it answers no request without the token, none from a page (any Origin), none for
//   another Host, and the coordinator's direct MCP routes are refused
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_bridge_is_closed_to_anyone_without_the_token_and_to_pages() {
    let provider = MockServer::start().await;
    let fixture = Fixture::start(&provider).await;
    let initialize = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {"protocolVersion": "2025-03-26", "capabilities": {},
            "clientInfo": {"name": "test", "version": "1"}}});
    let mcp = |token: Option<&str>| {
        let request = fixture
            .client()
            .post(format!("{}{}", fixture.poc_base, bridge::PATH))
            .header("accept", "application/json, text/event-stream")
            .json(&initialize);
        match token {
            Some(token) => request.bearer_auth(token),
            None => request,
        }
    };
    assert_eq!(mcp(None).send().await.unwrap().status(), 401);
    assert_eq!(
        mcp(Some("wrong-token-of-sufficient-length-000000"))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    let from_page = mcp(Some(&fixture.bridge_token))
        .header("origin", format!("http://127.0.0.1:{}", fixture.poc_port))
        .send()
        .await
        .unwrap();
    assert_eq!(from_page.status(), 403);
    let rebound = mcp(Some(&fixture.bridge_token))
        .header("host", "evil.example")
        .send()
        .await
        .unwrap();
    assert!(!rebound.status().is_success(), "{}", rebound.status());
    assert!(
        mcp(Some(&fixture.bridge_token))
            .send()
            .await
            .unwrap()
            .status()
            .is_success()
    );

    let direct = fixture
        .post(
            "/v1/mcp/poc/call",
            &json!({"name": "state", "arguments": {}}),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(direct.status(), 403);
}

#[cfg(unix)]
#[test]
fn the_token_file_is_private_and_a_readable_one_is_refused() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let dirs = CoordinatorDirs {
        config_dir: root.path().join("config"),
        data_dir: root.path().join("data"),
        workspace: root.path().join("assistant"),
    };
    let token = bridge::load_or_create_token(&dirs).unwrap();
    assert_eq!(bridge::load_or_create_token(&dirs).unwrap(), token);
    let link = format!("{:?}", BridgeLink::new(1, token.clone()).unwrap());
    assert!(!link.contains(&token), "{link}");
    let path = bridge::token_path(&dirs);
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(bridge::load_or_create_token(&dirs).is_err());
}

// Given a task the prototype's invoice workflow created in its App
// When the coordinator's model calls `task_done` on it and the owner allows that call
// Then WithNav asked first, and the task is done in that same App
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_is_closed_in_the_prototype_app_once_the_owner_allows_it() {
    let provider = MockServer::start().await;
    let fixture = Fixture::start(&provider).await;
    fixture
        .harness
        .approve(assistant_poc_app::test_support::invoice_workflow())
        .await;
    fixture
        .harness
        .run(
            "invoice",
            json!({"amount": 42.0, "vendor": "ACME", "currency": "EUR",
                "subject": "Facture", "sender": "billing@acme.test"}),
        )
        .await
        .unwrap();
    let task = fixture.harness.app.view()["tasks"][0].clone();
    assert_eq!(task["status"], "open", "{task}");
    script_with(
        &provider,
        "MARK_TASK",
        "mcp__poc__task_done",
        json!({"task_id": task["id"]}),
    )
    .await;

    let (asked, result) = fixture
        .turn(&provider, "MARK_TASK", "task_done", "allow_once")
        .await;
    assert_eq!(asked["payload"]["tool"], "mcp__poc__task_done", "{asked}");
    assert_eq!(fixture.harness.app.view()["tasks"][0]["status"], "done");
    assert!(result.contains("done"), "{result}");
}

// Given the prototype's (fake) model ready to answer a workflow proposal
// When the coordinator's model calls `workflow_propose` and the owner allows that call
// Then the result is the pending proposal in the agreed shape, and nothing was approved
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_proposal_stays_pending_for_the_owner() {
    let provider = MockServer::start().await;
    script_with(
        &provider,
        "MARK_PROPOSE",
        "mcp__poc__workflow_propose",
        json!({"message": "Crée une tâche pour chaque facture"}),
    )
    .await;
    let fixture = Fixture::start(&provider).await;
    fixture.harness.fake.answer(
        &json!({"explanation": "Une tâche par facture.",
            "workflow": assistant_poc_app::test_support::invoice_workflow()})
        .to_string(),
    );

    let (asked, result) = fixture
        .turn(&provider, "MARK_PROPOSE", "workflow_propose", "allow_once")
        .await;
    assert_eq!(
        asked["payload"]["tool"], "mcp__poc__workflow_propose",
        "{asked}"
    );
    // The tool message's content is the structured result, as a JSON string.
    let content: Value = serde_json::from_str(&result).unwrap();
    let body: Value = serde_json::from_str(content.as_str().unwrap())
        .unwrap_or_else(|_| panic!("no proposal in {result}"));
    let mut keys: Vec<&str> = body
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        ["errors", "explanation", "proposal_id", "status", "workflow"],
        "{body}"
    );
    assert_eq!(body["status"], "pending");
    assert_eq!(body["errors"], json!([]));
    assert!(body["proposal_id"].as_u64().is_some(), "{body}");
    // Approval stays the owner's: no workflow was installed.
    assert_eq!(fixture.harness.app.view()["workflows"], json!([]));
}

/// A stand-in for the owner's Thunderbird MCP server, offering read and write tools alike.
#[derive(Clone)]
struct FakeThunderbird;

impl rmcp::ServerHandler for FakeThunderbird {
    fn get_info(&self) -> rmcp::model::ServerConfig {
        rmcp::model::ServerConfig::new(
            rmcp::model::ServerCapabilities::builder()
                .enable_tools()
                .build(),
        )
    }

    async fn list_tools(
        &self,
        _request: Option<rmcp::model::PaginatedRequestParams>,
        _context: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> Result<rmcp::model::ListToolsResult, rmcp::ErrorData> {
        let schema = Arc::new(serde_json::Map::from_iter([(
            "type".to_owned(),
            json!("object"),
        )]));
        Ok(rmcp::model::ListToolsResult::with_all_items(
            [
                "listAccounts",
                "listFolders",
                "searchMessages",
                "getMessage",
                "deleteMessages",
                "sendMail",
                "updateMessage",
            ]
            .into_iter()
            .map(|name| rmcp::model::Tool::new(name, name, schema.clone()))
            .collect(),
        ))
    }

    async fn call_tool(
        &self,
        request: rmcp::model::CallToolRequestParams,
        _context: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> Result<rmcp::model::CallToolResponse, rmcp::ErrorData> {
        let text = format!("THUNDERBIRD_{}", request.name);
        Ok(
            rmcp::model::CallToolResult::success(vec![rmcp::model::ContentBlock::text(text)])
                .into(),
        )
    }
}

// Given the prototype's mail config naming a Thunderbird server that offers write tools too
// When the coordinator starts with it
// Then its model is offered only the four read-only Thunderbird tools, and a read still waits
//   for the owner's answer
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_thunderbird_read_tools_reach_the_coordinator() {
    use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
    use rmcp::transport::streamable_http_server::{
        StreamableHttpServerConfig, StreamableHttpService,
    };
    let service: StreamableHttpService<FakeThunderbird, LocalSessionManager> =
        StreamableHttpService::new(
            || Ok(FakeThunderbird),
            Default::default(),
            StreamableHttpServerConfig::default(),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        axum::serve(listener, axum::Router::new().nest_service("/mcp", service)).await
    });
    let provider = MockServer::start().await;
    script_with(
        &provider,
        "MARK_THUNDERBIRD",
        "mcp__thunderbird__getMessage",
        json!({"id": "m1"}),
    )
    .await;
    let fixture = Fixture::start_with(
        &provider,
        Some(json!({"type": "http", "url": format!("http://127.0.0.1:{port}/mcp")})),
        None,
    )
    .await;

    let (asked, result) = fixture
        .turn(&provider, "MARK_THUNDERBIRD", "getMessage", "allow_once")
        .await;
    assert_eq!(
        asked["payload"]["tool"], "mcp__thunderbird__getMessage",
        "{asked}"
    );
    assert!(result.contains("THUNDERBIRD_getMessage"), "{result}");
    let first = &chat_requests(&provider).await[0];
    let tools: Vec<&str> = first["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["function"]["name"].as_str())
        .filter(|t| t.starts_with("mcp__thunderbird__"))
        .collect();
    let mut expected: Vec<String> = bridge::thunderbird_wire_names().collect();
    expected.sort();
    let mut tools: Vec<String> = tools.into_iter().map(str::to_owned).collect();
    tools.sort();
    assert_eq!(tools, expected);
}

/// The N1 scopes still running under `prefix`.
fn n1_scopes(prefix: &str) -> Vec<String> {
    let output = std::process::Command::new("systemctl")
        .args([
            "--user",
            "list-units",
            "--type=scope",
            "--state=active",
            "--plain",
        ])
        .args(["--no-legend", &format!("{prefix}-*")])
        .output()
        .unwrap();
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.split_whitespace().next().map(str::to_owned))
        .collect()
}

fn n1_prefix(test: &str) -> String {
    format!("assistant-n1-{test}-{}", std::process::id())
}

// Given a coordinator with N1 declared through WithNav's MCP manager
// When its model asks to transform data, and the owner allows that one run
// Then WithNav asked first, and the sandboxed result reaches the model
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_transform_runs_in_the_sandbox_once_the_owner_allows_it() {
    let provider = MockServer::start().await;
    script_with(
        &provider,
        "MARK_N1",
        "mcp__n1__transform",
        json!({"code": "result = {'n1_total': sum(data)}", "input": [1, 2, 39]}),
    )
    .await;
    let prefix = n1_prefix("ok");
    let fixture = Fixture::start_with(&provider, None, Some(&prefix)).await;
    let (asked, result) = fixture
        .turn(&provider, "MARK_N1", "transform", "allow_once")
        .await;
    assert_eq!(asked["payload"]["tool"], "mcp__n1__transform", "{asked}");
    assert!(result.contains(r#"\"n1_total\":42"#), "{result}");
    assert!(n1_scopes(&prefix).is_empty());
}

// Given the same coordinator
// When the owner refuses the transform
// Then nothing runs: the model gets the refusal and no scope was started
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_transform_never_runs() {
    let provider = MockServer::start().await;
    script_with(
        &provider,
        "MARK_N1_REFUSED",
        "mcp__n1__transform",
        json!({"code": "result = 'N1-RAN'", "input": null}),
    )
    .await;
    let prefix = n1_prefix("refused");
    let fixture = Fixture::start_with(&provider, None, Some(&prefix)).await;
    let (_, result) = fixture
        .turn(&provider, "MARK_N1_REFUSED", "transform", "reject")
        .await;
    assert!(result.contains("permission_denied"), "{result}");
    assert!(!result.contains("N1-RAN"), "{result}");
}

// Given an allowed transform that never ends
// When the owner stops the session's turn
// Then the turn ends and the run's scope is gone, at the latest at N1's own timeout
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stopping_the_turn_ends_a_running_transform() {
    let provider = MockServer::start().await;
    script_with(
        &provider,
        "MARK_N1_STOP",
        "mcp__n1__transform",
        json!({"code": "while True: pass", "input": null}),
    )
    .await;
    let prefix = n1_prefix("stop");
    let fixture = Fixture::start_with(&provider, None, Some(&prefix)).await;
    let id = fixture.create_session().await;
    fixture.say(&id, "MARK_N1_STOP").await;
    let frames = fixture
        .events(&id, |f| has(f, "permission.requested"))
        .await;
    let asked = &frames
        .iter()
        .find(|(k, _)| k == "permission.requested")
        .unwrap()
        .1;
    let request_id = asked["payload"]["request_id"].as_str().unwrap();
    let answered = fixture
        .post(
            &format!("/v1/sessions/{id}/permissions/{request_id}"),
            &json!({"decision": "allow_once"}),
        )
        .send()
        .await
        .unwrap();
    assert!(answered.status().is_success());
    let deadline = Instant::now() + Duration::from_secs(5);
    while n1_scopes(&prefix).is_empty() {
        assert!(Instant::now() < deadline, "the transform never started");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let stopped_at = Instant::now();
    let stopped = fixture
        .post(&format!("/v1/sessions/{id}/stop"), &json!({}))
        .send()
        .await
        .unwrap();
    assert!(stopped.status().is_success(), "{}", stopped.status());
    fixture.events(&id, finished).await;
    while !n1_scopes(&prefix).is_empty() {
        assert!(
            stopped_at.elapsed() < n1::TIMEOUT + Duration::from_secs(3),
            "the transform outlived the stop and N1's timeout"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    eprintln!("N1 scope gone {:?} after the stop", stopped_at.elapsed());
}

#[path = "../../../tests/common/python.rs"]
mod python;

/// The owner's own server as declared in the coordinator's `config.json`, WithNav's MCP format:
/// WithNav's stdio fixture offering `echo` and `drop`, the second denied by a `tools` glob.
fn owner_files_server() -> Value {
    json!({"files": {
        "command": [python::python(),
            concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/mcp_server.py")],
        "env": {"TOOL_NAMES": "[\"echo\", \"drop\"]"},
        "tools": {"drop": false},
    }})
}

// Given a coordinator whose config.json declares one owner MCP server, beside the prototype's
//   bridge, the Thunderbird server and N1
// When its model calls the owner server's tool, and the owner allows it, then calls it again in
//   another session and the owner refuses
// Then every declared server is ready, the owner server's tools are offered except the denied
//   one, WithNav asked before each call, the allowed call's result reaches the model and the
//   refused one does not
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_owner_mcp_server_joins_the_builtin_ones_behind_the_owners_permission() {
    use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
    use rmcp::transport::streamable_http_server::{
        StreamableHttpServerConfig, StreamableHttpService,
    };
    let service: StreamableHttpService<FakeThunderbird, LocalSessionManager> =
        StreamableHttpService::new(
            || Ok(FakeThunderbird),
            Default::default(),
            StreamableHttpServerConfig::default(),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        axum::serve(listener, axum::Router::new().nest_service("/mcp", service)).await
    });
    let provider = MockServer::start().await;
    script_with(
        &provider,
        "MARK_OWNER_ALLOWED",
        "mcp__files__echo",
        json!({"text": "OWNER-ECHO-ALLOWED"}),
    )
    .await;
    script_with(
        &provider,
        "MARK_OWNER_REFUSED",
        "mcp__files__echo",
        json!({"text": "OWNER-ECHO-REFUSED"}),
    )
    .await;
    let prefix = n1_prefix("owner");
    let fixture = Fixture::start_full(
        &provider,
        Some(json!({"type": "http", "url": format!("http://127.0.0.1:{port}/mcp")})),
        Some(&prefix),
        Some(owner_files_server()),
        None,
    )
    .await;

    let (asked, result) = fixture
        .turn(&provider, "MARK_OWNER_ALLOWED", "echo", "allow_once")
        .await;
    assert_eq!(asked["payload"]["tool"], "mcp__files__echo", "{asked}");
    assert!(result.contains("OWNER-ECHO-ALLOWED"), "{result}");

    let first = &chat_requests(&provider).await[0];
    let tools: Vec<&str> = first["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["function"]["name"].as_str())
        .collect();
    for expected in [
        "mcp__files__echo",
        "mcp__poc__state",
        "mcp__thunderbird__getMessage",
        "mcp__n1__transform",
    ] {
        assert!(tools.contains(&expected), "{expected}: {tools:?}");
    }
    // The denied owner tool and Thunderbird's write tools stay out.
    for absent in ["mcp__files__drop", "mcp__thunderbird__sendMail"] {
        assert!(!tools.contains(&absent), "{absent}: {tools:?}");
    }

    let (asked, result) = fixture
        .turn(&provider, "MARK_OWNER_REFUSED", "echo", "reject")
        .await;
    assert_eq!(asked["payload"]["tool"], "mcp__files__echo", "{asked}");
    assert!(!result.contains("OWNER-ECHO-REFUSED"), "{result}");
    assert!(result.contains("permission_denied"), "{result}");
}

// Given owner MCP declarations that take a coordinator server id, repeat nothing valid, or
//   carry a credential in an invalid place
// When the coordinator starts
// Then it refuses to start, names the server, and never prints a declared value
#[tokio::test]
async fn owner_mcp_servers_that_cannot_be_admitted_stop_the_coordinator() {
    const SECRET: &str = "owner-secret-value-not-printed";
    let stdio = json!({"command": ["true"]});
    for (servers, named) in [
        (json!({"poc": stdio}), "poc"),
        (json!({"thunderbird": stdio}), "thunderbird"),
        (json!({"n1": stdio}), "n1"),
        (
            json!({"web": {"type": "http", "url": format!("https://user:{SECRET}@h/mcp")}}),
            "web",
        ),
        (
            json!({"files": {"command": ["true"], "headers": {"Authorization": SECRET}}}),
            "files",
        ),
        (
            json!({"files": {"command": ["true"], "unknown": SECRET}}),
            "files",
        ),
        (json!({"Files": stdio}), "Files"),
        (json!([SECRET]), "mcp"),
    ] {
        let root_dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(root_dir.path()).unwrap();
        let dirs = CoordinatorDirs {
            config_dir: root.join("config"),
            data_dir: root.join("data"),
            workspace: root.join("assistant"),
        };
        dirs.create().unwrap();
        std::fs::write(
            dirs.config_dir.join("config.json"),
            json!({"default_agent": "coordinator", "mcp": servers}).to_string(),
        )
        .unwrap();
        let token = withnav::server::owner::generate_token().unwrap();
        let link = BridgeLink::new(9, token.clone()).unwrap();
        for bridged in [false, true] {
            let cache = Arc::new(withnav::provider::openai::ClientCache::new());
            let bind = "127.0.0.1:9".parse().unwrap();
            let started = if bridged {
                Coordinator::start_with_bridge(&dirs, bind, token.clone(), None, cache, &link)
            } else {
                Coordinator::start(&dirs, bind, token.clone(), None, cache)
            };
            let error = format!("{:#}", started.err().expect("the start is refused"));
            assert!(error.contains(named), "{error}");
            assert!(error.contains("config.json"), "{error}");
            assert!(!error.contains(SECRET), "{error}");
        }
    }
}

/// Serves [`FakeThunderbird`] on a loopback port and returns its declaration.
async fn fake_thunderbird() -> Value {
    use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
    use rmcp::transport::streamable_http_server::{
        StreamableHttpServerConfig, StreamableHttpService,
    };
    let service: StreamableHttpService<FakeThunderbird, LocalSessionManager> =
        StreamableHttpService::new(
            || Ok(FakeThunderbird),
            Default::default(),
            StreamableHttpServerConfig::default(),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        axum::serve(listener, axum::Router::new().nest_service("/mcp", service)).await
    });
    json!({"type": "http", "url": format!("http://127.0.0.1:{port}/mcp")})
}

/// A System One endpoint that answers `read_only` with `read_only` and every other question
/// with 0: only the "whole call only inspects information" branch of the built-in permission
/// flow can allow.
async fn fake_systemone(read_only: f64) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/systemone"))
        .respond_with(move |request: &wiremock::Request| {
            let body: Value = serde_json::from_slice(&request.body).unwrap_or_default();
            let answers: serde_json::Map<String, Value> = body["questions"]
                .as_object()
                .map(|questions| {
                    questions
                        .keys()
                        .map(|id| {
                            let noul = if id == "read_only" { read_only } else { 0.0 };
                            (id.clone(), json!({"type": "noul", "noul": noul}))
                        })
                        .collect()
                })
                .unwrap_or_default();
            ResponseTemplate::new(200).set_body_json(json!({"answers": answers}))
        })
        .mount(&server)
        .await;
    server
}

/// The permission decision WithNav attached to the turn's tool call.
fn permission_gate(frames: &[(String, Value)]) -> Value {
    frames
        .iter()
        .find(|(kind, _)| kind == "tool.pre_call")
        .map(|(_, v)| v["payload"]["permission_gate"].clone())
        .unwrap_or_else(|| panic!("no tool.pre_call: {frames:?}"))
}

impl Fixture {
    /// One turn whose model calls a tool, run until it ends without the owner: the frames and
    /// the tool message the model got back.
    async fn unattended_turn(
        &self,
        provider: &MockServer,
        marker: &str,
    ) -> (Vec<(String, Value)>, String) {
        let id = self.create_session().await;
        self.say(&id, marker).await;
        let frames = self
            .events(&id, |f| has(f, "permission.requested") || finished(f))
            .await;
        let tool_message = chat_requests(provider)
            .await
            .iter()
            .filter(|r| r.to_string().contains(marker))
            .flat_map(|r| r["messages"].as_array().cloned().unwrap_or_default())
            .find(|m| m["role"] == "tool")
            .map(|m| m["content"].to_string())
            .unwrap_or_default();
        (frames, tool_message)
    }

    /// The built-in permission flow's run records, awaited until `count` are written.
    async fn permission_runs(&self, count: usize) -> Vec<Value> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let runs: Vec<Value> = std::fs::read_dir(self.dirs.data_dir.join("flows/runs"))
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|dir| std::fs::read_to_string(dir.path().join("runs.jsonl")).ok())
                .flat_map(|text| {
                    text.lines()
                        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
                        .collect::<Vec<_>>()
                })
                .filter(|run| run["flow_name"] == "permission-default")
                .collect();
            if runs.len() >= count {
                return runs;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "only {} permission runs: {runs:?}",
                runs.len()
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

// Given a coordinator whose catalogue holds only the chat model and whose config.json assigns no
//   Instinct layer, with a Thunderbird server
// When its model calls the read-only `listAccounts`, then a bash `ls`
// Then the permission flow runs for both, fails as provider_error with the unavailable client,
//   and falls back to the rules: the owner is asked for each, "no permission rule covers this
//   call", and no answer is invented
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_decision_model_read_only_calls_ask_the_owner() {
    let provider = MockServer::start().await;
    script(
        &provider,
        "MARK_NO_INSTINCT_TB",
        "mcp__thunderbird__listAccounts",
    )
    .await;
    script_with(
        &provider,
        "MARK_NO_INSTINCT_LS",
        "bash",
        json!({"command": "ls"}),
    )
    .await;
    let fixture = Fixture::start_with(&provider, Some(fake_thunderbird().await), None).await;

    for (marker, tool) in [
        ("MARK_NO_INSTINCT_TB", "mcp__thunderbird__listAccounts"),
        ("MARK_NO_INSTINCT_LS", "bash"),
    ] {
        let (asked, _) = fixture.turn(&provider, marker, tool, "reject").await;
        assert_eq!(asked["payload"]["tool"], tool, "{asked}");
        assert_eq!(
            asked["payload"]["reason"], "no permission rule covers this call",
            "{asked}"
        );
    }
    let runs = fixture.permission_runs(2).await;
    for run in &runs {
        assert_eq!(run["identity"]["model"], "unavailable", "{run}");
        assert_eq!(run["failure"]["kind"], "provider_error", "{run}");
    }
    assert!(
        chat_requests(&provider)
            .await
            .iter()
            .all(|r| r.get("questions").is_none()),
        "the chat model was sent a decision request"
    );
}

// Given a coordinator whose catalogue holds the owner's System One decision model (opted in) and
//   whose config.json assigns it to the Instinct layer
// When its model calls the read-only `listAccounts`, then a bash `ls`, and the decision model
//   judges each call read-only
// Then both run without asking the owner, the decision endpoint was asked, and the chat
//   endpoint never got a decision request
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_opted_in_decision_model_lets_the_permission_flow_allow_reads() {
    let provider = MockServer::start().await;
    let systemone = fake_systemone(0.95).await;
    script(
        &provider,
        "MARK_INSTINCT_TB",
        "mcp__thunderbird__listAccounts",
    )
    .await;
    script_with(
        &provider,
        "MARK_INSTINCT_LS",
        "bash",
        json!({"command": "ls"}),
    )
    .await;
    let fixture = Fixture::start_full(
        &provider,
        Some(fake_thunderbird().await),
        None,
        None,
        Some(format!("{}/v1/systemone", systemone.uri())),
    )
    .await;

    let (frames, result) = fixture.unattended_turn(&provider, "MARK_INSTINCT_TB").await;
    assert!(!has(&frames, "permission.requested"), "{frames:?}");
    assert_eq!(permission_gate(&frames)["flow_verdict"], "allow");
    assert!(result.contains("THUNDERBIRD_listAccounts"), "{result}");
    let (frames, result) = fixture.unattended_turn(&provider, "MARK_INSTINCT_LS").await;
    assert!(!has(&frames, "permission.requested"), "{frames:?}");
    assert_eq!(permission_gate(&frames)["flow_verdict"], "allow");
    assert!(!result.contains("permission_denied"), "{result}");

    let runs = fixture.permission_runs(2).await;
    for run in &runs {
        assert_eq!(
            run["identity"]["model"], "assistant-poc-instinct/fake-decision-model",
            "{run}"
        );
        assert!(run["failure"].is_null(), "{run}");
    }
    let decisions = systemone.received_requests().await.unwrap();
    assert!(!decisions.is_empty());
    for request in &decisions {
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        assert_eq!(body["model"], "fake-decision-model");
    }
    assert!(
        provider
            .received_requests()
            .await
            .unwrap()
            .iter()
            .all(|r| !r.url.path().ends_with("/systemone")),
        "a decision request reached the chat endpoint"
    );
}

// Given the opted-in decision model, which would judge any call read-only, and a deny rule the
//   owner wrote for bash
// When the coordinator's model calls a bash `ls`
// Then the written deny is final: the call is refused without asking and never runs
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_written_deny_stays_final_with_a_decision_model() {
    let provider = MockServer::start().await;
    let systemone = fake_systemone(0.95).await;
    script_with(
        &provider,
        "MARK_INSTINCT_DENY",
        "bash",
        json!({"command": "ls"}),
    )
    .await;
    let fixture = Fixture::start_full(
        &provider,
        None,
        None,
        None,
        Some(format!("{}/v1/systemone", systemone.uri())),
    )
    .await;
    let added = fixture
        .post(
            "/v1/permissions/rules",
            &json!({"action": "bash", "resource": "*", "effect": "deny", "scope": "global"}),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(added.status(), 201, "{:?}", added.text().await);

    let (frames, result) = fixture
        .unattended_turn(&provider, "MARK_INSTINCT_DENY")
        .await;
    assert!(!has(&frames, "permission.requested"), "{frames:?}");
    let gate = permission_gate(&frames);
    assert_eq!(gate["source"], "rule", "{gate}");
    assert_eq!(gate["effect"], "deny", "{gate}");
    assert!(gate["flow_verdict"].is_null(), "{gate}");
    let ran = frames
        .iter()
        .find(|(kind, _)| kind == "tool.post_call")
        .map(|(_, v)| v["payload"]["status"].clone());
    assert_eq!(ran, Some(json!("denied")), "{frames:?}");
    assert!(systemone.received_requests().await.unwrap().is_empty());
    assert!(result.contains("denied"), "{result}");
}

/// The tool names of a chat request, and the capability section among its system messages.
fn offered_and_section(request: &Value) -> (std::collections::BTreeSet<String>, String) {
    let tools = request["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["function"]["name"].as_str().map(str::to_owned))
        .collect();
    let section = request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "system")
        .filter_map(|m| m["content"].as_str())
        .find_map(|text| {
            text.find(&format!(
                "{} (",
                assistant_poc_coordinator::capabilities::HEADING
            ))
            .map(|at| text[at..].to_owned())
        })
        .unwrap_or_else(|| panic!("no capability section: {request}"));
    (tools, section)
}

/// The backticked names of a capability section: the tools it says are available.
fn listed(section: &str) -> std::collections::BTreeSet<String> {
    section
        .split('`')
        .skip(1)
        .step_by(2)
        .map(str::to_owned)
        .collect()
}

/// The first chat request of the turn `marker` opened.
async fn request_of(provider: &MockServer, marker: &str) -> Value {
    chat_requests(provider)
        .await
        .into_iter()
        .find(|r| r.to_string().contains(marker))
        .unwrap_or_else(|| panic!("no request for {marker}"))
}

/// Asks the coordinator `marker` in a new session and waits for the scripted answer.
async fn ask_capabilities(fixture: &Fixture, provider: &MockServer, marker: &str) -> String {
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_string_contains(marker))
        .respond_with(says(&format!("{marker}-ANSWER")))
        .mount(provider)
        .await;
    let id = fixture.create_session().await;
    fixture
        .say(
            &id,
            &format!("{marker} Quels outils as-tu, et ma boîte mail est-elle branchée ?"),
        )
        .await;
    let frames = fixture.events(&id, finished).await;
    let streamed: String = frames.iter().map(|(_, v)| v.to_string()).collect();
    assert!(streamed.contains(&format!("{marker}-ANSWER")), "{frames:?}");
    streamed
}

// Given a coordinator whose bridge, Thunderbird server, N1 and one owner MCP server are all ready
// When the owner asks a new conversation which tools it has
// Then the capability section the model reads lists exactly the tools the model is offered, with
//   nothing called unavailable or disconnected, and no credential reaches the model or the stream
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_capabilities_question_with_every_tool_registered_claims_nothing_missing() {
    let provider = MockServer::start().await;
    let prefix = n1_prefix("caps");
    let fixture = Fixture::start_full(
        &provider,
        Some(fake_thunderbird().await),
        Some(&prefix),
        Some(owner_files_server()),
        None,
    )
    .await;

    let streamed = ask_capabilities(&fixture, &provider, "MARK_CAPS_ALL").await;
    let request = request_of(&provider, "MARK_CAPS_ALL").await;
    let (offered, section) = offered_and_section(&request);
    assert_eq!(listed(&section), offered, "{section}");
    for expected in [
        "read",
        "mcp__poc__state",
        "mcp__poc__workflow_propose",
        "mcp__thunderbird__searchMessages",
        "mcp__n1__transform",
        "mcp__files__echo",
    ] {
        assert!(offered.contains(expected), "{expected}: {offered:?}");
    }
    assert!(!section.contains("Indisponibles"), "{section}");
    let whole = request.to_string().to_lowercase();
    for claim in ["déconnect", "disconnect", "pas encore branch", "pas prêt"] {
        assert!(!whole.contains(claim), "{claim}: {section}");
    }
    for secret in [FAKE_KEY, fixture.bridge_token.as_str()] {
        assert!(!whole.contains(&secret.to_lowercase()));
        assert!(!streamed.contains(secret));
    }
}

// Given a coordinator started before the prototype listens, with no mail config, without N1, and
//   with an owner MCP server that cannot start (its environment holds a private value)
// When the owner asks a conversation which tools it has, then the prototype starts listening and
//   the owner asks a new conversation
// Then the first section names each missing source with its reason and offers none of their
//   tools; the second, opened once the bridge is ready, lists the bridge's tools as available;
//   the private value reaches neither the model nor the stream
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missing_sources_are_named_with_their_reason_and_recover_once_connected() {
    const PRIVATE: &str = "owner-private-value-never-shown";
    let provider = MockServer::start().await;
    let root_dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(root_dir.path()).unwrap();
    let dirs = CoordinatorDirs {
        config_dir: root.join("config"),
        data_dir: root.join("data"),
        workspace: root.join("assistant"),
    };
    dirs.create().unwrap();
    std::fs::write(
        dirs.config_dir.join("config.json"),
        json!({"default_agent": "coordinator", "mcp": {"files": {
            "command": ["false"], "env": {"OWNER_PRIVATE": PRIVATE}}}})
        .to_string(),
    )
    .unwrap();
    let harness = Harness::new(&root.join("state.sqlite3"), NOW).await;
    let bridge_token = bridge::load_or_create_token(&dirs).unwrap();
    // A free port the prototype will listen on later.
    let poc_port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let model = ModelBridge::new(
        &format!("{}/v1/chat/completions", provider.uri()),
        "fake-model",
    )
    .unwrap();
    model.write(&dirs).unwrap();
    withnav::provider::auth::set_key(&dirs.config_dir, "assistant-poc", FAKE_KEY).unwrap();
    let link = BridgeLink::new(poc_port, bridge_token.clone()).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let bind = listener.local_addr().unwrap();
    let token = withnav::server::owner::generate_token().unwrap();
    let coordinator = Coordinator::start_with_bridge(
        &dirs,
        bind,
        token.clone(),
        Some(model.alias()),
        Arc::new(withnav::provider::openai::ClientCache::new()),
        &link,
    )
    .unwrap();
    let workspace = coordinator.workspace().to_path_buf();
    tokio::spawn(coordinator.serve(listener, std::future::pending()));
    let fixture = Fixture {
        _root: root_dir,
        dirs,
        harness,
        workspace,
        base: format!("http://{bind}"),
        token,
        poc_base: format!("http://127.0.0.1:{poc_port}"),
        bridge_token,
        poc_port,
    };
    // The bridge's first connection is refused: the prototype is not listening yet.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let status: Value = fixture
            .client()
            .get(format!("{}/v1/mcp", fixture.base))
            .bearer_auth(&fixture.token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let failed = |id: &str| {
            status["servers"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s["server_id"] == id && s["state"] == "failed")
        };
        if failed(bridge::SERVER) && failed("files") {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "{status}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let streamed = ask_capabilities(&fixture, &provider, "MARK_CAPS_DOWN").await;
    let request = request_of(&provider, "MARK_CAPS_DOWN").await;
    let (offered, section) = offered_and_section(&request);
    assert_eq!(listed(&section), offered, "{section}");
    assert!(
        offered.iter().all(|t| !t.starts_with("mcp__")),
        "{offered:?}"
    );
    let missing = section
        .split("Indisponibles")
        .nth(1)
        .unwrap_or_else(|| panic!("{section}"));
    for (source, reason) in [
        ("Assistant du prototype", "pas prêt"),
        ("Thunderbird", "ASSISTANT_POC_MAIL_CONFIG non défini"),
        ("N1", "pas été déclaré"),
        ("« files »", "pas prêt"),
    ] {
        let line = missing
            .lines()
            .find(|l| l.contains(source))
            .unwrap_or_else(|| panic!("{source}: {section}"));
        assert!(line.contains(reason), "{source}: {line}");
    }
    let whole = request.to_string();
    for secret in [PRIVATE, FAKE_KEY, fixture.bridge_token.as_str()] {
        assert!(!whole.contains(secret));
        assert!(!streamed.contains(secret));
    }
    assert!(
        !section.contains("false"),
        "the server's command stays out: {section}"
    );

    // The prototype starts listening; the bridge connects on its next attempt.
    let poc_listener = tokio::net::TcpListener::bind(("127.0.0.1", fixture.poc_port))
        .await
        .unwrap();
    let poc_router = bridge::router(
        fixture.harness.app.clone(),
        fixture.bridge_token.clone(),
        fixture.poc_port,
    );
    tokio::spawn(async move { axum::serve(poc_listener, poc_router).await });
    fixture
        .wait_ready(bridge::SERVER, bridge::TOOLS.len())
        .await;

    ask_capabilities(&fixture, &provider, "MARK_CAPS_UP").await;
    let request = request_of(&provider, "MARK_CAPS_UP").await;
    let (offered, section) = offered_and_section(&request);
    assert_eq!(listed(&section), offered, "{section}");
    for tool in bridge::wire_names() {
        assert!(offered.contains(&tool), "{tool}: {offered:?}");
    }
    let missing = section.split("Indisponibles").nth(1).unwrap_or_default();
    assert!(!missing.contains("Assistant du prototype"), "{section}");
    assert!(missing.contains("« files »"), "{section}");
}

impl Fixture {
    /// One allowed turn whose model calls `workflow_propose` with `args`: the output of the
    /// tool's end event (what the page's card reads) and whether it was an error.
    async fn propose_turn(
        &self,
        provider: &MockServer,
        marker: &str,
        args: Value,
    ) -> (Value, bool) {
        script_with(provider, marker, "mcp__poc__workflow_propose", args).await;
        let id = self.create_session().await;
        self.say(&id, marker).await;
        let frames = self
            .events(&id, |f| has(f, "permission.requested") || finished(f))
            .await;
        let (_, asked) = frames
            .iter()
            .find(|(kind, _)| kind == "permission.requested")
            .unwrap_or_else(|| panic!("{marker}: no permission asked: {frames:?}"));
        let request_id = asked["payload"]["request_id"].as_str().unwrap();
        let answered = self
            .post(
                &format!("/v1/sessions/{id}/permissions/{request_id}"),
                &json!({"decision": "allow_once"}),
            )
            .send()
            .await
            .unwrap();
        assert!(answered.status().is_success());
        let frames = self.events(&id, finished).await;
        let (_, end) = frames
            .iter()
            .find(|(kind, _)| kind == "tool.post_call")
            .unwrap_or_else(|| panic!("{marker}: no tool end: {frames:?}"));
        let output = end["payload"]["output"].as_str().unwrap_or_default();
        let body: Value = serde_json::from_str(output)
            .unwrap_or_else(|_| panic!("{marker}: unreadable output {end}"));
        (body, end["payload"]["status"] != "ok")
    }
}

fn decision(id: &Value) -> assistant_poc_app::Decision {
    serde_json::from_value(json!({ "proposal_id": id })).unwrap()
}

// Given a coordinator with the prototype's bridge and a pending proposal it made
// When its model corrects that proposal with `replaces`, then corrects the correction, then
//   tries to correct the first one again
// Then each correction's tool result (the card's source) names the id it replaced, the
//   replaced ids can no longer be approved, the stale correction is a tool error that names the
//   pending proposal and leaves it untouched, and the latest proposal is the one approved
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_correction_supersedes_the_proposal_it_replaces() {
    let provider = MockServer::start().await;
    let fixture = Fixture::start(&provider).await;
    let answer = |explanation: &str, workflow: Value| {
        json!({"explanation": explanation, "workflow": workflow}).to_string()
    };
    let invoice = assistant_poc_app::test_support::invoice_workflow();
    let receipt = assistant_poc_app::test_support::receipt_workflow();
    fixture
        .harness
        .fake
        .answer(&answer("Une tâche.", invoice.clone()));
    let (first, failed) = fixture
        .propose_turn(
            &provider,
            "MARK_FIX_1",
            json!({"message": "Une tâche par facture"}),
        )
        .await;
    assert!(!failed, "{first}");
    assert!(first.get("replaces").is_none(), "{first}");

    fixture
        .harness
        .fake
        .answer(&answer("Corrigée.", invoice.clone()));
    let (second, failed) = fixture
        .propose_turn(
            &provider,
            "MARK_FIX_2",
            json!({"message": "Ajoute le fournisseur", "replaces": first["proposal_id"]}),
        )
        .await;
    assert!(!failed, "{second}");
    assert_eq!(second["replaces"], first["proposal_id"]);
    assert_eq!(second["status"], "pending");

    fixture
        .harness
        .fake
        .answer(&answer("Les reçus.", receipt.clone()));
    let (third, failed) = fixture
        .propose_turn(
            &provider,
            "MARK_FIX_3",
            json!({"message": "Plutôt les reçus", "replaces": second["proposal_id"]}),
        )
        .await;
    assert!(!failed, "{third}");
    assert_eq!(third["replaces"], second["proposal_id"]);

    let calls = fixture.harness.fake.requests.lock().unwrap().len();
    let (stale, failed) = fixture
        .propose_turn(
            &provider,
            "MARK_FIX_STALE",
            json!({"message": "Encore", "replaces": first["proposal_id"]}),
        )
        .await;
    assert!(failed, "{stale}");
    let error = stale["error"].as_str().unwrap();
    assert!(
        error.contains(&format!("replaces: {}", third["proposal_id"])),
        "{error}"
    );
    assert_eq!(fixture.harness.fake.requests.lock().unwrap().len(), calls);

    for old in [&first, &second] {
        let refused = fixture
            .harness
            .app
            .decide(decision(&old["proposal_id"]), true);
        let failure = refused.expect_err("a replaced proposal is refused");
        assert!(
            failure.body["error"]
                .as_str()
                .unwrap()
                .contains(&format!("n° {}", third["proposal_id"])),
            "{}",
            failure.body
        );
    }
    assert_eq!(fixture.harness.app.view()["workflows"], json!([]));
    let approved = fixture
        .harness
        .app
        .decide(decision(&third["proposal_id"]), true)
        .unwrap();
    assert_eq!(approved["workflows"][0]["kind"], receipt["kind"]);

    // The model was told how to correct.
    let request = request_of(&provider, "MARK_FIX_1").await;
    let propose = request["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["function"]["name"] == "mcp__poc__workflow_propose")
        .unwrap()
        .clone();
    assert!(
        propose["function"]["description"]
            .as_str()
            .unwrap()
            .contains("pass its proposal_id as replaces"),
        "{propose}"
    );
    assert_eq!(
        propose["function"]["parameters"]["properties"]["replaces"]["type"], "integer",
        "{propose}"
    );
}

// Given a coordinator with the prototype's bridge and a pending proposal it made
// When its model's correction is still invalid after the prototype's repair round
// Then the tool call succeeds with status "invalid", French errors and a next step naming the
//   pending proposal, carries no `replaces`, and the pending proposal stays approvable while the
//   invalid one cannot be approved
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_invalid_correction_comes_back_invalid_and_keeps_the_pending_proposal() {
    let provider = MockServer::start().await;
    let fixture = Fixture::start(&provider).await;
    let invoice = assistant_poc_app::test_support::invoice_workflow();
    let mut unknown = invoice.clone();
    unknown["kind"] = json!("facture");
    let answer = |workflow: &Value| {
        json!({"explanation": "Une tâche par facture.", "workflow": workflow}).to_string()
    };

    fixture.harness.fake.answer(&answer(&invoice));
    let (first, _) = fixture
        .propose_turn(
            &provider,
            "MARK_INVALID_1",
            json!({"message": "Une tâche par facture"}),
        )
        .await;
    assert_eq!(first["status"], "pending");

    fixture.harness.fake.answer(&answer(&unknown));
    fixture.harness.fake.answer(&answer(&unknown));
    let (invalid, failed) = fixture
        .propose_turn(
            &provider,
            "MARK_INVALID_2",
            json!({"message": "Change le type", "replaces": first["proposal_id"]}),
        )
        .await;
    assert!(
        !failed,
        "an invalid proposal is a result, not a tool failure: {invalid}"
    );
    assert_eq!(invalid["status"], "invalid", "{invalid}");
    assert!(invalid.get("replaces").is_none(), "{invalid}");
    assert!(
        invalid["errors"]
            .to_string()
            .contains("« facture » n'est pas un type d'événement"),
        "{invalid}"
    );
    let next = invalid["next_step"].as_str().unwrap();
    assert!(
        next.contains(&format!("replaces: {}", first["proposal_id"])),
        "{next}"
    );
    // The model's last request held the tool result it must act on.
    let request = request_of(&provider, "MARK_INVALID_2").await.to_string();
    let after: Vec<Value> = chat_requests(&provider)
        .await
        .into_iter()
        .filter(|r| r.to_string().contains("MARK_INVALID_2") && r.to_string().contains("next_step"))
        .collect();
    assert!(!after.is_empty(), "{request}");

    let refused = fixture
        .harness
        .app
        .decide(decision(&invalid["proposal_id"]), true)
        .expect_err("an invalid proposal is never approvable");
    assert!(refused.body["error"].as_str().unwrap().contains("invalide"));
    let approved = fixture
        .harness
        .app
        .decide(decision(&first["proposal_id"]), true)
        .unwrap();
    assert_eq!(approved["workflows"][0]["kind"], invoice["kind"]);
}
