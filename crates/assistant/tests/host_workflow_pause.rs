//! The owner's pause, retirement and run cancellation of a workflow through the web host's real
//! router: who may call them and what each answers. Every home is temporary, every token minted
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

    /// The same home after the host stopped and started again.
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

    /// How `workflow` stands, read with the owner's cookie.
    async fn pause_state(&self, workflow: &str) -> Value {
        let response = self
            .send(
                "GET",
                &format!("/api/v1/workflows/{workflow}/pause"),
                "",
                &[("cookie", &self.cookie)],
            )
            .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        body(response).await
    }

    /// The owner presses « Mettre en pause » (`pause`) or « Reprendre » (`resume`).
    async fn press(&self, workflow: &str, action: &str) -> Value {
        let response = self.confirm_body(workflow, action, "").await;
        assert_eq!(response.status(), StatusCode::OK);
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

// Given an approved webhook-only workflow
// When the pause routes are called without the owner's cookie, with the bearer, without the CSRF
//   header, from another origin, with a body or for an unknown workflow
// Then each is refused and the workflow is not paused
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_owner_pauses_a_workflow() {
    let host = Host::new().await;
    provision_and_approve(&host.engine).await;
    let pause = "/api/v1/workflows/relance/pause";
    let bearer = format!("Bearer {TOKEN}");
    let cookie = ("cookie", host.cookie.as_str());
    let csrf = ("x-assistant-request", "1");
    for (method, headers, status) in [
        ("GET", vec![], StatusCode::UNAUTHORIZED),
        (
            "GET",
            vec![("authorization", bearer.as_str())],
            StatusCode::FORBIDDEN,
        ),
        (
            "POST",
            vec![("authorization", bearer.as_str()), csrf, ("origin", ORIGIN)],
            StatusCode::FORBIDDEN,
        ),
        (
            "POST",
            vec![cookie, ("origin", ORIGIN)],
            StatusCode::FORBIDDEN,
        ),
        (
            "POST",
            vec![cookie, csrf, ("origin", "http://evil.example")],
            StatusCode::FORBIDDEN,
        ),
    ] {
        let response = host.send(method, pause, "", &headers).await;
        assert_eq!(response.status(), status, "{method} {headers:?}");
    }
    let refused = host
        .confirm_body("relance", "pause", r#"{"force":true}"#)
        .await;
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
    for action in ["pause", "resume"] {
        let unknown = host.confirm_body("nope", action, "").await;
        assert_eq!(code(unknown, StatusCode::NOT_FOUND).await, "not_found");
    }
    assert_eq!(host.pause_state("relance").await["paused"], json!(false));
}

// Given an approved cron workflow every five minutes with policy once
// When the owner pauses it, twenty minutes pass, he reads it and resumes it
// Then the pause says what becomes of the missed occurrences; nothing is admitted meanwhile; the
//   reading names the one occurrence to catch up, which runs after the resume
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owner_pauses_and_resumes_a_cron_workflow() {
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
    assert_eq!(
        host.pause_state("cron").await["sentences"],
        json!([
            "Aucune exécution n’est en cours.",
            "Les échéances du cron manquées seront rattrapées à la reprise selon catch_up (once : une seule exécution)."
        ])
    );
    assert_eq!(host.press("cron", "pause").await["paused"], json!(true));

    host.clock.advance(Duration::from_secs(20 * 60));
    assert_eq!(host.engine.wake_due_crons().await.unwrap(), 0);
    let paused = host.pause_state("cron").await;
    assert_eq!(paused["catch_up"].as_array().unwrap().len(), 1, "{paused}");

    assert_eq!(host.press("cron", "resume").await["paused"], json!(false));
    assert_eq!(host.engine.wake_due_crons().await.unwrap(), 1);
}

// Given an approved owner-note workflow, paused
// When a note is sent, the workflow resumed and the same note sent again
// Then the note is refused as workflow_paused, then starts its run
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_note_is_refused_while_its_workflow_is_paused() {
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
    let note = || {
        host.engine
            .run_owner_note("notes", "R-1", "Rappeler le plombier", None)
    };
    host.press("notes", "pause").await;
    assert_eq!(
        note().await.unwrap(),
        assistant_engine::NoteSubmitted::Refused(assistant_engine::Refusal::WorkflowPaused)
    );
    host.press("notes", "resume").await;
    assert!(matches!(
        note().await.unwrap(),
        assistant_engine::NoteSubmitted::Started(_)
    ));
}

// Given a webhook workflow the owner paused, pressing twice
// When an event arrives, the host restarts and he presses « Reprendre » twice
// Then the second press answers as the first; the pause outlives the restart, says one run
//   waits, never shows the sender's id or the source's token, and the resume leaves it queued
//   for its worker
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn events_received_during_a_pause_wait_for_the_resume() {
    let host = Host::new().await;
    provision_and_approve(&host.engine).await;
    let first = host.press("relance", "pause").await;
    assert_eq!(host.press("relance", "pause").await, first);
    assert_eq!(
        host.post_event("sender-secret-a").await.status(),
        StatusCode::ACCEPTED
    );
    let host = host.restart().await;
    let paused = host.pause_state("relance").await;
    assert_eq!(
        paused,
        json!({
            "paused": true,
            "sentences": ["1 exécution(s) en attente repartiront à la reprise."],
            "catch_up": []
        })
    );

    let resumed = host.press("relance", "resume").await;
    assert_eq!(resumed["paused"], json!(false));
    assert_eq!(
        host.press("relance", "resume").await["paused"],
        json!(false)
    );
    for shown in [paused.to_string(), resumed.to_string()] {
        for private in ["sender-secret-a", SOURCE_TOKEN] {
            assert!(!shown.contains(private), "{shown}");
        }
    }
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
