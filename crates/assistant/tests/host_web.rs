//! The engine host's web routes, through the router as a browser or a script reaches them.

use std::time::{Duration, SystemTime};

use assistant::pairing::{CODE_TTL, PairingStore, SESSION_TTL};
use assistant::web::{Class, HostConfig, HostState, ROUTES, Route, router};
use assistant_engine::{Engine, demo};
use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode, header},
    response::Response,
};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

const TOKEN: &str = "0123456789abcdef0123456789abcdef";
const ORIGIN: &str = "http://127.0.0.1:8711";
const PROBLEM: &str = "application/problem+json";

struct Host {
    dir: tempfile::TempDir,
    app: Router,
}

fn now_ms() -> i64 {
    i64::try_from(time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000).unwrap()
}

fn config(public_origin: Option<&str>) -> HostConfig {
    HostConfig {
        listen: "127.0.0.1:8711".parse().unwrap(),
        public_origin: public_origin.map(str::to_owned),
    }
}

impl Host {
    async fn new() -> Self {
        Self::with(config(None), |state| state).await
    }

    async fn with(config: HostConfig, adjust: impl FnOnce(HostState) -> HostState) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("engine.db");
        std::fs::write(demo::marker(&path), "demo\n").unwrap();
        demo::seed(&path, SystemTime::now()).await.unwrap();
        let engine = Engine::open(&path).unwrap();
        let state =
            HostState::new(engine, dir.path().join("browser.db"), TOKEN.into(), &config).unwrap();
        Self {
            app: router(adjust(state)),
            dir,
        }
    }

    fn pairing(&self) -> PairingStore {
        PairingStore::open(&self.dir.path().join("browser.db")).unwrap()
    }

    fn code(&self) -> String {
        self.pairing().mint_code(now_ms()).unwrap()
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

    async fn get(&self, path: &str, headers: &[(&str, &str)]) -> Response {
        self.send("GET", path, "", headers).await
    }

    async fn exchange(&self, code: &str, origin: Option<&str>) -> Response {
        let body = json!({ "code": code }).to_string();
        match origin {
            Some(origin) => {
                self.send(
                    "POST",
                    "/api/v1/pair/exchange",
                    &body,
                    &[("origin", origin)],
                )
                .await
            }
            None => self.send("POST", "/api/v1/pair/exchange", &body, &[]).await,
        }
    }

    /// Pair a browser and return its `Cookie` header.
    async fn pair(&self) -> String {
        let response = self.exchange(&self.code(), Some(ORIGIN)).await;
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        let cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
        cookie.split_once("; ").unwrap().0.to_owned()
    }
}

async fn json_body(response: Response) -> Value {
    serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap()
}

/// Assert a problem response: status, content type, no caching and its code.
async fn assert_problem(response: Response, status: StatusCode, code: &str) -> Value {
    assert_eq!(response.status(), status);
    assert_eq!(response.headers()[header::CONTENT_TYPE], PROBLEM);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let body = json_body(response).await;
    assert_eq!(body["code"], code);
    assert_eq!(body["status"], status.as_u16());
    assert!(body["title"].is_string());
    body
}

#[tokio::test]
async fn the_route_table_is_exact_and_every_other_route_is_not_found() {
    let expected = [
        ("GET", "/", Class::Public),
        ("GET", "/assets/{*path}", Class::Public),
        ("GET", "/api/v1/health", Class::Public),
        ("POST", "/api/v1/pair/exchange", Class::Public),
        ("GET", "/api/v1/session", Class::Read),
        ("POST", "/api/v1/logout", Class::Owner),
        ("GET", "/api/v1/tasks", Class::Read),
        ("GET", "/api/v1/tasks/{id}", Class::Read),
        ("POST", "/api/v1/tasks/{id}/done", Class::Owner),
        ("GET", "/api/v1/cards", Class::Read),
        ("GET", "/api/v1/cards/{id}", Class::Read),
        ("GET", "/api/v1/workflows", Class::Read),
        ("GET", "/api/v1/workflows/{id}", Class::Read),
        ("GET", "/api/v1/runs", Class::Read),
        ("GET", "/api/v1/runs/{id}", Class::Read),
        ("GET", "/api/v1/personas", Class::Read),
        ("GET", "/api/v1/personas/{persona}/tools", Class::Read),
        ("GET", "/api/v1/personas/{persona}/models", Class::Read),
        (
            "GET",
            "/api/v1/personas/{persona}/conversations",
            Class::Read,
        ),
        (
            "POST",
            "/api/v1/personas/{persona}/conversations",
            Class::Owner,
        ),
        (
            "GET",
            "/api/v1/personas/{persona}/conversations/{id}",
            Class::Read,
        ),
        (
            "DELETE",
            "/api/v1/personas/{persona}/conversations/{id}",
            Class::Owner,
        ),
        (
            "POST",
            "/api/v1/personas/{persona}/conversations/{id}/messages",
            Class::Owner,
        ),
        (
            "POST",
            "/api/v1/personas/{persona}/conversations/{id}/stop",
            Class::Owner,
        ),
        (
            "POST",
            "/api/v1/personas/{persona}/conversations/{id}/model",
            Class::Owner,
        ),
        (
            "POST",
            "/api/v1/personas/{persona}/conversations/{id}/permissions/{request_id}",
            Class::Owner,
        ),
        (
            "GET",
            "/api/v1/personas/{persona}/conversations/{id}/events",
            Class::Read,
        ),
        (
            "GET",
            "/api/v1/personas/{persona}/conversations/{id}/skills",
            Class::Read,
        ),
        (
            "GET",
            "/api/v1/personas/{persona}/conversations/{id}/context",
            Class::Read,
        ),
    ]
    .map(|(method, path, class)| Route {
        method,
        path,
        class,
    });
    assert_eq!(ROUTES, expected);
    let host = Host::new().await;
    let cookie = host.pair().await;
    // Unknown paths, the replaced prototype routes, a minting route and unmounted methods.
    for (method, path) in [
        ("GET", "/api/v1/unknown"),
        ("GET", "/api/v1"),
        ("GET", "/api/v1/settings"),
        ("GET", "/api/v1/simulations/demo"),
        ("POST", "/api/v1/workflows/demo-releve-matin/simulations"),
        (
            "POST",
            "/api/v1/workflows/demo-releve-matin/simulations/estimate",
        ),
        ("GET", "/api/v1/workflows/demo-releve-matin/versions/1"),
        ("POST", "/api/v1/workflows/demo-releve-matin/disable"),
        ("POST", "/api/v1/runs/event:1:demo-releve-matin/cancel"),
        ("DELETE", "/api/v1/workflows/demo-releve-matin"),
        ("POST", "/api/v1/pair"),
        ("GET", "/api/v1/pair/exchange"),
        ("POST", "/api/v1/tasks"),
        ("PATCH", "/api/v1/tasks/demo-task-edf"),
        ("DELETE", "/api/v1/session"),
        ("GET", "/v1/today"),
        ("POST", "/v1/pair/exchange"),
        ("GET", "/today"),
        ("POST", "/"),
        // nav's session routes the conversations do not mirror: no generic command, no
        // bypass, no raw MCP, no attachment, no prototype connect route.
        ("GET", "/api/v1/commands"),
        (
            "POST",
            "/api/v1/personas/coordinator/conversations/01J00000000000000000000000/commands",
        ),
        (
            "POST",
            "/api/v1/conversations/01J00000000000000000000000/bypass",
        ),
        (
            "POST",
            "/api/v1/conversations/01J00000000000000000000000/attachments",
        ),
        ("POST", "/api/v1/mcp/any/call"),
        ("GET", "/api/coordinator/connect"),
        ("GET", "/v1/sessions"),
        ("PUT", "/api/v1/conversations/01J00000000000000000000000"),
        // The conversations live under their persona; the unscoped routes are gone.
        ("GET", "/api/v1/conversations"),
        ("POST", "/api/v1/conversations"),
        ("GET", "/api/v1/conversations/01J00000000000000000000000"),
        ("GET", "/api/v1/models"),
        (
            "POST",
            "/api/v1/personas/coordinator/conversations/01J00000000000000000000000/bypass",
        ),
        ("POST", "/api/v1/personas/coordinator/tools"),
    ] {
        let response = host.send(method, path, "", &[("cookie", &cookie)]).await;
        assert_problem(response, StatusCode::NOT_FOUND, "not_found").await;
    }
    // GET routes declare GET only: HEAD is an unclassified method on a known path, before any
    // credential check, for Public and Read routes alike, with or without a credential.
    let bearer = format!("Bearer {TOKEN}");
    for (path, credential) in [
        ("/", None),
        ("/api/v1/health", None),
        ("/api/v1/tasks", None),
        ("/api/v1/tasks", Some(("cookie", cookie.as_str()))),
        ("/api/v1/session", Some(("authorization", bearer.as_str()))),
        (
            "/api/v1/cards/demo-card-edf",
            Some(("cookie", cookie.as_str())),
        ),
    ] {
        let headers: Vec<(&str, &str)> = credential.into_iter().collect();
        let response = host.send("HEAD", path, "", &headers).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "HEAD {path}");
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            PROBLEM,
            "HEAD {path}"
        );
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        // A HEAD answer never has a body (RFC 9110), so the problem's code is not sent; the GET
        // checks above prove the same refusal carries `not_found`.
        let body = response.into_body().collect().await.unwrap().to_bytes();
        assert!(body.is_empty(), "HEAD {path}");
    }
    let missing = host.get("/assets/missing.js", &[]).await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    assert_eq!(missing.headers()[header::CONTENT_TYPE], PROBLEM);
}

#[tokio::test]
async fn an_unpaired_browser_gets_the_page_and_no_data() {
    let host = Host::new().await;
    let tasks = host.get("/api/v1/tasks", &[]).await;
    assert_problem(tasks, StatusCode::UNAUTHORIZED, "unauthenticated").await;
    let unknown = host
        .get("/api/v1/tasks", &[("cookie", "assistant_session=00")])
        .await;
    assert_problem(unknown, StatusCode::UNAUTHORIZED, "unauthenticated").await;
    let page = host.get("/", &[]).await;
    assert_eq!(page.status(), StatusCode::OK);
    assert_eq!(
        page.headers()[header::CONTENT_TYPE],
        "text/html; charset=utf-8"
    );
    assert_eq!(page.headers()[header::REFERRER_POLICY], "no-referrer");
    let policy = page.headers()[header::CONTENT_SECURITY_POLICY]
        .to_str()
        .unwrap()
        .to_owned();
    let script_src = policy
        .split(';')
        .find(|d| d.trim().starts_with("script-src"))
        .unwrap();
    assert!(!script_src.contains("unsafe-inline"), "{policy}");
    assert!(policy.contains("default-src 'none'") && policy.contains("frame-ancestors 'none'"));
    let html = page.into_body().collect().await.unwrap().to_bytes();
    assert!(html.starts_with(b"<!doctype html>") || html.starts_with(b"<!DOCTYPE html>"));
    let health = host.get("/api/v1/health", &[]).await;
    assert_eq!(health.status(), StatusCode::OK);
    assert_eq!(json_body(health).await, json!({"status": "ok"}));
}

#[tokio::test]
async fn a_pairing_code_is_exchanged_once_for_a_strict_cookie() {
    let host = Host::new().await;
    let code = host.code();
    // A foreign page cannot spend the code, and the refusal leaves it usable.
    let foreign = host.exchange(&code, Some("http://evil.example")).await;
    assert_problem(foreign, StatusCode::FORBIDDEN, "origin").await;
    let paired = host.exchange(&code, Some(ORIGIN)).await;
    assert_eq!(paired.status(), StatusCode::NO_CONTENT);
    assert_eq!(paired.headers()[header::CACHE_CONTROL], "no-store");
    let cookie = paired.headers()[header::SET_COOKIE].to_str().unwrap();
    let (pair, attributes) = cookie.split_once("; ").unwrap();
    assert!(pair.starts_with("assistant_session=") && pair.len() > 20);
    assert_eq!(
        attributes,
        format!(
            "Path=/; HttpOnly; SameSite=Strict; Max-Age={}",
            SESSION_TTL / 1000
        )
    );
    let replay = host.exchange(&code, Some(ORIGIN)).await;
    assert_problem(replay, StatusCode::UNAUTHORIZED, "unauthenticated").await;
    // A script without Origin can pair with a fresh code.
    let scripted = host.exchange(&host.code(), None).await;
    assert_eq!(scripted.status(), StatusCode::NO_CONTENT);
    let expired = host.pairing().mint_code(now_ms() - CODE_TTL - 1).unwrap();
    let late = host.exchange(&expired, Some(ORIGIN)).await;
    assert_problem(late, StatusCode::UNAUTHORIZED, "unauthenticated").await;
    for body in ["{", r#"{"code":"c","colour":"red"}"#, r#"{"code":1}"#] {
        let response = host
            .send("POST", "/api/v1/pair/exchange", body, &[("origin", ORIGIN)])
            .await;
        assert_problem(response, StatusCode::BAD_REQUEST, "malformed").await;
    }
}

#[tokio::test]
async fn the_cookie_is_secure_behind_a_trusted_https_origin() {
    let host = Host::with(config(Some("https://assistant.example")), |s| s).await;
    let code = host.code();
    let local = host.exchange(&code, Some(ORIGIN)).await;
    assert_problem(local, StatusCode::FORBIDDEN, "origin").await;
    let paired = host
        .exchange(&code, Some("https://assistant.example"))
        .await;
    assert_eq!(paired.status(), StatusCode::NO_CONTENT);
    let cookie = paired.headers()[header::SET_COOKIE].to_str().unwrap();
    assert!(cookie.ends_with("; Secure"), "{cookie}");
    assert!(cookie.contains("; HttpOnly; SameSite=Strict;"), "{cookie}");
}

#[tokio::test]
async fn a_paired_browser_reads_tasks_and_cards() {
    let host = Host::new().await;
    let cookie = host.pair().await;
    let with = [("cookie", cookie.as_str())];
    let session = host.get("/api/v1/session", &with).await;
    assert_eq!(session.status(), StatusCode::OK);
    let session = json_body(session).await;
    assert_eq!(session["via"], "cookie");
    assert!(session["expires_at"].as_str().unwrap().ends_with('Z'));

    let tasks = host.get("/api/v1/tasks", &with).await;
    assert_eq!(tasks.status(), StatusCode::OK);
    assert_eq!(tasks.headers()[header::CONTENT_TYPE], "application/json");
    assert_eq!(tasks.headers()[header::CACHE_CONTROL], "no-store");
    let tasks = json_body(tasks).await;
    let ids: Vec<_> = tasks["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        ids,
        ["demo-task-parcel", "demo-task-insurance", "demo-task-edf"]
    );
    assert_eq!(tasks["watermark"], 0);
    assert!(tasks.get("next_cursor").is_none());
    assert_eq!(tasks["items"][2]["source_label"], demo::DEMO_LABEL);

    let owner = json_body(
        host.get("/api/v1/tasks?assignee=owner&limit=1", &with)
            .await,
    )
    .await;
    assert_eq!(owner["items"].as_array().unwrap().len(), 1);
    assert_eq!(owner["items"][0]["id"], "demo-task-insurance");
    let next = owner["next_cursor"].as_str().unwrap();
    let rest = json_body(
        host.get(
            &format!("/api/v1/tasks?assignee=owner&limit=1&cursor={next}"),
            &with,
        )
        .await,
    )
    .await;
    assert_eq!(rest["items"][0]["id"], "demo-task-edf");
    assert!(rest.get("next_cursor").is_none());

    let detail = host.get("/api/v1/tasks/demo-task-edf", &with).await;
    assert_eq!(detail.status(), StatusCode::OK);
    assert_eq!(detail.headers()[header::ETAG], "\"0\"");
    let detail = json_body(detail).await;
    assert_eq!(detail["data"], json!({"demo": true}));
    assert_eq!(detail["revision"], 0);

    let cards = json_body(host.get("/api/v1/cards?state=pending", &with).await).await;
    assert_eq!(cards["items"].as_array().unwrap().len(), 1);
    assert_eq!(cards["items"][0]["id"], "demo-card-edf");
    assert_eq!(cards["items"][0]["subject"]["kind"], "change");
    let card = host.get("/api/v1/cards/demo-card-edf", &with).await;
    assert_eq!(card.status(), StatusCode::OK);
    assert!(card.headers().get(header::ETAG).is_none());
    assert_eq!(json_body(card).await, cards["items"][0]);

    let missing = host.get("/api/v1/tasks/nope", &with).await;
    assert_problem(missing, StatusCode::NOT_FOUND, "not_found").await;
    let missing = host.get("/api/v1/cards/nope", &with).await;
    assert_problem(missing, StatusCode::NOT_FOUND, "not_found").await;
    let invalid = host.get("/api/v1/tasks?state=open&limit=500", &with).await;
    let invalid = assert_problem(invalid, StatusCode::UNPROCESSABLE_ENTITY, "invalid").await;
    let paths: Vec<_> = invalid["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, ["state", "limit"]);
    for query in ["colour=red", "limit=many"] {
        let response = host.get(&format!("/api/v1/cards?{query}"), &with).await;
        assert_problem(response, StatusCode::BAD_REQUEST, "malformed").await;
    }
}

#[tokio::test]
async fn the_bearer_reads_but_never_acts_as_the_owner() {
    let host = Host::new().await;
    let bearer = format!("Bearer {TOKEN}");
    let with = [("authorization", bearer.as_str())];
    let tasks = host.get("/api/v1/tasks", &with).await;
    assert_eq!(tasks.status(), StatusCode::OK);
    assert_eq!(json_body(tasks).await["items"].as_array().unwrap().len(), 3);
    let session = json_body(host.get("/api/v1/session", &with).await).await;
    assert_eq!(session, json!({"via": "bearer"}));
    let logout = host
        .send(
            "POST",
            "/api/v1/logout",
            "",
            &[
                ("authorization", bearer.as_str()),
                ("x-assistant-request", "1"),
                ("origin", ORIGIN),
            ],
        )
        .await;
    assert_problem(logout, StatusCode::FORBIDDEN, "owner_only").await;
    let wrong = host
        .get(
            "/api/v1/tasks",
            &[("authorization", "Bearer 0123456789abcdef0123456789abcdeX")],
        )
        .await;
    assert_problem(wrong, StatusCode::UNAUTHORIZED, "unauthenticated").await;
}

#[tokio::test]
async fn logout_needs_the_csrf_header_and_the_allowed_origin_then_ends_the_session() {
    let host = Host::new().await;
    let cookie = host.pair().await;
    let logout = |headers: Vec<(&'static str, String)>| {
        let host = &host;
        let mut all = vec![("cookie", cookie.clone())];
        all.extend(headers);
        async move {
            let refs: Vec<(&str, &str)> = all.iter().map(|(n, v)| (*n, v.as_str())).collect();
            host.send("POST", "/api/v1/logout", "", &refs).await
        }
    };
    let no_csrf = logout(vec![("origin", ORIGIN.into())]).await;
    assert_problem(no_csrf, StatusCode::FORBIDDEN, "csrf").await;
    let no_origin = logout(vec![("x-assistant-request", "1".into())]).await;
    assert_problem(no_origin, StatusCode::FORBIDDEN, "origin").await;
    let foreign = logout(vec![
        ("x-assistant-request", "1".into()),
        ("origin", "http://127.0.0.1:9999".into()),
    ])
    .await;
    assert_problem(foreign, StatusCode::FORBIDDEN, "origin").await;
    // Still signed in after the refusals.
    let tasks = host.get("/api/v1/tasks", &[("cookie", &cookie)]).await;
    assert_eq!(tasks.status(), StatusCode::OK);
    let done = logout(vec![
        ("x-assistant-request", "1".into()),
        ("origin", "http://localhost:8711".into()),
    ])
    .await;
    assert_eq!(done.status(), StatusCode::NO_CONTENT);
    assert_eq!(done.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(
        done.headers()[header::SET_COOKIE],
        "assistant_session=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0"
    );
    let after = host.get("/api/v1/tasks", &[("cookie", &cookie)]).await;
    assert_problem(after, StatusCode::UNAUTHORIZED, "unauthenticated").await;
    let logged_out = host.send("POST", "/api/v1/logout", "", &[]).await;
    assert_problem(logged_out, StatusCode::UNAUTHORIZED, "unauthenticated").await;
}

#[tokio::test]
async fn an_expired_session_is_unauthenticated() {
    let host = Host::new().await;
    let past = now_ms() - SESSION_TTL - 10_000;
    let mut pairing = host.pairing();
    let code = pairing.mint_code(past).unwrap();
    let (secret, expires_at) = pairing.exchange(&code, past + 1).unwrap().unwrap();
    assert!(expires_at < now_ms());
    let cookie = format!("assistant_session={secret}");
    let response = host.get("/api/v1/session", &[("cookie", &cookie)]).await;
    assert_problem(response, StatusCode::UNAUTHORIZED, "unauthenticated").await;
}

#[tokio::test]
async fn public_routes_are_rate_limited() {
    let host = Host::with(config(None), |state| {
        state.with_public_budget(2, Duration::from_secs(60))
    })
    .await;
    assert_eq!(
        host.get("/api/v1/health", &[]).await.status(),
        StatusCode::OK
    );
    assert_eq!(host.get("/", &[]).await.status(), StatusCode::OK);
    let limited = host.exchange("guess", Some(ORIGIN)).await;
    let retry = limited.headers()[header::RETRY_AFTER]
        .to_str()
        .unwrap()
        .to_owned();
    assert!(retry.parse::<u64>().unwrap() > 0);
    assert_problem(limited, StatusCode::TOO_MANY_REQUESTS, "rate_limited").await;
    // Authenticated reads have no public budget.
    let bearer = format!("Bearer {TOKEN}");
    let tasks = host
        .get("/api/v1/tasks", &[("authorization", &bearer)])
        .await;
    assert_eq!(tasks.status(), StatusCode::OK);
}

#[tokio::test]
async fn framework_rejections_are_problems_with_the_specified_codes() {
    let host = Host::new().await;
    let cookie = host.pair().await;
    let with = [("cookie", cookie.as_str())];
    // An oversized pairing body is malformed input, refused before any code is spent.
    let code = host.code();
    let oversized = format!(
        r#"{{"code":"{code}","pad":"{}"}}"#,
        "x".repeat(3 * 1024 * 1024)
    );
    let response = host
        .send(
            "POST",
            "/api/v1/pair/exchange",
            &oversized,
            &[("origin", ORIGIN)],
        )
        .await;
    assert_problem(response, StatusCode::BAD_REQUEST, "malformed").await;
    let paired = host.exchange(&code, Some(ORIGIN)).await;
    assert_eq!(paired.status(), StatusCode::NO_CONTENT);
    // An id that is not UTF-8 names no resource.
    for path in ["/api/v1/tasks/%FF", "/api/v1/cards/%FF%FE"] {
        let response = host.get(path, &with).await;
        assert_problem(response, StatusCode::NOT_FOUND, "not_found").await;
    }
}

const WORKFLOW_ROUTES: [&str; 4] = [
    "/api/v1/workflows",
    "/api/v1/workflows/demo-releve-matin",
    "/api/v1/runs?workflow=demo-releve-matin",
    "/api/v1/runs/event%3A1%3Ademo-releve-matin",
];

#[tokio::test]
async fn workflows_and_runs_are_read_routes_for_a_paired_browser_or_the_bearer() {
    let host = Host::new().await;
    for path in WORKFLOW_ROUTES {
        let unpaired = host.get(path, &[]).await;
        assert_problem(unpaired, StatusCode::UNAUTHORIZED, "unauthenticated").await;
    }
    let bearer = format!("Bearer {TOKEN}");
    let cookie = host.pair().await;
    for credential in [
        ("authorization", bearer.as_str()),
        ("cookie", cookie.as_str()),
    ] {
        let mut bodies = Vec::new();
        for path in WORKFLOW_ROUTES {
            let response = host.get(path, &[credential]).await;
            assert_eq!(response.status(), StatusCode::OK, "{path}");
            assert_eq!(response.headers()[header::CONTENT_TYPE], "application/json");
            assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
            bodies.push(json_body(response).await);
        }
        let [list, detail, runs, run] = <[Value; 4]>::try_from(bodies).unwrap();
        let ids: Vec<_> = list["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| w["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["demo-releve-weekend", "demo-releve-matin"]);
        assert_eq!(list["watermark"], 0);
        assert_eq!(
            list["items"][1]["sentence"],
            "Quand un événement demo.reading@1 arrive : écrit morning = dates.hour(now) < 12."
        );
        assert_eq!(detail["id"], "demo-releve-matin");
        assert_eq!(detail["active_version"], 1);
        assert_eq!(
            detail["graph"]["edges"],
            json!([{"from": "event", "to": "morning_check"}])
        );
        assert_eq!(
            detail["outputs"],
            json!([{"name": "morning", "type": "boolean"}])
        );
        assert_eq!(runs["items"].as_array().unwrap().len(), 1);
        assert_eq!(runs["items"][0]["id"], "event:1:demo-releve-matin");
        assert_eq!(run["state"], "succeeded");
        assert_eq!(run["path"][0]["node_id"], "morning_check");
        assert_eq!(
            run["outputs"],
            json!([{"name": "morning", "value": true, "triggering_time": "2026-12-07T08:30:00Z", "provenance": "external"}])
        );
        assert_eq!(run["effects"], json!([]));
        // Structure only: no node result, input or event payload reaches the wire.
        let text = run.to_string();
        assert!(!text.contains("kwh") && !text.contains("result"), "{text}");
    }
    let with = [("cookie", cookie.as_str())];
    let unescaped = json_body(
        host.get("/api/v1/runs/event:1:demo-releve-weekend", &with)
            .await,
    )
    .await;
    assert_eq!(unescaped["outputs"][0]["value"], false);
    for path in ["/api/v1/workflows/nope", "/api/v1/runs/nope"] {
        assert_problem(
            host.get(path, &with).await,
            StatusCode::NOT_FOUND,
            "not_found",
        )
        .await;
    }
    let invalid = host.get("/api/v1/runs?state=open&workflow=", &with).await;
    let invalid = assert_problem(invalid, StatusCode::UNPROCESSABLE_ENTITY, "invalid").await;
    let paths: Vec<_> = invalid["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, ["workflow", "state"]);
    for query in ["/api/v1/workflows?state=enabled", "/api/v1/runs?limit=many"] {
        assert_problem(
            host.get(query, &with).await,
            StatusCode::BAD_REQUEST,
            "malformed",
        )
        .await;
    }
}

/// The `state` and `revision` of task `id` in engine.db, read with a connection of its own.
fn task_row(host: &Host, id: &str) -> Option<(String, i64)> {
    let db = rusqlite::Connection::open_with_flags(
        host.dir.path().join("engine.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    db.query_row(
        "SELECT state, revision FROM task WHERE id=?1",
        [id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .ok()
}

// Given a demo task at revision 0 and a paired browser
// When the owner marks it done without the owner's credentials, CSRF header or Origin,
//   without If-Match, with a malformed or stale one, with a body, then at its revision, then
//   again, and marks a missing task done
// Then only the paired owner's request at the current revision changes the row, once, to done
//   at revision 1 (its ETag); every other request is refused with its problem and leaves the
//   row as it was
#[tokio::test]
async fn the_owner_marks_a_task_done_at_its_revision() {
    let host = Host::new().await;
    let cookie = host.pair().await;
    let path = "/api/v1/tasks/demo-task-edf/done";
    let bearer = format!("Bearer {TOKEN}");
    let owner = |extra: &'static [(&'static str, &'static str)]| {
        let mut headers = vec![
            ("cookie", cookie.as_str()),
            ("x-assistant-request", "1"),
            ("origin", ORIGIN),
        ];
        headers.extend_from_slice(extra);
        headers
    };
    let before = task_row(&host, "demo-task-edf");
    assert_eq!(before, Some(("todo".into(), 0)));
    type Refusal<'a> = (Vec<(&'a str, &'a str)>, &'a str, StatusCode, &'a str);
    let refusals: Vec<Refusal> = vec![
        (
            vec![("if-match", "\"0\"")],
            "",
            StatusCode::UNAUTHORIZED,
            "unauthenticated",
        ),
        (
            vec![
                ("authorization", bearer.as_str()),
                ("x-assistant-request", "1"),
                ("origin", ORIGIN),
                ("if-match", "\"0\""),
            ],
            "",
            StatusCode::FORBIDDEN,
            "owner_only",
        ),
        (
            vec![
                ("cookie", cookie.as_str()),
                ("origin", ORIGIN),
                ("if-match", "\"0\""),
            ],
            "",
            StatusCode::FORBIDDEN,
            "csrf",
        ),
        (
            vec![
                ("cookie", cookie.as_str()),
                ("x-assistant-request", "1"),
                ("if-match", "\"0\""),
            ],
            "",
            StatusCode::FORBIDDEN,
            "origin",
        ),
        (
            owner(&[]),
            "",
            StatusCode::PRECONDITION_REQUIRED,
            "precondition_required",
        ),
        (
            owner(&[("if-match", "0x")]),
            "",
            StatusCode::BAD_REQUEST,
            "malformed",
        ),
        (
            owner(&[("if-match", "*")]),
            "",
            StatusCode::BAD_REQUEST,
            "malformed",
        ),
        (
            owner(&[("if-match", "\"0\"")]),
            r#"{"state":"done"}"#,
            StatusCode::BAD_REQUEST,
            "malformed",
        ),
        (
            owner(&[("if-match", "\"3\"")]),
            "",
            StatusCode::PRECONDITION_FAILED,
            "task_changed",
        ),
    ];
    for (headers, body, status, code) in refusals {
        assert_problem(host.send("POST", path, body, &headers).await, status, code).await;
        assert_eq!(task_row(&host, "demo-task-edf"), before, "{code}");
    }
    let done = host
        .send("POST", path, "", &owner(&[("if-match", "\"0\"")]))
        .await;
    assert_eq!(done.status(), StatusCode::OK);
    assert_eq!(done.headers()[header::ETAG], "\"1\"");
    let body = json_body(done).await;
    assert_eq!(
        (body["state"].as_str(), body["revision"].as_u64()),
        (Some("done"), Some(1))
    );
    assert_eq!(task_row(&host, "demo-task-edf"), Some(("done".into(), 1)));
    assert_problem(
        host.send("POST", path, "", &owner(&[("if-match", "\"1\"")]))
            .await,
        StatusCode::CONFLICT,
        "transition_refused",
    )
    .await;
    assert_eq!(task_row(&host, "demo-task-edf"), Some(("done".into(), 1)));
    assert_problem(
        host.send(
            "POST",
            "/api/v1/tasks/missing/done",
            "",
            &owner(&[("if-match", "\"0\"")]),
        )
        .await,
        StatusCode::NOT_FOUND,
        "not_found",
    )
    .await;
}
