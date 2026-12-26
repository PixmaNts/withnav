//! The owner's pause and resume of a webhook-only workflow through the web host's real router:
//! its credential class and CSRF checks, its strict bodies, the preview token's staleness, races
//! and restart, and what the preview never shows. Every home is temporary, every token minted
//! for the test; nothing leaves the process.

use std::path::Path;
use std::sync::Arc;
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

#[path = "support/clock.rs"]
mod clock;
use clock::HandClock;

const TOKEN: &str = "0123456789abcdef0123456789abcdef";
const ORIGIN: &str = "http://127.0.0.1:8711";
const SOURCE_TOKEN: &str = "5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a";
const PAUSE_ACK: &str = "pause_does_not_stop_started_runs";
const RESUME_ACK: &str = "resume_may_start_calls_and_costs";
/// Sender event ids that must never appear in a preview.
const SENDER_IDS: [&str; 3] = ["sender-secret-a", "sender-secret-b", "sender-secret-c"];

fn verifier(token: &str) -> String {
    Sha256::digest(token.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn now_ms() -> i64 {
    i64::try_from(time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000).unwrap()
}

fn event(id: &str) -> String {
    json!({"id": id, "kind": "webhook.wake@1", "occurred": "2026-12-12T22:00:00+01:00", "payload": {}})
        .to_string()
}

async fn approve(engine: &Engine, definition: Value) {
    let Proposal::Proposed { card, .. } = engine
        .propose_workflow(serde_json::to_vec(&definition).unwrap())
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

/// Provision the source for `relance` and approve that webhook-only workflow.
async fn provision_and_approve(engine: &Engine) {
    assert_eq!(
        engine
            .provision_webhook("relance", &verifier(SOURCE_TOKEN), false)
            .await
            .unwrap(),
        WebhookProvisioned::Provisioned { generation: 1 }
    );
    approve(
        engine,
        json!({
            "lang": 1, "kind": "workflow", "id": "relance", "persona": "budget",
            "mode": "parallel", "sensitivity": "private", "inputs": [],
            "subscribe": [{"event": "webhook.wake@1", "source": "webhook", "generation": 1}],
            "limits": {"allowance_s": 60},
            "outputs": {"woken": {"type": "boolean"}},
            "steps": [{"id": "mark", "output": {"woken": "True"}}]
        }),
    )
    .await;
}

struct Host {
    dir: tempfile::TempDir,
    app: Router,
    engine: Engine,
    cookie: String,
    clock: Arc<HandClock>,
}

async fn open_engine(path: &Path, clock: Arc<HandClock>) -> Engine {
    let mut engine = Engine::open_with_clock(path, clock.clone());
    for _ in 0..100 {
        if !matches!(engine, Err(assistant_engine::EngineError::InUse(_))) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
        engine = Engine::open_with_clock(path, clock.clone());
    }
    let engine = engine.unwrap();
    engine.set_personas(["coordinator", "budget", "ops", "shopper"]);
    engine
}

fn loopback() -> HostConfig {
    HostConfig {
        listen: "127.0.0.1:8711".parse().unwrap(),
        public_origin: None,
    }
}

impl Host {
    async fn new() -> Self {
        Self::on(tempfile::tempdir().unwrap()).await
    }

    async fn on(dir: tempfile::TempDir) -> Self {
        let clock = Arc::new(HandClock::new(std::time::SystemTime::now()));
        Self::on_with_clock(dir, clock).await
    }

    async fn on_with_clock(dir: tempfile::TempDir, clock: Arc<HandClock>) -> Self {
        let engine = open_engine(&dir.path().join("engine.db"), clock.clone()).await;
        let state = HostState::new(
            engine.clone(),
            dir.path().join("browser.db"),
            TOKEN.into(),
            &loopback(),
        )
        .unwrap();
        let mut host = Self {
            dir,
            app: router(state),
            engine,
            cookie: String::new(),
            clock,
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
                &[("origin", ORIGIN)],
            )
            .await;
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        let cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
        host.cookie = cookie.split_once("; ").unwrap().0.to_owned();
        host
    }

    /// The same home after the host stopped and started again: a new engine, a new key.
    async fn restart(self) -> Self {
        let Self {
            dir,
            app,
            engine,
            clock,
            ..
        } = self;
        drop(app);
        engine.close();
        Self::on_with_clock(dir, clock).await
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

    async fn post_event(&self, id: &str) -> Response {
        let bearer = format!("Bearer {SOURCE_TOKEN}");
        self.send(
            "POST",
            "/api/v1/events",
            &event(id),
            &[
                ("authorization", &bearer),
                ("content-type", "application/json"),
            ],
        )
        .await
    }

    /// The preview `GET` with the owner's cookie.
    async fn preview_response(&self, workflow: &str, action: &str) -> Response {
        self.send(
            "GET",
            &format!("/api/v1/workflows/{workflow}/pause?action={action}"),
            "",
            &[("cookie", &self.cookie)],
        )
        .await
    }

    async fn preview(&self, action: &str) -> Value {
        let response = self.preview_response("relance", action).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        body(response).await
    }

    /// The owner's confirmation with the cookie, the CSRF header and the allowed origin.
    async fn confirm_body(&self, workflow: &str, action: &str, body: &str) -> Response {
        self.send(
            "POST",
            &format!("/api/v1/workflows/{workflow}/{action}"),
            body,
            &[
                ("cookie", &self.cookie),
                ("x-assistant-request", "1"),
                ("origin", ORIGIN),
                ("content-type", "application/json"),
            ],
        )
        .await
    }

    async fn confirm(&self, action: &str, token: &str) -> Response {
        let ack = if action == "pause" {
            PAUSE_ACK
        } else {
            RESUME_ACK
        };
        self.confirm_body(
            "relance",
            action,
            &json!({"preview_token": token, "acknowledge": ack}).to_string(),
        )
        .await
    }

    fn db(&self) -> rusqlite::Connection {
        let db = rusqlite::Connection::open(self.dir.path().join("engine.db")).unwrap();
        db.busy_timeout(Duration::from_secs(5)).unwrap();
        db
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

fn token(preview: &Value) -> String {
    preview["preview_token"]
        .as_str()
        .expect("a token")
        .to_owned()
}

fn codes(preview: &Value, list: &str) -> Vec<String> {
    preview[list]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["code"].as_str().unwrap().to_owned())
        .collect()
}

/// The control as the preview shows it: (paused, revision).
async fn control(host: &Host) -> (bool, String) {
    let preview = host.preview("resume").await;
    (
        preview["control"]["paused"].as_bool().unwrap(),
        preview["control"]["revision"].as_str().unwrap().to_owned(),
    )
}

// Given an approved webhook-only workflow
// When the routes are called without the owner's cookie, with the bearer, without the CSRF
//   header or an allowed single Origin, with any other query or body
// Then each is refused before any engine action and the control is untouched
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_owner_with_csrf_and_a_strict_body_reaches_the_transition() {
    let host = Host::new().await;
    provision_and_approve(&host.engine).await;
    let preview = host.preview("pause").await;
    let good = token(&preview);
    let pause = "/api/v1/workflows/relance/pause";
    let get = "/api/v1/workflows/relance/pause?action=pause";
    let bearer = format!("Bearer {TOKEN}");
    let csrf = ("x-assistant-request", "1");

    assert_eq!(
        code(
            host.send("GET", get, "", &[]).await,
            StatusCode::UNAUTHORIZED
        )
        .await,
        "unauthenticated"
    );
    let request = json!({"preview_token": good, "acknowledge": PAUSE_ACK}).to_string();
    assert_eq!(
        code(
            host.send("POST", pause, &request, &[csrf, ("origin", ORIGIN)])
                .await,
            StatusCode::UNAUTHORIZED
        )
        .await,
        "unauthenticated"
    );
    for headers in [
        vec![("authorization", bearer.as_str())],
        vec![("authorization", bearer.as_str()), ("cookie", &host.cookie)],
    ] {
        assert_eq!(
            code(
                host.send("GET", get, "", &headers).await,
                StatusCode::FORBIDDEN
            )
            .await,
            "owner_only"
        );
        let mut post = headers.clone();
        post.extend([csrf, ("origin", ORIGIN)]);
        assert_eq!(
            code(
                host.send("POST", pause, &request, &post).await,
                StatusCode::FORBIDDEN
            )
            .await,
            "owner_only"
        );
    }
    let cookie = ("cookie", host.cookie.as_str());
    for (headers, refusal) in [
        (vec![cookie, ("origin", ORIGIN)], "csrf"),
        (
            vec![cookie, ("x-assistant-request", "yes"), ("origin", ORIGIN)],
            "csrf",
        ),
        (vec![cookie, csrf], "origin"),
        (
            vec![cookie, csrf, ("origin", "http://evil.example")],
            "origin",
        ),
        (
            vec![cookie, csrf, ("origin", ORIGIN), ("origin", ORIGIN)],
            "origin",
        ),
    ] {
        assert_eq!(
            code(
                host.send("POST", pause, &request, &headers).await,
                StatusCode::FORBIDDEN
            )
            .await,
            refusal
        );
    }

    for query in [
        "",
        "?action=stop",
        "?action=Pause",
        "?action=pause&action=resume",
        "?action=pause&extra=1",
    ] {
        let response = host
            .send(
                "GET",
                &format!("/api/v1/workflows/relance/pause{query}"),
                "",
                &[cookie],
            )
            .await;
        assert_eq!(
            code(response, StatusCode::BAD_REQUEST).await,
            "malformed",
            "{query}"
        );
    }
    let upper = good.to_uppercase();
    for (action, body) in [
        ("pause", "not json".to_owned()),
        ("pause", json!({"preview_token": good}).to_string()),
        ("pause", json!({"acknowledge": PAUSE_ACK}).to_string()),
        (
            "pause",
            json!({"preview_token": good, "acknowledge": RESUME_ACK}).to_string(),
        ),
        (
            "pause",
            json!({"preview_token": good, "acknowledge": PAUSE_ACK, "extra": 1}).to_string(),
        ),
        (
            "pause",
            json!({"preview_token": upper, "acknowledge": PAUSE_ACK}).to_string(),
        ),
        (
            "pause",
            json!({"preview_token": "abc", "acknowledge": PAUSE_ACK}).to_string(),
        ),
        (
            "resume",
            json!({"preview_token": good, "acknowledge": PAUSE_ACK}).to_string(),
        ),
        // Positional arrays, a non-object root, and fields given twice.
        ("pause", json!([good, PAUSE_ACK]).to_string()),
        ("pause", format!(" \n[\"{good}\", \"{PAUSE_ACK}\"]")),
        ("pause", json!(good).to_string()),
        ("pause", "null".to_owned()),
        (
            "pause",
            format!(
                r#"{{"preview_token":"{good}","preview_token":"{good}","acknowledge":"{PAUSE_ACK}"}}"#
            ),
        ),
        (
            "pause",
            format!(
                r#"{{"preview_token":"{good}","acknowledge":"{RESUME_ACK}","acknowledge":"{PAUSE_ACK}"}}"#
            ),
        ),
        (
            "pause",
            format!(
                r#"{{"preview_token":"{good}","acknowledge":"{PAUSE_ACK}","acknowledge":"{PAUSE_ACK}"}}"#
            ),
        ),
    ] {
        let response = host.confirm_body("relance", action, &body).await;
        assert_eq!(
            code(response, StatusCode::BAD_REQUEST).await,
            "malformed",
            "{body}"
        );
    }
    // Unknown workflows: 404, nothing created.
    assert_eq!(
        code(
            host.preview_response("nope", "pause").await,
            StatusCode::NOT_FOUND
        )
        .await,
        "not_found"
    );
    assert_eq!(
        code(
            host.confirm_body(
                "nope",
                "pause",
                &json!({"preview_token": good, "acknowledge": PAUSE_ACK}).to_string()
            )
            .await,
            StatusCode::NOT_FOUND
        )
        .await,
        "not_found"
    );
    // HEAD and other methods are not mounted: axum would otherwise answer HEAD with the GET.
    for (path, headers) in [
        (get, vec![cookie]),
        (pause, vec![cookie, csrf, ("origin", ORIGIN)]),
        (
            "/api/v1/workflows/relance/resume",
            vec![cookie, csrf, ("origin", ORIGIN)],
        ),
    ] {
        let response = host.send("HEAD", path, "", &headers).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "HEAD {path}");
    }
    assert_eq!(
        code(
            host.send("PUT", pause, &request, &[cookie, csrf, ("origin", ORIGIN)])
                .await,
            StatusCode::NOT_FOUND
        )
        .await,
        "not_found"
    );
    assert_eq!(control(&host).await, (false, "0".to_owned()));
    let count: i64 = host
        .db()
        .query_row("SELECT count(*) FROM workflow_pause_control", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(count, 0);
    // The token was never consumed: the transition still applies with it.
    let applied = host.confirm("pause", &good).await;
    assert_eq!(applied.status(), StatusCode::OK);
    assert_eq!(
        body(applied).await,
        json!({"revision": "1", "paused": true})
    );
}

// Given an approved cron workflow every five minutes with policy once
// When its pause is previewed and confirmed through the routes, the clock moves twenty minutes
//   while paused, the cron wake is driven, then the resume is previewed, confirmed and woken
// Then the pause preview names the cron sentence; no run is admitted during the pause; the
//   resume preview lists one catch-up occurrence; after confirmation one run succeeds
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owner_pauses_and_resumes_a_cron_workflow_through_the_routes() {
    let host = Host::new().await;
    approve(
        &host.engine,
        json!({
            "lang": 1, "kind": "workflow", "id": "cron", "persona": "budget",
            "mode": "parallel", "sensitivity": "private", "inputs": [],
            "subscribe": [{"event": "clock.cron@1", "expression": "*/5 * * * *",
                           "timezone": "UTC", "catch_up": "once"}],
            "limits": {"allowance_s": 60},
            "outputs": {"woken": {"type": "boolean"}},
            "steps": [{"id": "mark", "output": {"woken": "True"}}]
        }),
    )
    .await;
    let preview = body(host.preview_response("cron", "pause").await).await;
    assert_eq!(
        preview["sentences"],
        json!([
            "Les échéances du cron manquées seront rattrapées à la reprise selon catch_up (once : une seule exécution)."
        ])
    );
    let paused = host
        .confirm_body(
            "cron",
            "pause",
            &json!({"preview_token": token(&preview), "acknowledge": PAUSE_ACK}).to_string(),
        )
        .await;
    assert_eq!(paused.status(), StatusCode::OK);

    host.clock.advance(Duration::from_secs(20 * 60));
    assert_eq!(host.engine.wake_due_crons().await.unwrap(), 0);
    let runs: i64 = host
        .db()
        .query_row(
            "SELECT count(*) FROM run WHERE workflow_id='cron'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(runs, 0);

    let resume = body(host.preview_response("cron", "resume").await).await;
    let occurrences = resume["cron_occurrences"].as_array().unwrap();
    assert_eq!(occurrences.len(), 1, "{resume}");
    assert_eq!(resume["clock_once"], Value::Null);
    let resumed = host
        .confirm_body(
            "cron",
            "resume",
            &json!({"preview_token": token(&resume), "acknowledge": RESUME_ACK}).to_string(),
        )
        .await;
    assert_eq!(resumed.status(), StatusCode::OK);
    assert_eq!(host.engine.wake_due_crons().await.unwrap(), 1);
    let finished: i64 = host
        .db()
        .query_row(
            "SELECT count(*) FROM run WHERE workflow_id='cron' AND state='succeeded'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(finished, 1);
}

// Given an approved owner-note workflow
// When its pause is previewed and confirmed through the routes, a note is sent, then the resume
//   is confirmed and the same note is sent
// Then the pause preview names the note sentence; the note is refused as workflow_paused while
//   paused; after resume the note starts its run
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owner_pauses_and_resumes_a_note_workflow_through_the_routes() {
    let host = Host::new().await;
    approve(
        &host.engine,
        json!({
            "lang": 1, "kind": "workflow", "id": "notes", "persona": "budget",
            "mode": "parallel", "sensitivity": "private", "inputs": [],
            "subscribe": [{"event": "owner.note@1"}],
            "limits": {"allowance_s": 60},
            "outputs": {},
            "steps": [{"id": "note_task", "task": {"create": {
                "assignee": "owner", "title": "event.payload.text", "category": "notes",
                "data": {"reference": "event.payload.reference"}
            }}}]
        }),
    )
    .await;
    let preview = body(host.preview_response("notes", "pause").await).await;
    assert_eq!(
        preview["sentences"],
        json!(["Une note envoyée pendant la pause sera refusée."])
    );
    let paused = host
        .confirm_body(
            "notes",
            "pause",
            &json!({"preview_token": token(&preview), "acknowledge": PAUSE_ACK}).to_string(),
        )
        .await;
    assert_eq!(paused.status(), StatusCode::OK);
    assert_eq!(
        host.engine
            .run_owner_note("notes", "R-1", "Rappeler le plombier", None)
            .await
            .unwrap(),
        assistant_engine::NoteSubmitted::Refused(assistant_engine::Refusal::WorkflowPaused)
    );
    let resume = body(host.preview_response("notes", "resume").await).await;
    let resumed = host
        .confirm_body(
            "notes",
            "resume",
            &json!({"preview_token": token(&resume), "acknowledge": RESUME_ACK}).to_string(),
        )
        .await;
    assert_eq!(resumed.status(), StatusCode::OK);
    assert!(matches!(
        host.engine
            .run_owner_note("notes", "R-1", "Rappeler le plombier", None)
            .await
            .unwrap(),
        assistant_engine::NoteSubmitted::Started(_)
    ));
}

// Given a demonstration workflow woken by its own event kind alone
// When its pause is previewed, then confirmed with another workflow's token, then with its own
// Then the preview has no blocker, no webhook source and a token; the foreign token is stale with
//   nothing written; its own token pauses it
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_non_webhook_workflow_can_be_paused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    std::fs::write(assistant_engine::demo::marker(&path), "demo\n").unwrap();
    assistant_engine::demo::seed(&path, std::time::SystemTime::now())
        .await
        .unwrap();
    let host = Host::on(dir).await;
    provision_and_approve(&host.engine).await;
    let response = host.preview_response("demo-releve-matin", "pause").await;
    assert_eq!(response.status(), StatusCode::OK);
    let preview = body(response).await;
    assert_eq!(preview["blockers"], json!([]));
    assert_eq!(preview["source"], Value::Null);
    let own = token(&preview);
    let other = token(&host.preview("pause").await);
    let response = host
        .confirm_body(
            "demo-releve-matin",
            "pause",
            &json!({"preview_token": other, "acknowledge": PAUSE_ACK}).to_string(),
        )
        .await;
    assert_eq!(
        code(response, StatusCode::CONFLICT).await,
        "preview_changed"
    );
    let count: i64 = host
        .db()
        .query_row("SELECT count(*) FROM workflow_pause_control", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(count, 0);
    let applied = host
        .confirm_body(
            "demo-releve-matin",
            "pause",
            &json!({"preview_token": own, "acknowledge": PAUSE_ACK}).to_string(),
        )
        .await;
    assert_eq!(applied.status(), StatusCode::OK);
    assert_eq!(
        body(applied).await,
        json!({"revision": "1", "paused": true})
    );
}

// Given an approved webhook-only workflow
// When it is paused, an event is admitted, the resume previewed, a new event admitted, the old
//   token confirmed, the preview read again, a duplicate admitted, and that token confirmed
// Then the stale confirmation is 409 preview_changed with nothing written; the fresh preview
//   lists both pinned runs; a duplicate does not stale it; the resume commits once, and the
//   preview never shows the sender's ids, the source's token or verifier
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_event_stales_a_resume_preview_and_a_duplicate_does_not() {
    let host = Host::new().await;
    provision_and_approve(&host.engine).await;

    let preview = host.preview("pause").await;
    assert_eq!(preview["action"], "pause");
    assert_eq!(preview["acknowledge"], PAUSE_ACK);
    assert_eq!(
        preview["workflow"],
        json!({"id": "relance", "state": "enabled", "mode": "parallel", "active_version": "1"})
    );
    assert_eq!(
        preview["source"],
        json!({"state": "active", "generation": "1", "target_matches": true, "approved": true})
    );
    assert_eq!(
        preview["control"],
        json!({"paused": false, "revision": "0", "watermark": "0"})
    );
    assert_eq!(preview["blockers"], json!([]));
    assert_eq!(
        preview["warnings"],
        json!([{"code": "runtime_checks_apply", "runs": null}])
    );
    let applied = host.confirm("pause", &token(&preview)).await;
    assert_eq!(applied.status(), StatusCode::OK);
    assert_eq!(
        body(applied).await,
        json!({"revision": "1", "paused": true})
    );

    assert_eq!(
        host.post_event(SENDER_IDS[0]).await.status(),
        StatusCode::ACCEPTED
    );
    let first = host.preview("resume").await;
    assert_eq!(first["acknowledge"], RESUME_ACK);
    assert_eq!(first["complete"], true);
    assert_eq!(first["counts"]["queued"], 1);
    let run = &first["runs"][0];
    assert_eq!(run["class"], "queued");
    assert_eq!(run["version"], "1");
    assert!(run["id"].as_str().unwrap().starts_with("event:"));
    assert_eq!(
        codes(&first, "warnings"),
        ["queued_runs", "runtime_checks_apply"]
    );

    assert_eq!(
        host.post_event(SENDER_IDS[1]).await.status(),
        StatusCode::ACCEPTED
    );
    let stale = host.confirm("resume", &token(&first)).await;
    assert_eq!(code(stale, StatusCode::CONFLICT).await, "preview_changed");
    assert_eq!(control(&host).await, (true, "1".to_owned()));

    let fresh = host.preview("resume").await;
    assert_eq!(fresh["counts"]["queued"], 2);
    assert_eq!(fresh["runs"].as_array().unwrap().len(), 2);
    assert_eq!(fresh["control"]["watermark"], "2");
    let duplicate = host.post_event(SENDER_IDS[1]).await;
    assert_eq!(duplicate.status(), StatusCode::ACCEPTED);
    assert_eq!(body(duplicate).await["duplicate"], json!(true));

    let all = [
        text(host.preview_response("relance", "pause").await).await,
        text(host.preview_response("relance", "resume").await).await,
    ]
    .concat();
    for secret in SENDER_IDS.iter().copied().chain([
        SOURCE_TOKEN,
        verifier(SOURCE_TOKEN).as_str(),
        "payload",
        "occurred",
    ]) {
        assert!(!all.contains(secret), "{secret} leaked");
    }

    let applied = host.confirm("resume", &token(&fresh)).await;
    assert_eq!(applied.status(), StatusCode::OK);
    assert_eq!(
        body(applied).await,
        json!({"revision": "2", "paused": false})
    );
    // The same confirmation again changes nothing.
    let again = host.confirm("resume", &token(&fresh)).await;
    assert_eq!(code(again, StatusCode::CONFLICT).await, "not_paused");
    assert_eq!(control(&host).await, (false, "2".to_owned()));
}

// Given one pause preview
// When two confirmations race with its token
// Then exactly one commits; the other is 409 already_paused
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_concurrent_confirmations_commit_once() {
    let host = Host::new().await;
    provision_and_approve(&host.engine).await;
    let preview = token(&host.preview("pause").await);
    let (a, b) = tokio::join!(
        host.confirm("pause", &preview),
        host.confirm("pause", &preview)
    );
    let mut statuses = [a.status(), b.status()];
    statuses.sort();
    assert_eq!(statuses, [StatusCode::OK, StatusCode::CONFLICT]);
    let refused = if a.status() == StatusCode::CONFLICT {
        a
    } else {
        b
    };
    assert_eq!(code(refused, StatusCode::CONFLICT).await, "already_paused");
    assert_eq!(control(&host).await, (true, "1".to_owned()));
}

// Given a paused workflow and a resume token issued before the server restarts
// When the old token is confirmed after the restart
// Then it is stale, the pause is kept, and a fresh preview resumes it
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_invalidates_tokens_and_keeps_the_pause() {
    let host = Host::new().await;
    provision_and_approve(&host.engine).await;
    let pause = token(&host.preview("pause").await);
    assert_eq!(host.confirm("pause", &pause).await.status(), StatusCode::OK);
    let before = token(&host.preview("resume").await);
    let host = host.restart().await;
    let stale = host.confirm("resume", &before).await;
    assert_eq!(code(stale, StatusCode::CONFLICT).await, "preview_changed");
    assert_eq!(control(&host).await, (true, "1".to_owned()));
    let fresh = token(&host.preview("resume").await);
    assert_ne!(fresh, before);
    assert_eq!(
        host.confirm("resume", &fresh).await.status(),
        StatusCode::OK
    );
}

// Given a paused workflow whose source the owner then stops, and then whose persona is paused
// When the resume is previewed and confirmed
// Then the stopped source is a warning and stays stopped after the resume; a paused persona
//   blocks the resume with no token
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_resume_never_restarts_a_source_and_waits_for_the_persona() {
    let host = Host::new().await;
    provision_and_approve(&host.engine).await;
    let pause = token(&host.preview("pause").await);
    assert_eq!(host.confirm("pause", &pause).await.status(), StatusCode::OK);
    let stopped = host
        .send(
            "POST",
            "/api/v1/sources/webhook/stop",
            &json!({"generation": 1}).to_string(),
            &[
                ("cookie", &host.cookie),
                ("x-assistant-request", "1"),
                ("origin", ORIGIN),
            ],
        )
        .await;
    assert_eq!(stopped.status(), StatusCode::OK);

    host.db()
        .execute("UPDATE persona SET state='paused' WHERE id='budget'", [])
        .unwrap();
    let blocked = host.preview("resume").await;
    assert_eq!(codes(&blocked, "blockers"), ["persona_unavailable"]);
    assert_eq!(blocked["preview_token"], Value::Null);
    assert_eq!(blocked["persona"]["state"], "paused");
    host.db()
        .execute("UPDATE persona SET state='enabled' WHERE id='budget'", [])
        .unwrap();

    let preview = host.preview("resume").await;
    assert_eq!(preview["source"]["state"], "stopped");
    assert!(codes(&preview, "warnings").contains(&"source_stopped".to_owned()));
    assert_eq!(
        host.confirm("resume", &token(&preview)).await.status(),
        StatusCode::OK
    );
    let status = host
        .send(
            "GET",
            "/api/v1/sources/webhook",
            "",
            &[("cookie", &host.cookie)],
        )
        .await;
    assert_eq!(body(status).await["webhook"]["state"], "stopped");
}

// Given a paused workflow with exactly 100 legacy held runs, then 101
// When the resume is previewed
// Then 100 are all listed and confirmable; at 101 the counts stay exact, nothing is listed,
//   the list is incomplete and a blocker refuses the resume without a token
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_backlog_over_the_limit_is_counted_exactly_and_never_truncated() {
    let host = Host::new().await;
    provision_and_approve(&host.engine).await;
    let pause = token(&host.preview("pause").await);
    assert_eq!(host.confirm("pause", &pause).await.status(), StatusCode::OK);
    host.db()
        .execute_batch(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<100)
             INSERT INTO run(id,workflow_id,state,admission_sequence)
             SELECT 'old-'||i,'relance','held',i FROM n;",
        )
        .unwrap();
    let full = host.preview("resume").await;
    assert_eq!(full["limit"], 100);
    assert_eq!(full["complete"], true);
    assert_eq!(full["counts"]["legacy_held"], 100);
    assert_eq!(full["runs"].as_array().unwrap().len(), 100);
    assert_eq!(full["runs"][0]["class"], "legacy_held");
    assert_eq!(full["runs"][0]["version"], Value::Null);
    assert!(full["preview_token"].is_string());

    host.db()
        .execute(
            "INSERT INTO run(id,workflow_id,state,admission_sequence) VALUES ('old-101','relance','held',101)",
            [],
        )
        .unwrap();
    let over = host.preview("resume").await;
    assert_eq!(over["complete"], false);
    assert_eq!(over["runs"], json!([]));
    assert_eq!(over["counts"]["total"], 101);
    assert_eq!(over["counts"]["legacy_held"], 101);
    assert_eq!(
        over["blockers"],
        json!([{"code": "backlog_over_limit", "runs": 101}])
    );
    assert_eq!(over["preview_token"], Value::Null);
    let stale = host.confirm("resume", &token(&full)).await;
    assert_eq!(code(stale, StatusCode::CONFLICT).await, "preview_changed");
    assert_eq!(control(&host).await, (true, "1".to_owned()));
}

// Given a store that fails to read the pause control
// When the preview is read or a confirmation sent
// Then both answer 503 unavailable, with no detail of the fault
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_store_fault_answers_503_without_detail() {
    let host = Host::new().await;
    provision_and_approve(&host.engine).await;
    let preview = token(&host.preview("pause").await);
    host.db()
        .execute_batch("DROP TABLE workflow_pause_control;")
        .unwrap();
    let read = host.preview_response("relance", "pause").await;
    assert_eq!(read.status(), StatusCode::SERVICE_UNAVAILABLE);
    let read = text(read).await;
    assert!(!read.contains("workflow_pause_control"), "{read}");
    assert_eq!(
        serde_json::from_str::<Value>(&read).unwrap()["code"],
        "unavailable"
    );
    let write = host.confirm("pause", &preview).await;
    assert_eq!(write.status(), StatusCode::SERVICE_UNAVAILABLE);
    let write = text(write).await;
    assert!(!write.contains("workflow_pause_control"), "{write}");
}

// Given a synthetic home whose pause control is paused at a revision and watermark above 2^53
// When the resume is previewed and confirmed
// Then the preview carries them as exact decimal strings and the confirmation commits the next
//   revision, exact too
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn revisions_above_two_to_the_53_stay_exact_on_the_wire() {
    let host = Host::new().await;
    provision_and_approve(&host.engine).await;
    let revision: i64 = (1 << 53) + 1;
    let watermark: i64 = (1 << 53) + 3;
    host.db()
        .execute(
            "INSERT INTO workflow_pause_control(workflow_id,paused,revision,admission_watermark)
             VALUES ('relance',1,?1,?2)",
            [revision, watermark],
        )
        .unwrap();
    let preview = host.preview("resume").await;
    assert_eq!(
        preview["control"],
        json!({"paused": true, "revision": "9007199254740993", "watermark": "9007199254740995"})
    );
    let applied = host.confirm("resume", &token(&preview)).await;
    assert_eq!(applied.status(), StatusCode::OK);
    assert_eq!(
        body(applied).await,
        json!({"revision": "9007199254740994", "paused": false})
    );
}

impl Host {
    async fn retirement(&self) -> Value {
        let response = self
            .send(
                "GET",
                "/api/v1/workflows/relance/retirement",
                "",
                &[("cookie", &self.cookie)],
            )
            .await;
        assert_eq!(response.status(), StatusCode::OK);
        body(response).await
    }

    async fn retire_or_restore(&self, action: &str, seen: &Value) -> Response {
        let confirmation =
            json!({"state": seen["state"], "active_version": seen["active_version"]});
        self.confirm_body("relance", action, &confirmation.to_string())
            .await
    }

    async fn webhook_status(&self) -> String {
        let response = self
            .send(
                "GET",
                "/api/v1/sources/webhook",
                "",
                &[("cookie", &self.cookie)],
            )
            .await;
        body(response).await["status"].as_str().unwrap().to_owned()
    }
}

// Given an approved webhook workflow
// When the owner reads what retiring it would do, retires it, and a sender posts an event; then
//   confirms again from the earlier reading; then brings it back
// Then the sender gets the refusal of a stopped source and the source status says why, the
//   earlier reading changes nothing, and the workflow takes events again once back
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owner_retires_a_workflow_and_brings_it_back() {
    let host = Host::new().await;
    provision_and_approve(&host.engine).await;
    let seen = host.retirement().await;
    assert_eq!(seen["state"], "enabled");
    assert_eq!(seen["refusal"], Value::Null);
    let done = host.retire_or_restore("retire", &seen).await;
    assert_eq!(done.status(), StatusCode::OK);
    assert_eq!(body(done).await, json!({"state": "disabled"}));
    assert_eq!(
        host.post_event("e-1").await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(host.webhook_status().await, "workflow_retired");
    assert_eq!(
        code(
            host.retire_or_restore("retire", &seen).await,
            StatusCode::CONFLICT
        )
        .await,
        "already_retired"
    );
    assert_eq!(
        code(
            host.retire_or_restore("restore", &seen).await,
            StatusCode::CONFLICT
        )
        .await,
        "workflow_changed"
    );
    let retired = host.retirement().await;
    let back = host.retire_or_restore("restore", &retired).await;
    assert_eq!(body(back).await, json!({"state": "enabled"}));
    assert_eq!(host.post_event("e-1").await.status(), StatusCode::ACCEPTED);
    assert_eq!(
        code(
            host.retire_or_restore("restore", &seen).await,
            StatusCode::CONFLICT
        )
        .await,
        "not_retired"
    );
}

// Given an approved workflow
// When the retirement routes are called without the CSRF header or the owner's cookie, with
//   another body, or for an unknown workflow
// Then each is refused and the workflow stays in service
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_owner_with_a_strict_body_retires_a_workflow() {
    let host = Host::new().await;
    provision_and_approve(&host.engine).await;
    let good = r#"{"state":"enabled","active_version":1}"#;
    let path = "/api/v1/workflows/relance/retire";
    let bearer = format!("Bearer {TOKEN}");
    for headers in [
        vec![("authorization", bearer.as_str())],
        vec![("cookie", host.cookie.as_str()), ("origin", ORIGIN)],
    ] {
        let response = host.send("POST", path, good, &headers).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }
    for other in [
        "",
        r#"["enabled",1]"#,
        r#"{"state":"enabled"}{}"#,
        r#"{"state":"enabled","active_version":1,"force":true}"#,
    ] {
        let response = host.confirm_body("relance", "retire", other).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{other}");
    }
    let unknown = host.confirm_body("inconnu", "retire", good).await;
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
    assert_eq!(host.retirement().await["state"], "enabled");
}

// Given a run queued behind the host, none driving it
// When its cancellation is read and asked for by the bearer, without the CSRF header, with a
//   body, for an unknown run, then by the owner, then again
// Then only the owner's bodiless request cancels it, the reading says so in French, and a
//   finished run is refused with its own code
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owner_alone_cancels_a_run() {
    let host = Host::new().await;
    provision_and_approve(&host.engine).await;
    assert_eq!(host.post_event("e-1").await.status(), StatusCode::ACCEPTED);
    let run = host
        .engine
        .runs(&assistant_api::web::RunQuery::default())
        .unwrap()
        .items
        .remove(0)
        .id;
    let encoded = run.replace(':', "%3A");
    let cancel = format!("/api/v1/runs/{encoded}/cancel");
    let reading = format!("/api/v1/runs/{encoded}/cancellation");
    let bearer = format!("Bearer {TOKEN}");
    for (method, path) in [("GET", &reading), ("POST", &cancel)] {
        let refused = host
            .send(method, path, "", &[("authorization", &bearer)])
            .await;
        assert_eq!(refused.status(), StatusCode::FORBIDDEN, "{method}");
    }
    let cookie = [("cookie", host.cookie.as_str()), ("origin", ORIGIN)];
    let refused = host.send("POST", &cancel, "", &cookie).await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    let owner = [
        ("cookie", host.cookie.as_str()),
        ("origin", ORIGIN),
        ("x-assistant-request", "1"),
        ("content-type", "application/json"),
    ];
    let refused = host
        .send("POST", &cancel, r#"{"force":true}"#, &owner)
        .await;
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
    for (method, action) in [("GET", "cancellation"), ("POST", "cancel")] {
        let path = format!("/api/v1/runs/inconnue/{action}");
        let missing = host.send(method, &path, "", &owner).await;
        assert_eq!(missing.status(), StatusCode::NOT_FOUND, "{action}");
    }
    let read = body(host.send("GET", &reading, "", &owner).await).await;
    assert_eq!(
        (&read["state"], &read["cancel_requested"], &read["refusal"]),
        (&json!("queued"), &json!(false), &Value::Null)
    );
    assert!(read["sentences"][0].as_str().unwrap().contains("s’arrête"));
    let done = host.send("POST", &cancel, "", &owner).await;
    assert_eq!(done.status(), StatusCode::OK);
    assert_eq!(
        body(done).await,
        json!({"state": "cancelled", "cancel_requested": false})
    );
    let again = host.send("POST", &cancel, "", &owner).await;
    assert_eq!(code(again, StatusCode::CONFLICT).await, "run_finished");
    let read = body(host.send("GET", &reading, "", &owner).await).await;
    assert_eq!(read["refusal"], "run_finished");
}
