//! The home's webhook source through the web host's router and the command line: its own
//! credential class, the bounds of its body, the owner's stop, the offline provisioning and one
//! event sent to a real `serve` on loopback. Every home is temporary, every token minted for
//! the test; nothing is sent beyond 127.0.0.1.

#[cfg(unix)]
use std::io::{Read, Write};
use std::path::Path;
#[cfg(unix)]
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use assistant::pairing::PairingStore;
use assistant::web::{HostConfig, HostState, router};
use assistant_engine::{Engine, Proposal, WebhookProvisioned};
use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use axum::response::Response;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tower::ServiceExt;

#[cfg(unix)]
const BIN: &str = env!("CARGO_BIN_EXE_assistant");
const TOKEN: &str = "0123456789abcdef0123456789abcdef";
const ORIGIN: &str = "http://127.0.0.1:8711";
/// A source token as the command mints them: 64 lowercase hex digits.
const SOURCE_TOKEN: &str = "5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a";
const OTHER_TOKEN: &str = "a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5";

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn verifier(token: &str) -> String {
    hex(&Sha256::digest(token.as_bytes()))
}

fn now_ms() -> i64 {
    i64::try_from(time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000).unwrap()
}

fn wake_workflow(id: &str, generation: i64) -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": id, "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "webhook.wake@1", "source": "webhook", "generation": generation}],
        "limits": {"allowance_s": 60},
        "outputs": {"woken": {"type": "boolean"}},
        "steps": [{"id": "mark", "output": {"woken": "True"}}]
    })
}

fn event(id: &str) -> String {
    json!({"id": id, "kind": "webhook.wake@1", "occurred": "2026-12-12T22:00:00+01:00", "payload": {}})
        .to_string()
}

/// Provision the source for `workflow` with `token`, then propose and approve that workflow.
async fn provision_and_approve(engine: &Engine, workflow: &str, token: &str) {
    assert_eq!(
        engine
            .provision_webhook(workflow, &verifier(token), false)
            .await
            .unwrap(),
        WebhookProvisioned::Provisioned { generation: 1 }
    );
    let Proposal::Proposed { card, .. } = engine
        .propose_workflow(serde_json::to_vec(&wake_workflow(workflow, 1)).unwrap())
        .await
        .unwrap()
    else {
        panic!("refused");
    };
    assert!(matches!(
        engine
            .answer_card(
                &card.id,
                &card.binding,
                "approve",
                assistant_engine::cards::Surface::Web
            )
            .await
            .unwrap(),
        assistant_engine::CardAnswered::Answered(_)
    ));
}

struct Host {
    dir: tempfile::TempDir,
    app: Router,
    engine: Engine,
    cookie: String,
}

async fn open_engine(path: &Path) -> Engine {
    let mut engine = Engine::open(path);
    for _ in 0..100 {
        if !matches!(engine, Err(assistant_engine::EngineError::InUse(_))) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
        engine = Engine::open(path);
    }
    let engine = engine.unwrap();
    engine.set_personas(["coordinator", "budget", "ops", "shopper"]);
    engine
}

impl Host {
    async fn new(config: HostConfig) -> Self {
        let dir = tempfile::tempdir().unwrap();
        Self::on(dir, config).await
    }

    async fn on(dir: tempfile::TempDir, config: HostConfig) -> Self {
        let engine = open_engine(&dir.path().join("engine.db")).await;
        let origin = config.allowed_origins().remove(0);
        let state = HostState::new(
            engine.clone(),
            dir.path().join("browser.db"),
            TOKEN.into(),
            &config,
        )
        .unwrap();
        let mut host = Self {
            dir,
            app: router(state),
            engine,
            cookie: String::new(),
        };
        let code = PairingStore::open(&host.dir.path().join("browser.db"))
            .unwrap()
            .mint_code(now_ms())
            .unwrap();
        let response = host
            .send(
                "POST",
                "/api/v1/pair/exchange",
                &json!({ "code": code }).to_string(),
                &[("origin", &origin)],
            )
            .await;
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        let cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
        host.cookie = cookie.split_once("; ").unwrap().0.to_owned();
        host
    }

    /// The same home after the host stopped and started again.
    async fn restart(self) -> Self {
        let Self {
            dir, app, engine, ..
        } = self;
        drop(app);
        engine.close();
        Self::on(dir, loopback()).await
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

    /// `POST /api/v1/events` with `token` as the bearer and a JSON body.
    async fn post_event(&self, token: &str, body: &str) -> Response {
        let bearer = format!("Bearer {token}");
        self.send(
            "POST",
            "/api/v1/events",
            body,
            &[
                ("authorization", &bearer),
                ("content-type", "application/json"),
            ],
        )
        .await
    }

    async fn status(&self) -> Value {
        let response = self
            .send(
                "GET",
                "/api/v1/sources/webhook",
                "",
                &[("cookie", &self.cookie)],
            )
            .await;
        assert_eq!(response.status(), StatusCode::OK);
        body(response).await
    }

    async fn stop(&self, generation: i64) -> Response {
        self.send(
            "POST",
            "/api/v1/sources/webhook/stop",
            &json!({ "generation": generation }).to_string(),
            &[
                ("cookie", &self.cookie),
                ("x-assistant-request", "1"),
                ("origin", ORIGIN),
            ],
        )
        .await
    }
}

fn loopback() -> HostConfig {
    HostConfig {
        listen: "127.0.0.1:8711".parse().unwrap(),
        public_origin: None,
    }
}

async fn text(response: Response) -> String {
    String::from_utf8(
        response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap()
}

async fn body(response: Response) -> Value {
    serde_json::from_str(&text(response).await).unwrap()
}

async fn code(response: Response, status: StatusCode) -> String {
    assert_eq!(response.status(), status);
    body(response).await["code"].as_str().unwrap().to_owned()
}

fn runs(engine: &Engine) -> Vec<(String, String)> {
    engine
        .runs(&assistant_api::web::RunQuery::default())
        .unwrap()
        .items
        .into_iter()
        .map(|r| (r.id, r.state))
        .collect()
}

// Given a home with no webhook source, then one provisioned and not approved
// When a request presents a token, and the status is read
// Then with no source the route is not found and the status says `unprovisioned`; provisioned
//   and awaiting approval, the request is unauthorized and the status says so; on a non-loopback
//   listener or behind a public origin the route is not found even once the source is approved,
//   and the status says the listener is ineligible
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_source_or_off_loopback_nothing_is_admitted() {
    let host = Host::new(loopback()).await;
    assert_eq!(
        code(
            host.post_event(SOURCE_TOKEN, &event("e-1")).await,
            StatusCode::NOT_FOUND
        )
        .await,
        "not_found"
    );
    assert_eq!(
        host.status().await,
        json!({"status": "unprovisioned", "configured": false, "listener_eligible": true, "accepting": false})
    );
    host.engine
        .provision_webhook("relance", &verifier(SOURCE_TOKEN), false)
        .await
        .unwrap();
    assert_eq!(
        code(
            host.post_event(SOURCE_TOKEN, &event("e-1")).await,
            StatusCode::UNAUTHORIZED
        )
        .await,
        "unauthenticated"
    );
    let status = host.status().await;
    assert_eq!(
        (
            &status["status"],
            &status["accepting"],
            &status["webhook"]["approved"]
        ),
        (&json!("awaiting_approval"), &json!(false), &json!(false))
    );
    for config in [
        HostConfig {
            listen: "192.168.1.4:9000".parse().unwrap(),
            public_origin: None,
        },
        HostConfig {
            listen: "127.0.0.1:8711".parse().unwrap(),
            public_origin: Some("https://assistant.example".into()),
        },
    ] {
        let host = Host::new(config).await;
        provision_and_approve(&host.engine, "relance", SOURCE_TOKEN).await;
        assert_eq!(
            code(
                host.post_event(SOURCE_TOKEN, &event("e-1")).await,
                StatusCode::NOT_FOUND
            )
            .await,
            "not_found"
        );
        let status = host.status().await;
        assert_eq!(
            (
                &status["status"],
                &status["listener_eligible"],
                &status["accepting"]
            ),
            (&json!("listener_ineligible"), &json!(false), &json!(false))
        );
        assert!(runs(&host.engine).is_empty());
    }
}

// Given an approved source
// When the server's read bearer, the owner's cookie (with its CSRF header and origin), no
//   credential or another token post an event, and the source token reads an owner or a read
//   route
// Then each is unauthorized and nothing is stored; only the source token admits, and it opens
//   no other route
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_source_token_posts_events_and_it_opens_nothing_else() {
    let host = Host::new(loopback()).await;
    provision_and_approve(&host.engine, "relance", SOURCE_TOKEN).await;
    let owner_bearer = format!("Bearer {TOKEN}");
    let body = event("e-1");
    for headers in [
        vec![
            ("authorization", owner_bearer.as_str()),
            ("content-type", "application/json"),
        ],
        vec![
            ("cookie", host.cookie.as_str()),
            ("x-assistant-request", "1"),
            ("origin", ORIGIN),
            ("content-type", "application/json"),
        ],
        vec![("content-type", "application/json")],
        vec![
            (
                "authorization",
                "Bearer 5A5A5A5A5A5A5A5A5A5A5A5A5A5A5A5A5A5A5A5A5A5A5A5A5A5A5A5A5A5A5A5A",
            ),
            ("content-type", "application/json"),
        ],
    ] {
        let response = host.send("POST", "/api/v1/events", &body, &headers).await;
        assert_eq!(
            code(response, StatusCode::UNAUTHORIZED).await,
            "unauthenticated"
        );
    }
    assert_eq!(
        code(
            host.post_event(OTHER_TOKEN, &body).await,
            StatusCode::UNAUTHORIZED
        )
        .await,
        "unauthenticated"
    );
    let two = host
        .send(
            "POST",
            "/api/v1/events",
            &body,
            &[
                ("authorization", &format!("Bearer {SOURCE_TOKEN}")),
                ("authorization", &format!("Bearer {SOURCE_TOKEN}")),
                ("content-type", "application/json"),
            ],
        )
        .await;
    assert_eq!(
        two.status(),
        StatusCode::UNAUTHORIZED,
        "two credentials are none"
    );
    assert!(runs(&host.engine).is_empty());
    let source_bearer = format!("Bearer {SOURCE_TOKEN}");
    for (method, path) in [
        ("GET", "/api/v1/tasks"),
        ("GET", "/api/v1/sources/webhook"),
        ("POST", "/api/v1/sources/webhook/stop"),
    ] {
        let response = host
            .send(
                method,
                path,
                r#"{"generation":1}"#,
                &[
                    ("authorization", &source_bearer),
                    ("x-assistant-request", "1"),
                    ("origin", ORIGIN),
                ],
            )
            .await;
        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "{method} {path}"
        );
    }
    let response = host.post_event(SOURCE_TOKEN, &body).await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    assert_eq!(body_of(response).await["duplicate"], false);
}

async fn body_of(response: Response) -> Value {
    body(response).await
}

// Given an approved source
// When bodies of the wrong type, encoding, size or shape are posted, then an event, the same
//   event, and other content under its id
// Then 415, 413, 400 and 422 store nothing; the event is 202 with its admission id, the same
//   event 202 with the same id marked duplicate, other content 409; the webhook worker drives
//   its one run to its end outside the request
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bounded_strict_bodies_and_idempotent_acknowledgements() {
    let host = Host::new(loopback()).await;
    provision_and_approve(&host.engine, "relance", SOURCE_TOKEN).await;
    let bearer = format!("Bearer {SOURCE_TOKEN}");
    let good = event("e-1");
    for (headers, status) in [
        (
            vec![
                ("authorization", bearer.as_str()),
                ("content-type", "text/plain"),
            ],
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
        ),
        (
            vec![("authorization", bearer.as_str())],
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
        ),
        (
            vec![
                ("authorization", bearer.as_str()),
                ("content-type", "application/json"),
                ("content-encoding", "gzip"),
            ],
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
        ),
    ] {
        let response = host.send("POST", "/api/v1/events", &good, &headers).await;
        assert_eq!(response.status(), status);
    }
    let charset = host
        .send(
            "POST",
            "/api/v1/events",
            &event("e-0"),
            &[
                ("authorization", bearer.as_str()),
                ("content-type", "application/json; charset=utf-8"),
            ],
        )
        .await;
    assert_eq!(charset.status(), StatusCode::ACCEPTED);
    let padded = format!("{good}{}", " ".repeat(1024));
    assert_eq!(
        code(
            host.post_event(SOURCE_TOKEN, &padded).await,
            StatusCode::PAYLOAD_TOO_LARGE
        )
        .await,
        "too_large"
    );
    for malformed in [
        "{".to_owned(),
        r#"{"id":"e","kind":"webhook.wake@1","occurred":"2026-12-12T22:00:00Z","payload":{},"workflow":"other"}"#.to_owned(),
        event(&"x".repeat(129)),
    ] {
        assert_eq!(
            code(host.post_event(SOURCE_TOKEN, &malformed).await, StatusCode::BAD_REQUEST).await,
            "malformed"
        );
    }
    let data = json!({"id": "e-2", "kind": "webhook.wake@1", "occurred": "2026-12-12T22:00:00Z", "payload": {"secret": "x"}});
    let refused = host.post_event(SOURCE_TOKEN, &data.to_string()).await;
    assert_eq!(refused.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let refused = body(refused).await;
    assert_eq!(refused["code"], "invalid_event");
    assert!(!refused.to_string().contains("secret"));
    let worker = tokio::spawn(host.engine.clone().run_webhook());
    let first = host.post_event(SOURCE_TOKEN, &good).await;
    assert_eq!(first.status(), StatusCode::ACCEPTED);
    let first = body(first).await;
    assert_eq!(first["duplicate"], false);
    let again = body(host.post_event(SOURCE_TOKEN, &good).await).await;
    assert_eq!(
        again,
        json!({"admission_id": first["admission_id"], "duplicate": true})
    );
    let other = json!({"id": "e-1", "kind": "webhook.wake@1", "occurred": "2026-12-12T22:00:01+01:00", "payload": {}});
    assert_eq!(
        code(
            host.post_event(SOURCE_TOKEN, &other.to_string()).await,
            StatusCode::CONFLICT
        )
        .await,
        "conflict"
    );
    let mut states = Vec::new();
    for _ in 0..200 {
        states = runs(&host.engine);
        if states.len() == 2 && states.iter().all(|(_, state)| state == "succeeded") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    worker.abort();
    assert_eq!(states.len(), 2, "{states:?}");
    assert!(
        states.iter().all(|(_, state)| state == "succeeded"),
        "{states:?}"
    );
}

// Given an approved source with an event admitted
// When the owner's stop is posted without the CSRF header, by the read bearer, at another
//   generation, then rightly; and the host restarts
// Then only the owner's checked stop applies; afterwards the source answers 401 to the same
//   event and a new one, the status shows it stopped and not accepting, also after the restart;
//   no answer and no stored row holds the token
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owner_stops_the_source_for_good_and_no_answer_holds_the_token() {
    let host = Host::new(loopback()).await;
    provision_and_approve(&host.engine, "relance", SOURCE_TOKEN).await;
    let mut answers = Vec::new();
    let admitted = host.post_event(SOURCE_TOKEN, &event("e-1")).await;
    assert_eq!(admitted.status(), StatusCode::ACCEPTED);
    answers.push(text(admitted).await);
    let status = host.status().await;
    assert_eq!(
        status,
        json!({"status": "accepting", "configured": true, "listener_eligible": true, "accepting": true,
            "webhook": {"source": "webhook", "kind": "webhook.wake@1", "generation": 1,
                        "workflow": "relance", "state": "active", "approved": true, "events": 1}
        })
    );
    answers.push(status.to_string());
    let stop = json!({"generation": 1}).to_string();
    let no_csrf = host
        .send(
            "POST",
            "/api/v1/sources/webhook/stop",
            &stop,
            &[("cookie", &host.cookie), ("origin", ORIGIN)],
        )
        .await;
    assert_eq!(code(no_csrf, StatusCode::FORBIDDEN).await, "csrf");
    let bearer = host
        .send(
            "POST",
            "/api/v1/sources/webhook/stop",
            &stop,
            &[
                ("authorization", &format!("Bearer {TOKEN}")),
                ("x-assistant-request", "1"),
                ("origin", ORIGIN),
            ],
        )
        .await;
    assert_eq!(code(bearer, StatusCode::FORBIDDEN).await, "owner_only");
    assert_eq!(
        code(host.stop(2).await, StatusCode::CONFLICT).await,
        "generation_changed"
    );
    assert_eq!(host.status().await["webhook"]["state"], "active");
    let stopped = host.stop(1).await;
    assert_eq!(stopped.status(), StatusCode::OK);
    let stopped = body(stopped).await;
    assert_eq!(
        (
            &stopped["status"],
            &stopped["accepting"],
            &stopped["webhook"]["state"]
        ),
        (&json!("stopped"), &json!(false), &json!("stopped"))
    );
    answers.push(stopped.to_string());
    for id in ["e-1", "e-2"] {
        let refused = host.post_event(SOURCE_TOKEN, &event(id)).await;
        assert_eq!(refused.status(), StatusCode::UNAUTHORIZED, "{id}");
        answers.push(text(refused).await);
    }
    let host = host.restart().await;
    let status = host.status().await;
    assert_eq!(
        (&status["accepting"], &status["webhook"]["state"]),
        (&json!(false), &json!("stopped"))
    );
    assert_eq!(
        host.post_event(SOURCE_TOKEN, &event("e-1")).await.status(),
        StatusCode::UNAUTHORIZED
    );
    let verifier = verifier(SOURCE_TOKEN);
    for answer in &answers {
        assert!(
            !answer.contains(SOURCE_TOKEN),
            "the answer contains the source token{}",
            redacted(answer)
        );
        assert!(
            !answer.contains(&verifier),
            "the answer contains the verifier{}",
            redacted(&verifier)
        );
    }
    host.engine.close();
    let mut stored = Vec::new();
    for entry in std::fs::read_dir(host.dir.path()).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            stored.extend(std::fs::read(path).unwrap());
        }
    }
    let stored = String::from_utf8_lossy(&stored);
    assert!(!stored.contains(SOURCE_TOKEN), "the token is never stored");
}

#[cfg(unix)]
fn assistant(home: &Path) -> Command {
    let mut command = Command::new(BIN);
    command.arg("--home").arg(home).env_remove("ASSISTANT_HOME");
    command
}

#[cfg(unix)]
fn provision(
    home: &Path,
    workflow: &str,
    token_file: &Path,
    replace: bool,
) -> std::process::Output {
    let mut command = assistant(home);
    command.args([
        "webhook",
        "provision",
        "--workflow",
        workflow,
        "--token-file",
    ]);
    command.arg(token_file);
    if replace {
        command.arg("--replace");
    }
    command.output().unwrap()
}

#[cfg(unix)]
/// `serve` on an ephemeral loopback port; returns the child and its address once it listens.
fn serve(home: &Path) -> (Child, String) {
    use std::io::BufRead;
    let mut child = assistant(home)
        .args(["serve", "--listen", "127.0.0.1:0"])
        .env("ASSISTANT_TOKEN", TOKEN)
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stderr = child.stderr.take().unwrap();
    let mut lines = std::io::BufReader::new(stderr).lines();
    let address = loop {
        let line = lines.next().expect("serve printed its address").unwrap();
        if let Some(address) = line.strip_prefix("assistant listening on http://") {
            break address.to_owned();
        }
    };
    // Keep reading so the server never blocks on a full pipe.
    std::thread::spawn(move || for _ in lines {});
    (child, address)
}

#[cfg(unix)]
/// One HTTP/1.1 POST to `address` over loopback; the status code and body.
fn post(address: &str, path: &str, token: &str, body: &str) -> (u16, String) {
    let mut stream = std::net::TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    write!(
        stream,
        "POST {path} HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    let status = response[9..12].parse().unwrap();
    let body = response
        .split_once("\r\n\r\n")
        .map(|(_, body)| body.to_owned())
        .unwrap_or_default();
    (status, body)
}

// Given a fresh home
// When the source is provisioned offline into a new file outside the home, then again without
//   and with replacement, into a file inside the home, over an existing file and while `serve`
//   holds the home
// Then the token is 64 hex digits in a file only its user reads, never printed, never in
//   engine.db; each refusal leaves no new file; a replacement moves to generation 2
#[cfg(unix)]
#[test]
fn provisioning_writes_the_token_to_a_new_private_file_only() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let tokens = root.path().join("tokens");
    std::fs::create_dir_all(&tokens).unwrap();
    let first = tokens.join("webhook-1.token");
    let output = provision(&home, "relance", &first, false);
    assert!(output.status.success(), "{output:?}");
    let token = std::fs::read_to_string(&first).unwrap();
    assert_eq!(token.len(), 64);
    assert!(token.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_eq!(
        std::fs::metadata(&first).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let stdout = String::from_utf8(output.stdout.clone()).unwrap();
    let stderr = String::from_utf8(output.stderr.clone()).unwrap();
    assert!(!stdout.contains(&token) && !stderr.contains(&token));
    let report: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(
        (
            &report["source"],
            &report["generation"],
            &report["workflow"],
            &report["state"],
            &report["approved"]
        ),
        (
            &json!("webhook"),
            &json!(1),
            &json!("relance"),
            &json!("active"),
            &json!(false)
        )
    );
    let db = std::fs::read(home.join("data/engine.db")).unwrap();
    let db = String::from_utf8_lossy(&db);
    assert!(!db.contains(&token));
    assert!(db.contains(&verifier(&token)));

    let again = tokens.join("webhook-again.token");
    let refused = provision(&home, "relance", &again, false);
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("--replace"));
    assert!(!again.exists(), "a refused provisioning keeps no token");
    let inside = home.join("data/webhook.token");
    let refused = provision(&home, "relance", &inside, true);
    assert!(!refused.status.success());
    assert!(!inside.exists());
    let refused = provision(&home, "relance", &first, true);
    assert!(!refused.status.success());
    let written = std::fs::read_to_string(&first).unwrap();
    assert!(
        written == token,
        "the first token file was never overwritten{}",
        redacted(&written)
    );

    let (mut child, _) = serve(&home);
    let busy = tokens.join("webhook-busy.token");
    let refused = provision(&home, "relance", &busy, true);
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(!refused.status.success(), "{refused:?}");
    assert!(!busy.exists());

    let second = tokens.join("webhook-2.token");
    let replaced = provision(&home, "relance-2", &second, true);
    assert!(replaced.status.success(), "{replaced:?}");
    let report: Value = serde_json::from_slice(&replaced.stdout).unwrap();
    assert_eq!(report["generation"], 2);
    let replaced = std::fs::read_to_string(&second).unwrap();
    assert_ne!(
        replaced,
        token,
        "the replacement minted a new token{}",
        redacted(&replaced)
    );
    assert_eq!(
        file_names(&tokens),
        ["webhook-1.token", "webhook-2.token"],
        "no token left behind by a refusal"
    );
}

#[cfg(unix)]
fn file_names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// Describes a string that may carry a secret without revealing it: length and a
/// short prefix, so a failure message still identifies which value leaked.
fn redacted(value: &str) -> String {
    let mut prefix: String = value.chars().take(4).collect();
    prefix.push('…');
    format!(
        " [len={}, prefix={prefix:?}, redacted]",
        value.chars().count()
    )
}

#[cfg(unix)]
fn stored_configuration(home: &Path) -> String {
    rusqlite::Connection::open(home.join("data/engine.db"))
        .unwrap()
        .query_row(
            "SELECT configuration FROM source WHERE id='webhook'",
            [],
            |r| r.get(0),
        )
        .unwrap()
}

// Given a home provisioned offline and its workflow approved before serving
// When `serve` runs on loopback and the token from the file posts one event, then again
// Then the first is 202, the second 202 with the same admission id, marked duplicate, and the
//   workflow's run has finished once the server stops
#[cfg(unix)]
#[test]
fn a_served_loopback_host_admits_the_provisioned_event() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let file = root.path().join("webhook.token");
    let output = provision(&home, "relance", &file, false);
    assert!(output.status.success(), "{output:?}");
    let token = std::fs::read_to_string(&file).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let engine = open_engine(&home.join("data/engine.db")).await;
        let Proposal::Proposed { card, .. } = engine
            .propose_workflow(serde_json::to_vec(&wake_workflow("relance", 1)).unwrap())
            .await
            .unwrap()
        else {
            panic!("refused");
        };
        engine
            .answer_card(
                &card.id,
                &card.binding,
                "approve",
                assistant_engine::cards::Surface::Web,
            )
            .await
            .unwrap();
        engine.close();
    });
    let (mut child, address) = serve(&home);
    let (status, first) = post(&address, "/api/v1/events", &token, &event("e-1"));
    let (again_status, again) = post(&address, "/api/v1/events", &token, &event("e-1"));
    let mut finished = false;
    for _ in 0..100 {
        std::thread::sleep(Duration::from_millis(50));
        let db = rusqlite::Connection::open(home.join("data/engine.db")).unwrap();
        let state: Option<String> = db
            .query_row(
                "SELECT state FROM run WHERE workflow_id='relance'",
                [],
                |r| r.get(0),
            )
            .ok();
        if state.as_deref() == Some("succeeded") {
            finished = true;
            break;
        }
    }
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(status, 202, "{first}");
    assert_eq!(again_status, 202, "{again}");
    let first: Value = serde_json::from_str(&first).unwrap();
    let again: Value = serde_json::from_str(&again).unwrap();
    assert_eq!(first["admission_id"], again["admission_id"]);
    assert_eq!(again["duplicate"], true);
    assert!(
        finished,
        "the run was driven by the server's webhook worker"
    );

    // « relance » exists now: replacing the source for it could never be approved again.
    let before = stored_configuration(&home);
    let other = root.path().join("webhook-again.token");
    let refused = provision(&home, "relance", &other, true);
    assert!(!refused.status.success());
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("use a fresh workflow id"),
        "{refused:?}"
    );
    let stored = stored_configuration(&home);
    assert!(stored == before, "the binding is kept{}", redacted(&stored));
    assert_eq!(file_names(root.path()), ["home", "webhook.token"]);
}

/// One number read from the home's engine database by a second, test-only connection.
fn engine_count(db: &rusqlite::Connection, sql: &str) -> i64 {
    db.query_row(sql, [], |r| r.get(0)).unwrap()
}

// Given an approved source whose workflow a test-only control row pauses (no product path writes
//   one yet), with 99 legacy held runs: one short of the paused backlog bound
// When an event's admission fails at COMMIT on a deferred foreign key, then the same event is
//   sent again without the failure, then a second event, then the first again
// Then the failed COMMIT answers 503 with Retry-After and leaves no event and the watermark
//   unchanged; the retry is 202; the second event finds the backlog full and is 503 with
//   Retry-After, nothing stored; the first again is still 202, a duplicate
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paused_full_backlog_or_a_failed_commit_answers_503_with_nothing_stored() {
    let host = Host::new(loopback()).await;
    provision_and_approve(&host.engine, "relance", SOURCE_TOKEN).await;
    let db = rusqlite::Connection::open(host.dir.path().join("engine.db")).unwrap();
    db.busy_timeout(Duration::from_secs(5)).unwrap();
    db.execute_batch(
        "PRAGMA foreign_keys=ON;
         INSERT INTO workflow_pause_control(workflow_id,paused) VALUES ('relance',1);
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<99)
         INSERT INTO run(id,workflow_id,state,admission_sequence) SELECT 'old-'||i,'relance','held',i FROM n;
         CREATE TABLE commit_parent(id INTEGER PRIMARY KEY);
         CREATE TABLE commit_child(parent INTEGER REFERENCES commit_parent(id) DEFERRABLE INITIALLY DEFERRED);
         CREATE TRIGGER fail_commit AFTER UPDATE ON workflow_pause_control BEGIN INSERT INTO commit_child VALUES (1); END;",
    )
    .unwrap();
    let watermark = "SELECT admission_watermark FROM workflow_pause_control";
    let refused = |response: &Response| {
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(response.headers()[header::RETRY_AFTER], "30");
    };

    refused(&host.post_event(SOURCE_TOKEN, &event("e-1")).await);
    assert_eq!(engine_count(&db, "SELECT count(*) FROM event"), 0);
    assert_eq!(engine_count(&db, "SELECT count(*) FROM commit_child"), 0);
    assert_eq!(engine_count(&db, watermark), 0);

    db.execute_batch("DROP TRIGGER fail_commit;").unwrap();
    let response = host.post_event(SOURCE_TOKEN, &event("e-1")).await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    assert_eq!(engine_count(&db, watermark), 1);

    refused(&host.post_event(SOURCE_TOKEN, &event("e-2")).await);
    assert_eq!(engine_count(&db, "SELECT count(*) FROM event"), 1);
    assert_eq!(
        engine_count(
            &db,
            "SELECT count(*) FROM run WHERE workflow_id='relance' AND state IN ('held','queued','running','waiting')"
        ),
        100
    );
    assert_eq!(engine_count(&db, watermark), 1);
    let response = host.post_event(SOURCE_TOKEN, &event("e-1")).await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    assert_eq!(body(response).await["duplicate"], json!(true));
}

impl Host {
    async fn create(&self, request: &Value) -> Response {
        self.send(
            "POST",
            "/api/v1/sources/webhook",
            &request.to_string(),
            &[
                ("cookie", &self.cookie),
                ("x-assistant-request", "1"),
                ("origin", ORIGIN),
            ],
        )
        .await
    }

    async fn approve(&self, workflow: &str, generation: i64) {
        let Proposal::Proposed { card, .. } = self
            .engine
            .propose_workflow(serde_json::to_vec(&wake_workflow(workflow, generation)).unwrap())
            .await
            .unwrap()
        else {
            panic!("refused");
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
}

// Given a home with no webhook source
// When the owner creates one from the page
// Then the answer alone holds a fresh token, engine.db keeps only its digest, the status never
//   shows either, and the token admits events once the named workflow is approved
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owner_creates_the_source_and_reads_its_token_once() {
    let host = Host::new(loopback()).await;
    let response = host.create(&json!({"workflow": "relance"})).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let created = body(response).await;
    let token = created["token"].as_str().unwrap().to_owned();
    assert_eq!(token.len(), 64);
    assert_eq!(
        (
            &created["path"],
            &created["workflow"],
            &created["generation"]
        ),
        (&json!("/api/v1/events"), &json!("relance"), &json!(1))
    );
    let status = host.status().await.to_string();
    assert!(!status.contains(&token) && !status.contains(&verifier(&token)));
    host.approve("relance", 1).await;
    assert_eq!(
        host.post_event(&token, &event("e-1")).await.status(),
        StatusCode::ACCEPTED
    );
    host.engine.close();
    let mut stored = Vec::new();
    for entry in std::fs::read_dir(host.dir.path()).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            stored.extend(std::fs::read(path).unwrap());
        }
    }
    assert!(
        !String::from_utf8_lossy(&stored).contains(&token),
        "the token is never stored"
    );
}

// Given a provisioned source
// When the owner asks again without replacing, replaces at a stale generation or for a workflow
//   that exists, then replaces properly
// Then each refusal keeps the source and its token, and the replacement gives a new token and
//   generation while the old token admits nothing
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rotating_the_token_replaces_the_source_at_the_generation_the_owner_saw() {
    let host = Host::new(loopback()).await;
    let missing = host
        .create(&json!({"workflow": "relance", "replace": true, "generation": 1}))
        .await;
    assert_eq!(code(missing, StatusCode::NOT_FOUND).await, "not_found");
    let created = body(host.create(&json!({"workflow": "relance"})).await).await;
    let old = created["token"].as_str().unwrap().to_owned();
    host.approve("relance", 1).await;
    for (request, refused) in [
        (json!({"workflow": "autre"}), "webhook_exists"),
        (
            json!({"workflow": "autre", "replace": true, "generation": 2}),
            "generation_changed",
        ),
        (
            json!({"workflow": "relance", "replace": true, "generation": 1}),
            "workflow_exists",
        ),
    ] {
        let response = host.create(&request).await;
        assert_eq!(code(response, StatusCode::CONFLICT).await, refused);
    }
    assert_eq!(
        host.post_event(&old, &event("e-1")).await.status(),
        StatusCode::ACCEPTED
    );
    let response = host
        .create(&json!({"workflow": "autre", "replace": true, "generation": 1}))
        .await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let replaced = body(response).await;
    assert_eq!(replaced["generation"], 2);
    assert_ne!(replaced["token"].as_str().unwrap(), old);
    assert_eq!(
        host.post_event(&old, &event("e-2")).await.status(),
        StatusCode::UNAUTHORIZED
    );
}

// Given a request that is not the owner's page, or not a creation
// When it asks for a source
// Then it is refused and no source exists
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_owner_page_creates_a_source_with_a_valid_workflow_id() {
    let host = Host::new(loopback()).await;
    let request = json!({"workflow": "relance"}).to_string();
    let bearer = host
        .send(
            "POST",
            "/api/v1/sources/webhook",
            &request,
            &[
                ("authorization", &format!("Bearer {TOKEN}")),
                ("x-assistant-request", "1"),
                ("origin", ORIGIN),
            ],
        )
        .await;
    assert_eq!(code(bearer, StatusCode::FORBIDDEN).await, "owner_only");
    let no_csrf = host
        .send(
            "POST",
            "/api/v1/sources/webhook",
            &request,
            &[("cookie", &host.cookie), ("origin", ORIGIN)],
        )
        .await;
    assert_eq!(code(no_csrf, StatusCode::FORBIDDEN).await, "csrf");
    for request in [json!({}), json!({"workflow": "a", "token": "x"})] {
        let response = host.create(&request).await;
        assert_eq!(
            code(response, StatusCode::BAD_REQUEST).await,
            "malformed",
            "{request}"
        );
    }
    let response = host.create(&json!({"workflow": "with space"})).await;
    assert_eq!(code(response, StatusCode::BAD_REQUEST).await, "invalid");
    assert_eq!(host.status().await["status"], "unprovisioned");
}

// Given an approved source receiving events
// When the owner stops it, or replaces its token, while they arrive
// Then each event is either stored or unauthorized, every stored one is counted, and none sent
//   with the old token after the answer is admitted
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stopping_or_replacing_the_source_races_no_admission_past_its_answer() {
    for replace in [false, true] {
        let host = std::sync::Arc::new(Host::new(loopback()).await);
        let created = body(host.create(&json!({"workflow": "relance"})).await).await;
        let token = created["token"].as_str().unwrap().to_owned();
        host.approve("relance", 1).await;
        let senders: Vec<_> = (0..24)
            .map(|n| {
                let (host, token) = (host.clone(), token.clone());
                tokio::spawn(async move {
                    host.post_event(&token, &event(&format!("e-{n}")))
                        .await
                        .status()
                })
            })
            .collect();
        let answered = if replace {
            host.create(&json!({"workflow": "autre", "replace": true, "generation": 1}))
                .await
                .status()
        } else {
            host.stop(1).await.status()
        };
        assert!(answered.is_success(), "{answered}");
        assert_eq!(
            host.post_event(&token, &event("late")).await.status(),
            StatusCode::UNAUTHORIZED
        );
        let mut admitted = 0;
        for sender in senders {
            match sender.await.unwrap() {
                StatusCode::ACCEPTED => admitted += 1,
                status => assert_eq!(status, StatusCode::UNAUTHORIZED),
            }
        }
        assert_eq!(host.status().await["webhook"]["events"], admitted);
    }
}
