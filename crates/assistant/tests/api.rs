use assistant::{
    api::{ApiState, router},
    domain::*,
};
use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

const TOKEN: &str = "0123456789abcdef0123456789abcdef";

fn setup() -> (tempfile::TempDir, axum::Router) {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("work.db");
    let mut store = DomainStore::open(&db).unwrap();
    store
        .insert_persona(
            &Persona {
                id: "budget".into(),
                name: "Budget".into(),
                role: "Bills".into(),
                topic: "Budget".into(),
                may: vec![],
                asks_first: vec![],
            },
            1,
        )
        .unwrap();
    store
        .insert_item(
            &WorkItem {
                id: "bill".into(),
                title: "Bill".into(),
                kind: Some("bill".into()),
                status: "open".into(),
                persona_id: "budget".into(),
                next_actor: "owner".into(),
                waiting_for: "Payment".into(),
                why: "Due".into(),
                due_at: None,
                facts: json!({}),
                workflow_id: None,
                created_at: 1,
            },
            1,
        )
        .unwrap();
    store
        .insert_decision(
            &Decision {
                id: "d".into(),
                item_id: "bill".into(),
                persona_id: "budget".into(),
                kind: "question".into(),
                title: "Pay?".into(),
                context: "Bill".into(),
                evidence_refs: vec![],
                options: vec!["yes".into(), "no".into()],
                status: DecisionStatus::Pending,
                answer: None,
                answered_via: None,
                answered_at: None,
                withdrawn_reason: None,
                withdrawn_at: None,
                closed_at: None,
                created_at: 1,
            },
            1,
        )
        .unwrap();
    (dir, router(ApiState::new(db, TOKEN.into()).unwrap()))
}

fn request(method: &str, uri: &str, body: Value, auth: bool) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json");
    if auth {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {TOKEN}"));
    }
    builder.body(Body::from(body.to_string())).unwrap()
}

async fn json_body(response: axum::response::Response) -> Value {
    serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap()
}

#[tokio::test]
async fn authentication_queries_commands_and_restart() {
    let (dir, app) = setup();
    assert_eq!(
        app.clone()
            .oneshot(request("GET", "/v1/work", json!(null), false))
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let response = app
        .clone()
        .oneshot(request("GET", "/v1/work?status=all", json!(null), true))
        .await
        .unwrap();
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let work = json_body(response).await;
    assert_eq!(work["counts"], json!({"open":1,"done":0,"all":1}));
    let invalid = app
        .clone()
        .oneshot(request(
            "POST",
            "/v1/decisions/d/answer",
            json!({"answer":"maybe"}),
            true,
        ))
        .await
        .unwrap();
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
    let answer = app
        .clone()
        .oneshot(request(
            "POST",
            "/v1/decisions/d/answer",
            json!({"answer":"yes"}),
            true,
        ))
        .await
        .unwrap();
    assert_eq!(json_body(answer).await["answered_via"], "web");
    let stale = app
        .clone()
        .oneshot(request(
            "POST",
            "/v1/decisions/d/answer",
            json!({"answer":"no"}),
            true,
        ))
        .await
        .unwrap();
    assert_eq!(stale.status(), StatusCode::CONFLICT);
    let paid = app
        .clone()
        .oneshot(request(
            "POST",
            "/v1/work/bill/complete",
            json!({"status":"paid"}),
            true,
        ))
        .await
        .unwrap();
    let undo = json_body(paid).await["id"].as_str().unwrap().to_owned();
    let reopened = router(ApiState::new(dir.path().join("work.db"), TOKEN.into()).unwrap());
    let work = json_body(
        reopened
            .clone()
            .oneshot(request("GET", "/v1/work?status=done", json!(null), true))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(work["counts"]["done"], 1);
    let response = reopened
        .oneshot(request(
            "POST",
            &format!("/v1/undo/{undo}"),
            json!(null),
            true,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn sse_resumes_after_last_event_id() {
    let (_dir, app) = setup();
    let request = Request::builder()
        .uri("/v1/events")
        .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
        .header("last-event-id", "2")
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let frame = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        response.into_body().frame(),
    )
    .await
    .unwrap()
    .unwrap()
    .unwrap();
    let text = String::from_utf8(frame.into_data().unwrap().to_vec()).unwrap();
    assert!(text.contains("id: 3"), "{text}");
    assert!(text.contains("event: decision.created"), "{text}");
    let invalid = Request::builder()
        .uri("/v1/events")
        .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
        .header("last-event-id", "oops")
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        app.oneshot(invalid).await.unwrap().status(),
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn stream_observes_external_store_changes_without_restarting() {
    let (dir, app) = setup();
    let request = Request::builder()
        .uri("/v1/events")
        .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
        .header("last-event-id", "3")
        .body(Body::empty())
        .unwrap();
    let response = app.oneshot(request).await.unwrap();
    let mut store = DomainStore::open(&dir.path().join("work.db")).unwrap();
    store.answer_decision("d", "yes", "telegram", 2).unwrap();
    let frame = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        response.into_body().frame(),
    )
    .await
    .unwrap()
    .unwrap()
    .unwrap();
    let text = String::from_utf8(frame.into_data().unwrap().to_vec()).unwrap();
    assert!(text.contains("id: 4"), "{text}");
    assert!(text.contains("event: decision.answered"), "{text}");
    assert!(text.contains("telegram"), "{text}");
}

#[tokio::test]
async fn read_endpoints_require_authentication_and_keep_missing_api_paths_out_of_assets() {
    let (_dir, app) = setup();
    for uri in [
        "/v1/today",
        "/v1/work/bill",
        "/v1/workflows",
        "/v1/team",
        "/v1/sources",
        "/v1/events",
    ] {
        let response = app
            .clone()
            .oneshot(request("GET", uri, json!(null), false))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{uri}");
    }
    for uri in [
        "/v1/today",
        "/v1/work/bill",
        "/v1/workflows",
        "/v1/team",
        "/v1/sources",
    ] {
        let response = app
            .clone()
            .oneshot(request("GET", uri, json!(null), true))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{uri}");
    }
    assert_eq!(
        app.oneshot(request("GET", "/v1/not-an-api", json!(null), true))
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn static_page_is_available_without_a_bearer() {
    let (_dir, app) = setup();
    let response = app
        .oneshot(request("GET", "/", json!(null), false))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "text/html; charset=utf-8"
    );
}

#[tokio::test]
async fn sse_replays_more_than_one_batch() {
    let (dir, app) = setup();
    let mut store = DomainStore::open(&dir.path().join("work.db")).unwrap();
    for index in 0..300 {
        store
            .add_activity(
                &Activity {
                    id: format!("activity-{index}"),
                    item_id: None,
                    persona_id: None,
                    description: "Check".into(),
                    routine: true,
                    at: index,
                },
                index,
            )
            .unwrap();
    }
    let request = Request::builder()
        .uri("/v1/events")
        .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
        .body(Body::empty())
        .unwrap();
    let mut body = app.oneshot(request).await.unwrap().into_body();
    for seq in 1..=303 {
        let frame = tokio::time::timeout(std::time::Duration::from_secs(3), body.frame())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let text = String::from_utf8(frame.into_data().unwrap().to_vec()).unwrap();
        assert!(text.contains(&format!("id: {seq}\n")), "{text}");
    }
}

#[tokio::test]
async fn recent_window_keeps_open_records_and_drops_old_closed_ones() {
    let (dir, app) = setup();
    let mut store = DomainStore::open(&dir.path().join("work.db")).unwrap();
    // Withdrawn in 1970: far outside any recent window, still in the full list.
    let old = store.withdraw_decision("d", "Moot", 2).unwrap();
    assert_eq!((old.withdrawn_at, old.closed_at), (Some(2), Some(2)));
    store
        .insert_suggestion(
            &Suggestion {
                id: "old-offer".into(),
                item_id: "bill".into(),
                title: "Offer".into(),
                context: String::new(),
                expires_at: 10,
                status: SuggestionStatus::Active,
                closed_at: None,
                created_at: 1,
            },
            1,
        )
        .unwrap();
    store.fire_due(20).unwrap();
    let list = |uri: &'static str| {
        let app = app.clone();
        async move {
            app.oneshot(request("GET", uri, json!(null), true))
                .await
                .unwrap()
        }
    };
    let all = json_body(list("/v1/decisions").await).await;
    assert_eq!(all["decisions"][0]["withdrawn_at"], 2);
    assert_eq!(all["decisions"][0]["closed_at"], 2);
    assert_eq!(json_body(list("/v1/decisions?window=all").await).await, all);
    let recent = json_body(list("/v1/decisions?window=recent").await).await;
    assert_eq!(recent["decisions"], json!([]));
    let all = json_body(list("/v1/suggestions").await).await;
    assert_eq!(all["suggestions"][0]["closed_at"], 10);
    let recent = json_body(list("/v1/suggestions?window=recent").await).await;
    assert_eq!(recent["suggestions"], json!([]));
    assert_eq!(
        list("/v1/decisions?window=week").await.status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        list("/v1/suggestions?window=week").await.status(),
        StatusCode::BAD_REQUEST
    );
}
