//! The owner's reminders and firings through the web host's router, with the host's reminder worker
//! running on a wall clock the test moves, as `bosco serve` runs it. Every directory is
//! temporary and no port is opened.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use assistant::pairing::PairingStore;
use assistant::web::{HostConfig, HostState, router};
use assistant_engine::Engine;
use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use axum::response::Response;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

#[path = "support/clock.rs"]
mod clock;
use clock::HandClock;

const TOKEN: &str = "0123456789abcdef0123456789abcdef";
const ORIGIN: &str = "http://127.0.0.1:8711";

/// 2026-12-09 10:00 in Paris.
fn morning() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_796_806_800)
}

struct Host {
    dir: tempfile::TempDir,
    app: Router,
    clock: Arc<HandClock>,
    worker: tokio::task::JoinHandle<()>,
    cookie: String,
}

impl Host {
    async fn new(dir: tempfile::TempDir, clock: Arc<HandClock>) -> Self {
        let path = dir.path().join("engine.db");
        // The writer of a stopped engine lets go of engine.db once it has drained.
        let mut engine = Engine::open_with_clock(&path, clock.clone());
        for _ in 0..100 {
            if !matches!(engine, Err(assistant_engine::EngineError::InUse(_))) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
            engine = Engine::open_with_clock(&path, clock.clone());
        }
        let engine = engine.unwrap();
        let worker = tokio::spawn(engine.clone().run_reminders());
        let config = HostConfig {
            listen: "127.0.0.1:8711".parse().unwrap(),
            public_origin: None,
        };
        let state =
            HostState::new(engine, dir.path().join("browser.db"), TOKEN.into(), &config).unwrap();
        let mut host = Self {
            dir,
            app: router(state),
            clock,
            worker,
            cookie: String::new(),
        };
        let now = i64::try_from(time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000)
            .unwrap();
        let code = PairingStore::open(&host.dir.path().join("browser.db"))
            .unwrap()
            .mint_code(now)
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

    /// The same home after the host stopped, stayed off for `off`, and started again.
    async fn restart(self, off: Duration) -> Self {
        let Self {
            dir,
            app,
            clock,
            worker,
            ..
        } = self;
        worker.abort();
        let _ = worker.await;
        drop(app);
        clock.advance(off);
        Self::new(dir, clock).await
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

    async fn read(&self, path: &str) -> Value {
        let response = self
            .send("GET", path, "", &[("cookie", &self.cookie)])
            .await;
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        json_body(response).await
    }

    async fn owner(&self, path: &str, body: &Value) -> Response {
        self.send(
            "POST",
            path,
            &body.to_string(),
            &[
                ("cookie", &self.cookie),
                ("x-assistant-request", "1"),
                ("origin", ORIGIN),
            ],
        )
        .await
    }

    /// The unread firings once the worker has had time to see the clock.
    async fn firings_after(&self, advance: Duration) -> Vec<Value> {
        self.clock.advance(advance);
        tokio::time::sleep(Duration::from_millis(150)).await;
        self.read("/api/v1/reminder-firings").await["firings"]
            .as_array()
            .unwrap()
            .clone()
    }
}

async fn json_body(response: Response) -> Value {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

// Given a paired browser and the host's reminder worker
// When the owner sets a one-shot and a 15-minute reminder, a bearer and a request without CSRF try
//   to set one, time passes, the host restarts after missed intervals, the owner acknowledges a
//   firing and cancels the recurring reminder
// Then only the paired owner sets reminders; the worker fires each at its deadline with no request
//   made; the one-shot leaves one firing and is done; after the restart the missed intervals are
//   one firing counting them; an acknowledged firing leaves the unread list while a cancelled
//   reminder's unread firing stays; nothing fires after the cancellation
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_worker_fires_the_owners_reminders_across_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(HandClock::new(morning()));
    let host = Host::new(dir, clock).await;
    let bearer = format!("Bearer {TOKEN}");
    let once = json!({"label": "Sortir le linge", "in_minutes": 240});
    let refused = host
        .send(
            "POST",
            "/api/v1/reminders",
            &once.to_string(),
            &[
                ("authorization", &bearer),
                ("x-assistant-request", "1"),
                ("origin", ORIGIN),
            ],
        )
        .await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    let refused = host
        .send(
            "POST",
            "/api/v1/reminders",
            &once.to_string(),
            &[("cookie", &host.cookie), ("origin", ORIGIN)],
        )
        .await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    for bad in [
        json!({"label": "x"}),
        json!({"label": "x", "in_minutes": 0}),
    ] {
        let response = host.owner("/api/v1/reminders", &bad).await;
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
    }
    let response = host
        .owner(
            "/api/v1/reminders",
            &json!({"label": "x", "in_minutes": 5, "persona": "budget"}),
        )
        .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let created = host.owner("/api/v1/reminders", &once).await;
    assert_eq!(created.status(), StatusCode::CREATED);
    let once = json_body(created).await;
    assert_eq!(once["created_by"], json!({"kind": "owner"}));
    assert_eq!(once["next_due_at"], "2026-12-09T13:00:00Z");
    let every = json_body(
        host.owner(
            "/api/v1/reminders",
            &json!({"label": "Bouger", "every_minutes": 15}),
        )
        .await,
    )
    .await;
    assert_eq!(
        (every["kind"].as_str(), every["every_minutes"].as_u64()),
        (Some("every"), Some(15))
    );
    let bearer_list = host
        .send(
            "GET",
            "/api/v1/reminders",
            "",
            &[("authorization", &bearer)],
        )
        .await;
    assert_eq!(
        json_body(bearer_list).await["reminders"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    assert!(
        host.firings_after(Duration::from_secs(14 * 60))
            .await
            .is_empty()
    );
    let firings = host.firings_after(Duration::from_secs(60)).await;
    assert_eq!(firings.len(), 1);
    assert_eq!(
        (
            firings[0]["label"].as_str(),
            firings[0]["occurrences"].as_u64()
        ),
        (Some("Bouger"), Some(1))
    );

    // The host is off for an hour: the missed intervals come back as the same unread firing.
    let host = host.restart(Duration::from_secs(60 * 60)).await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    let firings = host.read("/api/v1/reminder-firings").await["firings"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(firings.len(), 1, "{firings:?}");
    assert_eq!(firings[0]["occurrences"].as_u64(), Some(5));
    let ack = format!(
        "/api/v1/reminder-firings/{}/ack",
        firings[0]["id"].as_str().unwrap()
    );
    let read = host.owner(&ack, &json!({})).await;
    assert_eq!(read.status(), StatusCode::OK);
    assert!(json_body(read).await["acknowledged_at"].is_string());
    assert_eq!(host.owner(&ack, &json!({})).await.status(), StatusCode::OK);
    assert!(
        host.read("/api/v1/reminder-firings").await["firings"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        host.read("/api/v1/reminder-firings?state=all").await["firings"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // The one-shot fires at 13:00, the recurring one again; cancelling stops the recurring one.
    let firings = host.firings_after(Duration::from_secs(165 * 60)).await;
    let labels: Vec<&str> = firings
        .iter()
        .map(|n| n["label"].as_str().unwrap())
        .collect();
    assert_eq!(labels.len(), 2, "{firings:?}");
    assert!(labels.contains(&"Sortir le linge") && labels.contains(&"Bouger"));
    let active = host.read("/api/v1/reminders").await["reminders"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0]["id"], every["id"]);
    let cancel = format!("/api/v1/reminders/{}/cancel", every["id"].as_str().unwrap());
    let cancelled = host.owner(&cancel, &json!({})).await;
    assert_eq!(cancelled.status(), StatusCode::OK);
    assert_eq!(json_body(cancelled).await["state"], "cancelled");
    assert_eq!(
        host.owner(&cancel, &json!({})).await.status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        host.owner("/api/v1/reminders/reminder-missing/cancel", &json!({}))
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
    let after = host.firings_after(Duration::from_secs(3 * 3600)).await;
    assert_eq!(after, firings, "nothing fires after the cancellation");
    assert!(
        host.read("/api/v1/reminders").await["reminders"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        host.read("/api/v1/reminders?state=all").await["reminders"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        host.send(
            "GET",
            "/api/v1/reminders?state=bogus",
            "",
            &[("cookie", &host.cookie)]
        )
        .await
        .status(),
        StatusCode::BAD_REQUEST
    );
    host.worker.abort();
}
