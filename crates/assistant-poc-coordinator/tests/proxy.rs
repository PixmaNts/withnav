//! The prototype page's same-origin door to the coordinator, on real loopback sockets: a
//! coordinator with a fake model, its owner record, and a prototype-like listener carrying
//! `assistant_poc_coordinator::proxy::router`. Every directory is temporary.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use assistant_poc_coordinator::proxy::{Link, router};
use assistant_poc_coordinator::{Coordinator, CoordinatorDirs, ModelBridge};
use serde_json::{Value, json};
use wiremock::matchers::{body_string_contains, method};
use wiremock::{Mock, MockServer, ResponseTemplate};
use withnav::server::owner::{OwnerPaths, PROTOCOL, Record};

struct Setup {
    _root: tempfile::TempDir,
    dirs: CoordinatorDirs,
    workspace: PathBuf,
    /// The prototype-like listener's origin, `http://127.0.0.1:<port>`.
    page: String,
    port: u16,
    _provider: MockServer,
    running: Option<Running>,
}

/// A running coordinator: its stop trigger and its serve task.
struct Running {
    stop: tokio::sync::oneshot::Sender<()>,
    served: tokio::task::JoinHandle<anyhow::Result<()>>,
}

/// Starts the coordinator over `dirs` and publishes its owner record, as its binary does.
async fn start_coordinator(dirs: &CoordinatorDirs, model: String) -> Running {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let bind = listener.local_addr().unwrap();
    let token = withnav::server::owner::generate_token().unwrap();
    let coordinator = Coordinator::start(
        dirs,
        bind,
        token.clone(),
        Some(model),
        Arc::new(withnav::provider::openai::ClientCache::new()),
    )
    .unwrap();
    let paths = OwnerPaths::resolve(&dirs.history_db()).unwrap();
    paths.ensure_dir().unwrap();
    Record {
        protocol: PROTOCOL,
        build: "test".into(),
        instance: coordinator.state().instance().to_owned(),
        pid: std::process::id(),
        port: bind.port(),
        token,
        config_dir: dirs.config_dir.clone(),
        models_path: Some(dirs.models_path()),
        started_at: String::new(),
    }
    .write_to(&paths)
    .unwrap();
    let (stop, rx) = tokio::sync::oneshot::channel::<()>();
    let served = tokio::spawn(coordinator.serve(listener, async {
        let _ = rx.await;
    }));
    Running { stop, served }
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

impl Setup {
    /// A prototype-like listener with the proxy; the coordinator runs only when `running`.
    async fn start(running: bool) -> Self {
        let provider = MockServer::start().await;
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
        bridge.write(&dirs).unwrap();
        withnav::provider::auth::set_key(&dirs.config_dir, "assistant-poc", "fake-key").unwrap();
        let workspace = std::fs::canonicalize(&dirs.workspace).unwrap();

        let running = if running {
            Some(start_coordinator(&dirs, bridge.alias()).await)
        } else {
            None
        };

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let app: axum::Router = router(Link::new(&dirs, port).unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            _root: root_dir,
            dirs,
            workspace,
            page: format!("http://127.0.0.1:{port}"),
            port,
            _provider: provider,
            running,
        }
    }

    fn client() -> reqwest::Client {
        reqwest::Client::builder().no_proxy().build().unwrap()
    }

    /// A request as the prototype's own page sends it: same Origin, `Sec-Fetch-Site:
    /// same-origin`.
    fn page_request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        Self::client()
            .request(method, format!("{}{path}", self.page))
            .header("origin", &self.page)
            .header("sec-fetch-site", "same-origin")
    }

    async fn connect(&self) -> String {
        self.connect_both().await.0
    }

    /// `(pairing_code, session_id)` from connect.
    async fn connect_both(&self) -> (String, String) {
        let response = self
            .page_request(reqwest::Method::GET, "/api/coordinator/connect")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(response.headers()["cache-control"], "no-store");
        assert!(
            response
                .headers()
                .get("access-control-allow-origin")
                .is_none()
        );
        let body: Value = response.json().await.unwrap();
        let object = body.as_object().unwrap();
        assert_eq!(object.len(), 2, "{body}");
        (
            body["pairing_code"].as_str().unwrap().to_owned(),
            body["session_id"].as_str().unwrap().to_owned(),
        )
    }

    async fn exchange(&self, code: &str) -> reqwest::Response {
        self.page_request(reqwest::Method::POST, "/v1/pair/exchange")
            .json(&json!({ "code": code }))
            .send()
            .await
            .unwrap()
    }

    async fn credential(&self) -> String {
        let code = self.connect().await;
        let response = self.exchange(&code).await;
        assert_eq!(response.status(), 200);
        let body: Value = response.json().await.unwrap();
        body["credential"].as_str().unwrap().to_owned()
    }

    async fn post_json(&self, credential: &str, path: &str, body: Value) -> reqwest::Response {
        self.page_request(reqwest::Method::POST, path)
            .bearer_auth(credential)
            .json(&body)
            .send()
            .await
            .unwrap()
    }

    async fn create_session(&self, credential: &str) -> String {
        let response = self
            .post_json(
                credential,
                "/v1/sessions",
                json!({ "workspace": self.workspace }),
            )
            .await;
        let status = response.status();
        let body: Value = response.json().await.unwrap();
        assert_eq!(status, 200, "{body}");
        body["session_id"].as_str().unwrap().to_owned()
    }

    async fn say(&self, credential: &str, id: &str, text: &str) {
        let response = self
            .post_json(
                credential,
                &format!("/v1/sessions/{id}/messages"),
                json!({"target_actor_id": "agent:main", "mode": "next-turn",
                       "content": [{"type": "text", "text": text}]}),
            )
            .await;
        assert_eq!(response.status(), 200);
    }
}

impl Setup {
    /// Stops the coordinator, waits until it released its database, and starts it again over
    /// the same directories, on a new port with a new owner token.
    async fn restart(&mut self) {
        let running = self.running.take().expect("a running coordinator");
        let _ = running.stop.send(());
        tokio::time::timeout(Duration::from_secs(20), running.served)
            .await
            .expect("the coordinator stops")
            .unwrap()
            .unwrap();
        let alias = format!("assistant-poc/{}", "fake-model");
        self.running = Some(start_coordinator(&self.dirs, alias).await);
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        if let Some(running) = self.running.take() {
            let _ = running.stop.send(());
        }
    }
}

/// Reads the event stream through the proxy, as the page's EventSource does (same-origin GET,
/// no Origin header), until `until` holds for the `(kind, envelope)` frames.
async fn events(
    page: String,
    credential: String,
    id: String,
    until: impl Fn(&[(String, Value)]) -> bool,
) -> Vec<(String, Value)> {
    let mut response = Setup::client()
        .get(format!("{page}/v1/sessions/{id}/events"))
        .header("sec-fetch-site", "same-origin")
        .bearer_auth(&credential)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert!(
        response.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/event-stream")
    );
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

fn has(frames: &[(String, Value)], kind: &str) -> bool {
    frames.iter().any(|(k, _)| k == kind)
}

// Given no coordinator running
// When the page asks to connect or calls /v1 through the proxy
// Then both answer 404
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_coordinator_the_routes_answer_404() {
    let setup = Setup::start(false).await;
    let connect = setup
        .page_request(reqwest::Method::GET, "/api/coordinator/connect")
        .send()
        .await
        .unwrap();
    assert_eq!(connect.status(), 404);
    assert_eq!(connect.headers()["cache-control"], "no-store");
    let health = setup
        .page_request(reqwest::Method::GET, "/v1/health")
        .send()
        .await
        .unwrap();
    assert_eq!(health.status(), 404);
}

// Given a running coordinator behind the proxy
// When connect is asked from another origin, another Host, a cross-site fetch, or with no
//   browser header at all
// Then it is refused; only the prototype's own page gets a code
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn connect_is_for_the_prototype_page_only() {
    let setup = Setup::start(true).await;
    let url = format!("{}/api/coordinator/connect", setup.page);
    let port = setup.port;
    let refused: Vec<(&str, Vec<(&str, String)>)> = vec![
        ("no browser header", vec![]),
        (
            "other origin",
            vec![("origin", "https://evil.example".into())],
        ),
        (
            "other port",
            vec![("origin", "http://127.0.0.1:8791".into())],
        ),
        ("null origin", vec![("origin", "null".into())]),
        ("cross-site", vec![("sec-fetch-site", "cross-site".into())]),
        ("same-site", vec![("sec-fetch-site", "same-site".into())]),
        (
            "same-origin claim with another origin",
            vec![
                ("sec-fetch-site", "same-origin".into()),
                ("origin", "https://evil.example".into()),
            ],
        ),
        (
            "rebound host",
            vec![
                ("host", format!("evil.example:{port}")),
                ("origin", format!("http://evil.example:{port}")),
                ("sec-fetch-site", "same-origin".into()),
            ],
        ),
        (
            "host on another port",
            vec![
                ("host", "127.0.0.1:1".into()),
                ("sec-fetch-site", "same-origin".into()),
            ],
        ),
    ];
    for (case, headers) in refused {
        let mut request = Setup::client().get(&url);
        for (name, value) in headers {
            request = request.header(name, value);
        }
        let response = request.send().await.unwrap();
        assert_eq!(response.status(), 403, "{case}");
        assert!(
            response
                .headers()
                .get("access-control-allow-origin")
                .is_none()
        );
        let body = response.text().await.unwrap();
        assert!(!body.contains("pairing_code"), "{case}: {body}");
    }
    // The page on `localhost` is its own origin and is accepted too.
    let localhost = Setup::client()
        .get(&url)
        .header("host", format!("localhost:{port}"))
        .header("origin", format!("http://localhost:{port}"))
        .send()
        .await
        .unwrap();
    assert_eq!(localhost.status(), 200);
    let _ = setup.connect().await;
}

// Given a code from connect
// When the page exchanges it through the proxy twice
// Then the first exchange gives a credential and the second is refused; the owner token never
//   appears in any answer
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pairing_code_is_single_use_and_the_owner_token_stays_out() {
    let setup = Setup::start(true).await;
    let paths = OwnerPaths::resolve(&setup.dirs.history_db()).unwrap();
    let token = Record::read_from(&paths).unwrap().token;
    let code = setup.connect().await;
    assert_ne!(code, token);
    let first = setup.exchange(&code).await;
    assert_eq!(first.status(), 200);
    let body = first.text().await.unwrap();
    assert!(!body.contains(&token));
    assert_eq!(setup.exchange(&code).await.status(), 403);
    // Minting through the proxy is refused even with the owner token itself.
    let mint = setup
        .page_request(reqwest::Method::POST, "/v1/pair")
        .bearer_auth(&token)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(mint.status(), 404);
}

// Given a code from connect
// When the page waits past its 60 s lifetime before exchanging it
// Then the exchange is refused
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "waits 61 s for the pairing code to expire; run with --ignored"]
async fn a_pairing_code_expires_after_60_seconds() {
    let setup = Setup::start(true).await;
    let code = setup.connect().await;
    tokio::time::sleep(Duration::from_secs(61)).await;
    assert_eq!(setup.exchange(&code).await.status(), 403);
}

// Given a paired page
// When it calls /v1 from another origin or with a rebound Host, or without its credential
// Then the proxy or the coordinator refuses
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_proxy_keeps_origin_host_and_token_checks() {
    let setup = Setup::start(true).await;
    let credential = setup.credential().await;
    let list = format!(
        "{}/v1/sessions?workspace={}",
        setup.page,
        setup.workspace.display()
    );
    let foreign = Setup::client()
        .get(&list)
        .bearer_auth(&credential)
        .header("origin", "https://evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(foreign.status(), 403);
    let cross_site = Setup::client()
        .get(&list)
        .bearer_auth(&credential)
        .header("sec-fetch-site", "cross-site")
        .send()
        .await
        .unwrap();
    assert_eq!(cross_site.status(), 403);
    let rebound = Setup::client()
        .get(&list)
        .bearer_auth(&credential)
        .header("host", format!("evil.example:{}", setup.port))
        .send()
        .await
        .unwrap();
    assert_eq!(rebound.status(), 403);
    let anonymous = setup
        .page_request(reqwest::Method::GET, "/v1/sessions")
        .query(&[("workspace", setup.workspace.to_str().unwrap())])
        .send()
        .await
        .unwrap();
    assert_eq!(anonymous.status(), 401);
    let paired = setup
        .page_request(reqwest::Method::GET, "/v1/sessions")
        .query(&[("workspace", setup.workspace.to_str().unwrap())])
        .bearer_auth(&credential)
        .send()
        .await
        .unwrap();
    assert_eq!(paired.status(), 200);
    let elsewhere = setup
        .post_json(
            &credential,
            "/v1/sessions",
            json!({ "workspace": setup.dirs.data_dir }),
        )
        .await;
    assert_eq!(elsewhere.status(), 403);
}

// Given a paired page and a fake model that answers in text
// When the page opens the event stream through the proxy, then sends a message
// Then the reply's events arrive through the open stream as they are written
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn events_stream_through_the_proxy() {
    let setup = Setup::start(true).await;
    Mock::given(method("POST"))
        .respond_with(says("Bonjour depuis le coordinateur."))
        .mount(&setup._provider)
        .await;
    let credential = setup.credential().await;
    let id = setup.create_session(&credential).await;
    let reader = tokio::spawn(events(
        setup.page.clone(),
        credential.clone(),
        id.clone(),
        |f| has(f, "turn.end"),
    ));
    tokio::time::sleep(Duration::from_millis(200)).await;
    setup.say(&credential, &id, "Bonjour").await;
    let frames = reader.await.unwrap();
    assert_eq!(frames[0].0, "session.start");
    assert!(
        frames
            .iter()
            .any(|(_, v)| v.to_string().contains("Bonjour depuis le coordinateur.")),
        "{frames:?}"
    );
}

// Given a paired page and a fake model that asks to write a file
// When the permission is asked and the page answers it through the proxy, then stops the
//   session through the proxy
// Then the answer is applied (the write is rejected and never runs) and the stop is accepted
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn permission_answers_and_stop_pass_through_the_proxy() {
    let setup = Setup::start(true).await;
    let note = setup.workspace.join("note.txt");
    Mock::given(method("POST"))
        .and(body_string_contains("MARK_WRITE"))
        .respond_with(calls("write", json!({"path": note, "content": "x"})))
        .up_to_n_times(1)
        .mount(&setup._provider)
        .await;
    Mock::given(method("POST"))
        .respond_with(says("D'accord, je n'écris rien."))
        .mount(&setup._provider)
        .await;
    let credential = setup.credential().await;
    let id = setup.create_session(&credential).await;
    setup.say(&credential, &id, "MARK_WRITE").await;
    let frames = events(setup.page.clone(), credential.clone(), id.clone(), |f| {
        has(f, "permission.requested")
    })
    .await;
    let (_, asked) = frames
        .iter()
        .find(|(k, _)| k == "permission.requested")
        .unwrap();
    let payload = &asked["payload"];
    assert_eq!(payload["tool"], "write");
    let request_id = payload["request_id"].as_str().unwrap();
    let mut answer = json!({"decision": "reject", "message": "non"});
    if let Some(digest) = payload["call_digest"].as_str() {
        answer["call_digest"] = json!(digest);
    }
    if let Some(turn) = payload["turn_id"].as_str() {
        answer["turn_id"] = json!(turn);
    }
    let answered = setup
        .post_json(
            &credential,
            &format!("/v1/sessions/{id}/permissions/{request_id}"),
            answer,
        )
        .await;
    let status = answered.status();
    assert!(
        status.is_success(),
        "{status}: {}",
        answered.text().await.unwrap()
    );
    let frames = events(setup.page.clone(), credential.clone(), id.clone(), |f| {
        has(f, "permission.resolved") && has(f, "turn.end")
    })
    .await;
    assert!(has(&frames, "permission.resolved"));
    assert!(!note.exists(), "the rejected write ran");
    let stopped = setup
        .post_json(&credential, &format!("/v1/sessions/{id}/stop"), json!({}))
        .await;
    assert!(stopped.status().is_success(), "{}", stopped.status());
}

async fn listed(setup: &Setup, credential: &str) -> Vec<Value> {
    let response = setup
        .page_request(reqwest::Method::GET, "/v1/sessions")
        .query(&[("workspace", setup.workspace.to_str().unwrap())])
        .bearer_auth(credential)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.unwrap();
    body["sessions"].as_array().unwrap().clone()
}

// Given a running coordinator with no conversation yet
// When several pages connect at the same time, then the page is refreshed
// Then they all get the same coordinator conversation, created once, live and in the
//   coordinator's workspace
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn simultaneous_connects_and_refreshes_share_one_conversation() {
    let setup = Arc::new(Setup::start(true).await);
    let mut tasks = Vec::new();
    for _ in 0..6 {
        let setup = Arc::clone(&setup);
        tasks.push(tokio::spawn(async move { setup.connect_both().await }));
    }
    let mut ids = Vec::new();
    for task in tasks {
        ids.push(task.await.unwrap().1);
    }
    ids.dedup();
    assert_eq!(ids.len(), 1, "{ids:?}");
    let (_, again) = setup.connect_both().await;
    assert_eq!(again, ids[0]);
    let credential = setup.credential().await;
    let sessions = listed(&setup, &credential).await;
    assert_eq!(sessions.len(), 1, "{sessions:?}");
    assert_eq!(sessions[0]["id"], ids[0].as_str());
    assert_eq!(sessions[0]["agent"], "coordinator");
    assert_eq!(sessions[0]["live"], true);
}

// Given a conversation with one exchange
// When the coordinator restarts and the page connects again
// Then connect names the same conversation, live again, with its history, and a new message
//   continues it
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_conversation_survives_a_coordinator_restart() {
    let mut setup = Setup::start(true).await;
    Mock::given(method("POST"))
        .respond_with(says("Réponse du coordinateur."))
        .mount(&setup._provider)
        .await;
    let (code, id) = setup.connect_both().await;
    let credential = {
        let response = setup.exchange(&code).await;
        let body: Value = response.json().await.unwrap();
        body["credential"].as_str().unwrap().to_owned()
    };
    setup.say(&credential, &id, "Premier message").await;
    events(setup.page.clone(), credential, id.clone(), |f| {
        has(f, "turn.end")
    })
    .await;

    setup.restart().await;
    let (code, resumed) = setup.connect_both().await;
    assert_eq!(resumed, id);
    let credential = {
        let response = setup.exchange(&code).await;
        assert_eq!(response.status(), 200);
        let body: Value = response.json().await.unwrap();
        body["credential"].as_str().unwrap().to_owned()
    };
    let sessions = listed(&setup, &credential).await;
    assert_eq!(sessions.len(), 1, "{sessions:?}");
    assert_eq!(sessions[0]["live"], true);
    // History: the stored exchange replays through the proxy, through WithNav's read route.
    let summary = setup
        .page_request(reqwest::Method::GET, &format!("/v1/sessions/{id}"))
        .bearer_auth(&credential)
        .send()
        .await
        .unwrap();
    assert_eq!(summary.status(), 200);
    let history = events(setup.page.clone(), credential.clone(), id.clone(), |f| {
        has(f, "turn.end")
    })
    .await;
    assert!(
        history
            .iter()
            .any(|(_, v)| v.to_string().contains("Premier message")),
        "{history:?}"
    );
    setup.say(&credential, &id, "Deuxième message").await;
    let (_, again) = setup.connect_both().await;
    assert_eq!(again, id);
}

// Given a paired page
// When it creates a conversation with POST /v1/sessions through the proxy, without naming an
//   agent
// Then it is a coordinator conversation in the coordinator's workspace, and the next connect
//   names it as the most recent
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_conversation_through_the_proxy_is_a_coordinator_one() {
    let setup = Setup::start(true).await;
    let (_, first) = setup.connect_both().await;
    let credential = setup.credential().await;
    let created = setup.create_session(&credential).await;
    assert_ne!(created, first);
    let sessions = listed(&setup, &credential).await;
    let entry = sessions
        .iter()
        .find(|s| s["id"] == created.as_str())
        .unwrap();
    assert_eq!(entry["agent"], "coordinator");
    let other_agent = setup
        .post_json(
            &credential,
            "/v1/sessions",
            json!({ "workspace": setup.workspace, "agent": "build" }),
        )
        .await;
    assert!(
        other_agent.status().is_client_error(),
        "{}",
        other_agent.status()
    );
    let (_, latest) = setup.connect_both().await;
    assert_eq!(latest, created);
}
