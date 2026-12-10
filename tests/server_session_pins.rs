//! Byte-level pins of `nav`'s session HTTP surface: the request guards in their order, the SSE
//! framing (headers, replay, resync, keep-alive) and the exact error bodies of the session
//! routes. The session routes' parsing and streaming are shared with another host, so any change
//! to these bytes would reach every WithNav client (`nav web`, the TUI, the VS Code extension).

use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

use withnav::server::{AppState, app};

mod common;
use common::server::TestServerConfig;

struct Answer {
    status: StatusCode,
    headers: axum::http::HeaderMap,
    body: String,
}

async fn send(router: &Router, request: Request<Body>) -> Answer {
    let response = router.clone().oneshot(request).await.expect("infallible");
    let (parts, body) = response.into_parts();
    let body = body.collect().await.expect("body").to_bytes();
    Answer {
        status: parts.status,
        headers: parts.headers,
        body: String::from_utf8(body.to_vec()).expect("utf-8"),
    }
}

fn request(
    method: &str,
    uri: &str,
    headers: &[(&str, &str)],
    body: Option<Value>,
) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    match body {
        Some(body) => builder
            .header("content-type", "application/json")
            .body(Body::from(body.to_string())),
        None => builder.body(Body::empty()),
    }
    .expect("request")
}

fn workspace(tmp: &std::path::Path) -> String {
    let ws = tmp.join("ws");
    std::fs::create_dir_all(&ws).expect("workspace");
    ws.to_str().expect("utf-8").to_owned()
}

async fn create(router: &Router, ws: &str) -> String {
    let answer = send(
        router,
        request(
            "POST",
            "/v1/sessions",
            &[],
            Some(json!({ "workspace": ws })),
        ),
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    let body: Value = serde_json::from_str(&answer.body).expect("json");
    body["session_id"].as_str().expect("id").to_owned()
}

// Given a server with an owner token that has latched its shutdown
// When requests fail several guards at once
// Then the first failing guard answers, in the order Host 421, Origin 403, token 401,
//   admission 503, each with an empty body
#[tokio::test]
async fn guards_answer_in_order_host_origin_token_admission() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let state: AppState = TestServerConfig::unreachable(tmp.path())
        .bearer_token("owner-token")
        .state();
    let router = app(state.clone());
    let shutdown = send(
        &router,
        request(
            "POST",
            "/v1/shutdown",
            &[("authorization", "Bearer owner-token")],
            Some(json!({ "force": true })),
        ),
    )
    .await;
    assert_eq!(shutdown.status, StatusCode::ACCEPTED);

    let cases: [(&[(&str, &str)], StatusCode); 4] = [
        (
            &[
                ("host", "evil.example:80"),
                ("origin", "http://evil.example"),
            ],
            StatusCode::MISDIRECTED_REQUEST,
        ),
        (
            &[("host", "127.0.0.1"), ("origin", "http://evil.example")],
            StatusCode::FORBIDDEN,
        ),
        (
            &[("host", "127.0.0.1"), ("origin", "http://127.0.0.1")],
            StatusCode::UNAUTHORIZED,
        ),
        (
            &[
                ("host", "127.0.0.1"),
                ("origin", "http://127.0.0.1"),
                ("authorization", "Bearer owner-token"),
            ],
            StatusCode::SERVICE_UNAVAILABLE,
        ),
    ];
    for (headers, expected) in cases {
        let answer = send(
            &router,
            request("GET", "/v1/sessions?workspace=/w", headers, None),
        )
        .await;
        assert_eq!(answer.status, expected, "{headers:?}");
        assert_eq!(answer.body, "", "{headers:?}");
    }
}

// Given a live session
// When its events are read without a cursor, then with a cursor past the head
// Then the stream is `text/event-stream`, uncached; the replay starts with `id: 0` and a JSON
//   envelope; the rejected cursor gets exactly one resync frame and the stream ends
#[tokio::test]
async fn event_stream_headers_replay_frame_and_resync_bytes() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let state = TestServerConfig::unreachable(tmp.path()).state();
    let router = app(state.clone());
    let id = create(&router, &workspace(tmp.path())).await;

    let response = router
        .clone()
        .oneshot(request(
            "GET",
            &format!("/v1/sessions/{id}/events"),
            &[],
            None,
        ))
        .await
        .expect("infallible");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "text/event-stream");
    assert_eq!(response.headers()["cache-control"], "no-cache");
    let mut body = response.into_body();
    let first = body
        .frame()
        .await
        .expect("a frame")
        .expect("ok")
        .into_data()
        .expect("data");
    let first = String::from_utf8(first.to_vec()).expect("utf-8");
    assert!(first.starts_with("id: 0\ndata: {"), "{first:?}");
    assert!(first.ends_with("}\n\n"), "{first:?}");
    let envelope: Value =
        serde_json::from_str(&first["id: 0\ndata: ".len()..first.len() - 2]).expect("envelope");
    assert_eq!(envelope["seq"], 0);
    assert_eq!(envelope["kind"], "session.start");
    drop(body);

    let resync = send(
        &router,
        request(
            "GET",
            &format!("/v1/sessions/{id}/events"),
            &[("last-event-id", "9999999")],
            None,
        ),
    )
    .await;
    assert_eq!(resync.status, StatusCode::OK);
    assert_eq!(resync.headers["content-type"], "text/event-stream");
    assert_eq!(
        resync.body,
        "event: resync\ndata: cursor out of range; reload\n\n"
    );
    state.close_all().await;
}

// Given a live session whose replay was read
// When nothing happens for the keep-alive interval
// Then the stream sends a bare `:` comment line, the same every 15 seconds
#[tokio::test]
async fn an_idle_event_stream_sends_the_keep_alive_comment() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let state = TestServerConfig::unreachable(tmp.path()).state();
    let router = app(state.clone());
    let id = create(&router, &workspace(tmp.path())).await;
    let response = router
        .clone()
        .oneshot(request(
            "GET",
            &format!("/v1/sessions/{id}/events"),
            &[],
            None,
        ))
        .await
        .expect("infallible");
    let mut body = response.into_body();
    let start = std::time::Instant::now();
    let keep_alive = loop {
        let frame = tokio::time::timeout(Duration::from_secs(30), body.frame())
            .await
            .expect("a frame within 30 s")
            .expect("open")
            .expect("ok")
            .into_data()
            .expect("data");
        let text = String::from_utf8(frame.to_vec()).expect("utf-8");
        if !text.starts_with("id: ") {
            break text;
        }
    };
    assert_eq!(keep_alive, ":\n\n");
    assert!(
        start.elapsed() >= Duration::from_secs(14),
        "{:?}",
        start.elapsed()
    );
    state.close_all().await;
}

// Given a live session
// When `Last-Event-ID` is not a number
// Then it is no cursor at all: the replay starts from seq 0, never coerced to a cursor of 0
#[tokio::test]
async fn a_malformed_cursor_replays_from_the_start() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let state = TestServerConfig::unreachable(tmp.path()).state();
    let router = app(state.clone());
    let id = create(&router, &workspace(tmp.path())).await;
    for cursor in ["abc", "-1", ""] {
        let response = router
            .clone()
            .oneshot(request(
                "GET",
                &format!("/v1/sessions/{id}/events"),
                &[("last-event-id", cursor)],
                None,
            ))
            .await
            .expect("infallible");
        let frame = response
            .into_body()
            .frame()
            .await
            .expect("a frame")
            .expect("ok")
            .into_data()
            .expect("data");
        assert!(frame.starts_with(b"id: 0\n"), "{cursor:?}: {frame:?}");
    }
    state.close_all().await;
}

// Given a server with no token
// When the session routes get malformed or refused input
// Then each answers its exact status and body, before any session work
#[tokio::test]
async fn session_route_refusals_keep_their_exact_bodies() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let state = TestServerConfig::unreachable(tmp.path()).state();
    let router = app(state.clone());
    let ws = workspace(tmp.path());
    let id = create(&router, &ws).await;
    let unknown = ulid::Ulid::generate().to_string();

    let cases: Vec<(Request<Body>, StatusCode, String)> = vec![
        (
            request("GET", "/v1/sessions", &[], None),
            StatusCode::BAD_REQUEST,
            r#"{"error":"malformed request body: missing query parameter: workspace"}"#.into(),
        ),
        (
            request("GET", "/v1/models", &[], None),
            StatusCode::BAD_REQUEST,
            r#"{"error":"malformed request body: missing query parameter: workspace"}"#.into(),
        ),
        (
            request("POST", "/v1/sessions", &[], Some(json!({ "workspace": "rel/ws" }))),
            StatusCode::BAD_REQUEST,
            r#"{"error":"malformed request body: workspace must be an absolute path"}"#.into(),
        ),
        (
            request(
                "POST",
                "/v1/sessions",
                &[],
                Some(json!({ "workspace": "rel/ws", "resume": "nope" })),
            ),
            StatusCode::NOT_FOUND,
            r#"{"error":"session not found: nope"}"#.into(),
        ),
        (
            request(
                "POST",
                "/v1/sessions",
                &[],
                Some(json!({ "workspace": ws, "resume": id, "model": "default" })),
            ),
            StatusCode::BAD_REQUEST,
            r#"{"error":"malformed request body: resume accepts only workspace and resume; saved editor and selection are retained"}"#.into(),
        ),
        (
            request(
                "POST",
                "/v1/sessions",
                &[],
                Some(json!({ "workspace": ws, "colour": "red" })),
            ),
            StatusCode::BAD_REQUEST,
            r#"{"error":"malformed request body: Failed to deserialize the JSON body into the target type: colour: unknown field `colour`, expected one of `workspace`, `model`, `editor`, `agent`, `variant`, `resume` at line 1 column 9"}"#.into(),
        ),
        (
            request(
                "POST",
                &format!("/v1/sessions/{id}/messages"),
                &[],
                Some(json!({
                    "target_actor_id": "agent:main",
                    "mode": "later",
                    "content": [{"type": "text", "text": "hi"}],
                })),
            ),
            StatusCode::BAD_REQUEST,
            r#"{"error":"malformed request body: unknown mode: later"}"#.into(),
        ),
        (
            request(
                "POST",
                &format!("/v1/sessions/{unknown}/messages"),
                &[],
                Some(json!({
                    "target_actor_id": "agent:main",
                    "mode": "later",
                    "content": [{"type": "text", "text": "hi"}],
                })),
            ),
            StatusCode::NOT_FOUND,
            format!(r#"{{"error":"session not found: {unknown}"}}"#),
        ),
        (
            request("GET", "/v1/sessions/not-an-id/events", &[], None),
            StatusCode::NOT_FOUND,
            r#"{"error":"session not found: not-an-id"}"#.into(),
        ),
        (
            request("GET", &format!("/v1/sessions/{unknown}/events"), &[], None),
            StatusCode::NOT_FOUND,
            format!(r#"{{"error":"session not found: {unknown}"}}"#),
        ),
    ];
    for (req, expected, body) in cases {
        let what = format!("{} {}", req.method(), req.uri());
        let answer = send(&router, req).await;
        assert_eq!(answer.status, expected, "{what}: {}", answer.body);
        assert_eq!(answer.body, body, "{what}");
    }

    for path in ["", "/skills", "/context"] {
        let answer = send(
            &router,
            request("GET", &format!("/v1/sessions/not-an-id{path}"), &[], None),
        )
        .await;
        assert_eq!(answer.status, StatusCode::NOT_FOUND, "{path}");
        assert_eq!(answer.body, r#"{"error":"session not found: not-an-id"}"#);
    }
    let stop = send(
        &router,
        request("POST", "/v1/sessions/not-an-id/stop", &[], None),
    )
    .await;
    assert_eq!(stop.status, StatusCode::NOT_FOUND);
    assert_eq!(stop.body, r#"{"error":"session not found: not-an-id"}"#);
    state.close_all().await;
}

// Given one live session in a workspace
// When the workspace's sessions are listed
// Then every field of its row keeps its name, order and value
#[tokio::test]
async fn the_session_list_row_keeps_every_field() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let state = TestServerConfig::unreachable(tmp.path()).state();
    let router = app(state.clone());
    let ws = workspace(tmp.path());
    let id = create(&router, &ws).await;
    let encoded: String = ws
        .bytes()
        .map(|b| match b {
            b'/' | b'-' | b'.' | b'_' => (b as char).to_string(),
            b if b.is_ascii_alphanumeric() => (b as char).to_string(),
            b => format!("%{b:02X}"),
        })
        .collect();
    let list = send(
        &router,
        request(
            "GET",
            &format!("/v1/sessions?workspace={encoded}"),
            &[],
            None,
        ),
    )
    .await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.body);
    let mut normalized = list.body.replace(&id, "<id>");
    for generated in ["created_at", "updated_at", "incarnation"] {
        let pattern = regex::Regex::new(&format!(r#""{generated}":"[^"]+""#)).expect("regex");
        assert!(pattern.is_match(&normalized), "{generated}");
        normalized = pattern
            .replace(
                &normalized,
                format!(r#""{generated}":"<generated>""#).as_str(),
            )
            .into_owned();
    }
    assert_eq!(
        normalized,
        r#"{"sessions":[{"yolo":false,"permissions_unavailable":null,"bypass":false,"bypass_seq":0,"incarnation":"<generated>","editor":false,"read_only":false,"resume_disabled_reason":null,"id":"<id>","title":null,"created_at":"<generated>","updated_at":"<generated>","message_count":0,"agent":"build","model":"mock/mock-model","variant":null,"source":"config","variant_source":"model_default","gateway":"mock","upstream_id":"mock-model","current_seq":0,"live":true}]}"#
    );
    state.close_all().await;
}
