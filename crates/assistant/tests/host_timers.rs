//! The owner's timers and notices through the web host's router, with the host's timer worker
//! running on a wall clock the test moves, as `assistant serve` runs it. Every directory is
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
        let worker = tokio::spawn(engine.clone().run_timers());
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

    /// The unread notices once the worker has had time to see the clock.
    async fn notices_after(&self, advance: Duration) -> Vec<Value> {
        self.clock.advance(advance);
        tokio::time::sleep(Duration::from_millis(150)).await;
        self.read("/api/v1/notices").await["notices"]
            .as_array()
            .unwrap()
            .clone()
    }
}

async fn json_body(response: Response) -> Value {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

// Given a paired browser and the host's timer worker
// When the owner sets a one-shot and a 15-minute timer, a bearer and a request without CSRF try
//   to set one, time passes, the host restarts after missed intervals, the owner acknowledges a
//   notice and cancels the recurring timer
// Then only the paired owner sets timers; the worker fires each at its deadline with no request
//   made; the one-shot leaves one notice and is done; after the restart the missed intervals are
//   one notice counting them; an acknowledged notice leaves the unread list while a cancelled
//   timer's unread notice stays; nothing fires after the cancellation
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_worker_fires_the_owners_timers_across_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(HandClock::new(morning()));
    let host = Host::new(dir, clock).await;
    let bearer = format!("Bearer {TOKEN}");
    let once = json!({"label": "Sortir le linge", "in_minutes": 240});
    let refused = host
        .send(
            "POST",
            "/api/v1/timers",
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
            "/api/v1/timers",
            &once.to_string(),
            &[("cookie", &host.cookie), ("origin", ORIGIN)],
        )
        .await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    for bad in [
        json!({"label": "x"}),
        json!({"label": "x", "in_minutes": 0}),
    ] {
        let response = host.owner("/api/v1/timers", &bad).await;
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
    }
    let response = host
        .owner(
            "/api/v1/timers",
            &json!({"label": "x", "in_minutes": 5, "persona": "budget"}),
        )
        .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let created = host.owner("/api/v1/timers", &once).await;
    assert_eq!(created.status(), StatusCode::CREATED);
    let once = json_body(created).await;
    assert_eq!(once["created_by"], json!({"kind": "owner"}));
    assert_eq!(once["next_due_at"], "2026-12-09T13:00:00Z");
    let every = json_body(
        host.owner(
            "/api/v1/timers",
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
        .send("GET", "/api/v1/timers", "", &[("authorization", &bearer)])
        .await;
    assert_eq!(
        json_body(bearer_list).await["timers"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    assert!(
        host.notices_after(Duration::from_secs(14 * 60))
            .await
            .is_empty()
    );
    let notices = host.notices_after(Duration::from_secs(60)).await;
    assert_eq!(notices.len(), 1);
    assert_eq!(
        (
            notices[0]["label"].as_str(),
            notices[0]["occurrences"].as_u64()
        ),
        (Some("Bouger"), Some(1))
    );

    // The host is off for an hour: the missed intervals come back as the same unread notice.
    let host = host.restart(Duration::from_secs(60 * 60)).await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    let notices = host.read("/api/v1/notices").await["notices"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert_eq!(notices[0]["occurrences"].as_u64(), Some(5));
    let ack = format!("/api/v1/notices/{}/ack", notices[0]["id"].as_str().unwrap());
    let read = host.owner(&ack, &json!({})).await;
    assert_eq!(read.status(), StatusCode::OK);
    assert!(json_body(read).await["acknowledged_at"].is_string());
    assert_eq!(host.owner(&ack, &json!({})).await.status(), StatusCode::OK);
    assert!(
        host.read("/api/v1/notices").await["notices"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        host.read("/api/v1/notices?state=all").await["notices"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // The one-shot fires at 13:00, the recurring one again; cancelling stops the recurring one.
    let notices = host.notices_after(Duration::from_secs(165 * 60)).await;
    let labels: Vec<&str> = notices
        .iter()
        .map(|n| n["label"].as_str().unwrap())
        .collect();
    assert_eq!(labels.len(), 2, "{notices:?}");
    assert!(labels.contains(&"Sortir le linge") && labels.contains(&"Bouger"));
    let active = host.read("/api/v1/timers").await["timers"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0]["id"], every["id"]);
    let cancel = format!("/api/v1/timers/{}/cancel", every["id"].as_str().unwrap());
    let cancelled = host.owner(&cancel, &json!({})).await;
    assert_eq!(cancelled.status(), StatusCode::OK);
    assert_eq!(json_body(cancelled).await["state"], "cancelled");
    assert_eq!(
        host.owner(&cancel, &json!({})).await.status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        host.owner("/api/v1/timers/timer-missing/cancel", &json!({}))
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
    let after = host.notices_after(Duration::from_secs(3 * 3600)).await;
    assert_eq!(after, notices, "nothing fires after the cancellation");
    assert!(
        host.read("/api/v1/timers").await["timers"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        host.read("/api/v1/timers?state=all").await["timers"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        host.send(
            "GET",
            "/api/v1/timers?state=bogus",
            "",
            &[("cookie", &host.cookie)]
        )
        .await
        .status(),
        StatusCode::BAD_REQUEST
    );
    host.worker.abort();
}
