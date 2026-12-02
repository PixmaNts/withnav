use assistant::{
    AssistantDirs,
    api::{ApiState, router},
    domain::DomainStore,
    pairing::PairingStore,
    seed::{self, Dataset},
};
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
const HOST: &str = "assistant.test:8711";

struct Fixture {
    _home: tempfile::TempDir,
    dirs: AssistantDirs,
    app: Router,
    now: i64,
}

impl Fixture {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let dirs = AssistantDirs::under(home.path()).unwrap();
        let now = i64::try_from(time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000)
            .unwrap();
        seed::seed(&dirs, Dataset::Demo, now).unwrap();
        let app = router(ApiState::new(dirs.work_db(), TOKEN.into()).unwrap());
        Self {
            _home: home,
            dirs,
            app,
            now,
        }
    }

    fn code(&self) -> String {
        PairingStore::open(&self.dirs.work_db().with_file_name("browser.db"))
            .unwrap()
            .mint_code(self.now)
            .unwrap()
    }

    async fn request(
        &self,
        method: &str,
        path: &str,
        body: Value,
        headers: &[(&str, &str)],
    ) -> Response {
        let mut req = Request::builder()
            .method(method)
            .uri(path)
            .header(header::HOST, HOST)
            .header(header::CONTENT_TYPE, "application/json");
        for (name, value) in headers {
            req = req.header(*name, *value);
        }
        self.app
            .clone()
            .oneshot(req.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap()
    }

    async fn pair(&self) -> String {
        let response = self
            .request(
                "POST",
                "/v1/pair/exchange",
                json!({"code":self.code()}),
                &[("origin", "http://assistant.test:8711")],
            )
            .await;
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        let cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
        let (pair, attributes) = cookie.split_once("; ").unwrap();
        assert!(pair.starts_with("assistant_session="));
        assert_eq!(
            attributes,
            "Path=/; HttpOnly; SameSite=Strict; Max-Age=2592000"
        );
        format!("other=example; {pair}")
    }
}

async fn body(response: Response) -> Value {
    serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap()
}

#[tokio::test]
async fn cookie_authenticates_reads_and_events_and_reports_expiry() {
    let f = Fixture::new();
    assert_eq!(
        f.request("GET", "/v1/today", Value::Null, &[])
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let cookie = f.pair().await;
    let headers = [("cookie", cookie.as_str())];
    let today = f.request("GET", "/v1/today", Value::Null, &headers).await;
    assert_eq!(today.status(), StatusCode::OK);
    assert_eq!(today.headers()[header::CACHE_CONTROL], "no-store");
    let events = f.request("GET", "/v1/events", Value::Null, &headers).await;
    assert_eq!(events.status(), StatusCode::OK);
    assert_eq!(events.headers()[header::CONTENT_TYPE], "text/event-stream");
    let session = body(f.request("GET", "/v1/session", Value::Null, &headers).await).await;
    assert_eq!(session["via"], "cookie");
    assert!(session["expires_at"].as_i64().unwrap() > f.now);
    let bearer = format!("Bearer {TOKEN}");
    assert_eq!(
        body(
            f.request(
                "GET",
                "/v1/session",
                Value::Null,
                &[("authorization", &bearer), ("cookie", &cookie)]
            )
            .await
        )
        .await,
        json!({"via":"bearer"})
    );
}

#[tokio::test]
async fn cookie_writes_require_csrf_header_and_matching_origin_but_bearer_does_not() {
    let f = Fixture::new();
    let cookie = f.pair().await;
    let path = "/v1/suggestions/missing/hide";
    for headers in [
        vec![("cookie", cookie.as_str())],
        vec![
            ("cookie", &cookie),
            ("x-assistant-request", "1"),
            ("origin", "http://evil.example"),
        ],
    ] {
        let response = f.request("POST", path, Value::Null, &headers).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert_eq!(body(response).await, json!({"error":"forbidden"}));
    }
    assert_eq!(
        f.request(
            "POST",
            path,
            Value::Null,
            &[
                ("cookie", &cookie),
                ("x-assistant-request", "1"),
                ("origin", "https://assistant.test:8711")
            ]
        )
        .await
        .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        f.request(
            "POST",
            path,
            Value::Null,
            &[("authorization", &format!("Bearer {TOKEN}"))]
        )
        .await
        .status(),
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn exchange_rejects_foreign_origin_and_used_code() {
    let f = Fixture::new();
    let code = json!({"code":f.code()});
    let path = "/v1/pair/exchange";
    let response = f
        .request(
            "POST",
            path,
            code.clone(),
            &[("origin", "http://evil.example")],
        )
        .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(body(response).await, json!({"error":"forbidden"}));
    assert_eq!(
        f.request("POST", path, code.clone(), &[]).await.status(),
        StatusCode::NO_CONTENT
    );
    let response = f.request("POST", path, code, &[]).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(body(response).await, json!({"error":"invalid_code"}));
}

#[tokio::test]
async fn logout_clears_and_revokes_cookie_but_bearer_is_noop() {
    let f = Fixture::new();
    let cookie = f.pair().await;
    let bearer = format!("Bearer {TOKEN}");
    let response = f
        .request(
            "POST",
            "/v1/logout",
            Value::Null,
            &[("authorization", &bearer), ("cookie", &cookie)],
        )
        .await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert!(!response.headers().contains_key(header::SET_COOKIE));
    let response = f
        .request(
            "POST",
            "/v1/logout",
            Value::Null,
            &[("cookie", &cookie), ("x-assistant-request", "1")],
        )
        .await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        response.headers()[header::SET_COOKIE],
        "assistant_session=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0"
    );
    assert_eq!(
        f.request("GET", "/v1/today", Value::Null, &[("cookie", &cookie)])
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
}

#[test]
fn late_receipt_emits_evidence_event_without_reopening_done_item() {
    let f = Fixture::new();
    let store = DomainStore::open(&f.dirs.work_db()).unwrap();
    assert_eq!(store.item("closed").unwrap().unwrap().status, "done");
    let seq = store.latest_sequence().unwrap();
    let id = seed::late_receipt(&f.dirs, "closed", f.now + 1).unwrap();
    assert_eq!(store.item("closed").unwrap().unwrap().status, "done");
    assert!(
        store
            .after(seq)
            .unwrap()
            .iter()
            .any(|event| event.kind == "evidence.created" && event.entity_id == id)
    );
}

#[tokio::test]
async fn decisions_read_includes_answered_decision() {
    let f = Fixture::new();
    DomainStore::open(&f.dirs.work_db())
        .unwrap()
        .answer_decision("pay-bill", "Review", "web", f.now)
        .unwrap();
    let response = f
        .request(
            "GET",
            "/v1/decisions",
            Value::Null,
            &[("authorization", &format!("Bearer {TOKEN}"))],
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(
        body(response).await["decisions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|decision| decision["id"] == "pay-bill" && decision["status"] == "answered")
    );
}

#[tokio::test]
async fn suggestions_read_includes_hidden_suggestion() {
    let f = Fixture::new();
    DomainStore::open(&f.dirs.work_db())
        .unwrap()
        .hide_suggestion("bike-offer", f.now)
        .unwrap();
    let response = f
        .request(
            "GET",
            "/v1/suggestions",
            Value::Null,
            &[("authorization", &format!("Bearer {TOKEN}"))],
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(
        body(response).await["suggestions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|suggestion| suggestion["id"] == "bike-offer" && suggestion["status"] == "hidden")
    );
}
