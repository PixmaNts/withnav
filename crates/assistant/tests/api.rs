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
async fn invoice_setup_requires_owner_and_exact_reviewed_capabilities() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("work.db");
    let app = router(ApiState::new(path.clone(), TOKEN.into()).unwrap());
    let preview_uri = "/v1/workflows/invoice-setup";
    assert_eq!(
        app.clone()
            .oneshot(request("GET", preview_uri, json!(null), false))
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let review = json_body(
        app.clone()
            .oneshot(request("GET", preview_uri, json!(null), true))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(review["payment_execution"], false);
    assert!(
        review["mail_scope"]
            .as_str()
            .unwrap()
            .contains("previously admitted")
    );
    let approval = json!({"proposal": review["proposal"], "version_permissions": review["version_permissions"], "standing_mandate": review["standing_mandate"]});
    assert_eq!(
        app.clone()
            .oneshot(request("POST", preview_uri, approval.clone(), false))
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let mut wrong = approval.clone();
    wrong["standing_mandate"] = json!([]);
    assert_eq!(
        app.clone()
            .oneshot(request("POST", preview_uri, wrong, true))
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert!(
        DomainStore::open(&path)
            .unwrap()
            .workflows()
            .unwrap()
            .is_empty()
    );
    let response = app
        .clone()
        .oneshot(request("POST", preview_uri, approval.clone(), true))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let result = json_body(response).await;
    assert_eq!(result["workflow"]["current_version"], 1);
    assert_eq!(
        app.clone()
            .oneshot(request("POST", preview_uri, approval, true))
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    let store = DomainStore::open(&path).unwrap();
    assert_eq!(store.workflows().unwrap().len(), 1);
    assert_eq!(
        store.workflow_versions("invoice-tracking").unwrap().len(),
        1
    );
    drop(store);
    struct Empty;
    impl assistant::workflow::ExtractionPort for Empty {
        fn extract(
            &self,
            _: &assistant::workflow::UntrustedMail,
        ) -> std::result::Result<
            assistant::workflow::Extraction,
            assistant::workflow::ExtractionError,
        > {
            Ok(assistant::workflow::Extraction::Unrelated)
        }
    }
    let mut runtime = assistant::workflow::InvoiceRuntime::open(
        &path,
        "invoice-tracking",
        assistant::workflow::SystemClock,
        Empty,
    )
    .unwrap();
    let mail = assistant::workflow::UntrustedMail {
        source: "fixture".into(),
        message_id: "m1".into(),
        received_at: 1,
        sender: String::new(),
        subject: String::new(),
        body: String::new(),
    };
    assert!(matches!(
        runtime.observe(&mail).unwrap().outcome,
        assistant::workflow::Outcome::Ignored
    ));
}

#[tokio::test]
async fn telegram_projection_is_authenticated_read_only_and_uses_recorded_topic() {
    use assistant::gateway::telegram::{TelegramConfig, TelegramGateway};
    use std::collections::BTreeMap;

    let (dir, _) = setup();
    let path = dir.path().join("work.db");
    let config = TelegramConfig {
        owner_id: 1,
        group_id: -2,
        topics: BTreeMap::from([(99, "budget".into())]),
    };
    // The worker creates the actual production schema; no bot or network is started.
    drop(TelegramGateway::open(&path, config.clone(), None).unwrap());
    let mut store = DomainStore::open(&path).unwrap();
    store
        .insert_reminder(
            &Reminder {
                id: "r".into(),
                item_id: "bill".into(),
                due_at: 1,
                status: ReminderStatus::Pending,
                message: "PRIVATE REMINDER".into(),
                fired_at: None,
            },
            1,
        )
        .unwrap();
    store.answer_decision("d", "yes", "web", 123).unwrap();
    drop(store);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("UPDATE telegram_state SET status='rate_limited',last_poll=100,gap_at=150,retry_at=200;
        INSERT INTO telegram_outbox(key,owner,chat,topic,text,decision,state) VALUES('secret-key',1,-2,42,'PRIVATE MESSAGE','d','sending');
        INSERT INTO telegram_outbox(key,owner,chat,topic,text,state) VALUES('failed-key',1,-2,43,'SECRET','failed'),('ambiguous-key',1,-2,44,'SECRET','ambiguous'),('retired-key',1,-2,45,'SECRET','done');
        INSERT INTO telegram_outbox(key,owner,chat,topic,text,state,message) VALUES('notification:digest:routine:day',1,-2,1,'SECRET','done',50),('notification:reminder:r',1,-2,42,'SECRET','done',51);
        INSERT INTO telegram_repairs(key,kind,chat,topic,persona) VALUES('repair-a','dead_topic',-2,43,NULL),('repair-b','dead_topic',-3,55,NULL),('repair-c','unmapped_persona',-2,NULL,'other');
        INSERT INTO telegram_repair_deliveries VALUES('repair-a','failed-key');
        INSERT INTO telegram_outbox(key,owner,chat,topic,text,state) VALUES('other-owner',2,-2,88,'FOREIGN','failed'),('other-group',1,-3,89,'FOREIGN','ambiguous');
        INSERT INTO telegram_repair_deliveries VALUES('repair-b','other-group');").unwrap();
    for i in 0..105 {
        db.execute("INSERT INTO telegram_outbox(key,owner,chat,topic,text,state) VALUES(?1,2,-2,88,'FOREIGN','failed')", [format!("other-{i}")]).unwrap();
    }
    drop(db);
    let app = router(
        ApiState::new(path.clone(), TOKEN.into())
            .unwrap()
            .with_telegram(Some(config.clone()), true),
    );
    assert_eq!(
        app.clone()
            .oneshot(request("GET", "/v1/channels/telegram", json!(null), false))
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let response = app
        .oneshot(request("GET", "/v1/channels/telegram", json!(null), true))
        .await
        .unwrap();
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let result = json_body(response).await;
    assert_eq!(result["health"]["last_poll_at"], 100);
    assert_eq!(result["health"]["gap_at"], 150);
    assert_eq!(result["health"]["retry_at"], 200);
    assert_eq!(result["health"]["failed_deliveries"], 1);
    assert_eq!(result["health"]["ambiguous_sends"], 1);
    assert_eq!(
        result["health"]["repair_needed"].as_array().unwrap().len(),
        1
    );
    assert_eq!(result["health"]["repair_needed"][0]["topic_id"], 43);
    assert_eq!(result["health"]["unattributed_repairs_omitted"], true);
    assert_eq!(
        result["routes"][0],
        json!({"topic_id":1,"persona_id":"coordinator"})
    );
    assert_eq!(result["routes"][1]["topic_id"], 99);
    let history = result["history"].as_array().unwrap();
    assert_eq!(history.len(), 6);
    assert_eq!(history[0]["persona_id"], "budget");
    assert_eq!(history[0]["done_outcome"], "sent");
    assert_eq!(history[1]["persona_id"], "coordinator");
    assert_eq!(history[1]["topic_id"], 1);
    assert_eq!(history[2]["done_outcome"], "retired");
    assert_eq!(history[5]["topic_id"], 42);
    assert_eq!(history[5]["decision_status"], "answered");
    assert_eq!(history[5]["answered_via"], "web");
    assert!(history[5]["recorded_at"].is_null());
    assert!(history[3]["persona_id"].is_null());
    assert!(!result.to_string().contains("PRIVATE MESSAGE"));
    assert!(!result.to_string().contains("secret-key"));
    assert!(!result.to_string().contains("chat_id"));
    assert!(!result.to_string().contains("FOREIGN"));
    let db = rusqlite::Connection::open(&path).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT state FROM telegram_outbox WHERE decision='d'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "sending"
    );
    for i in 0..105 {
        db.execute(
            "INSERT INTO telegram_outbox(key,owner,chat,topic,text,state) VALUES(?1,1,-2,?2,'SECRET','queued')",
            rusqlite::params![format!("delivery-{i}"), i],
        )
        .unwrap();
    }
    drop(db);
    let app = router(
        ApiState::new(path, TOKEN.into())
            .unwrap()
            .with_telegram(Some(config), true),
    );
    let bounded = json_body(
        app.oneshot(request("GET", "/v1/channels/telegram", json!(null), true))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(bounded["history"].as_array().unwrap().len(), 100);
}

#[tokio::test]
async fn telegram_disabled_and_database_failure_are_distinct() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("missing.db");
    let app = router(ApiState::new(path.clone(), TOKEN.into()).unwrap());
    let result = json_body(
        app.oneshot(request("GET", "/v1/channels/telegram", json!(null), true))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(result["health"]["status"], "disabled");
    assert!(!path.exists());
    std::fs::write(&path, b"not sqlite").unwrap();
    let app = router(ApiState::new(path, TOKEN.into()).unwrap());
    assert_eq!(
        app.oneshot(request("GET", "/v1/channels/telegram", json!(null), true))
            .await
            .unwrap()
            .status(),
        StatusCode::INTERNAL_SERVER_ERROR
    );
}

#[tokio::test]
async fn telegram_health_recomputes_unmapped_and_changed_routes_from_current_records() {
    use assistant::gateway::telegram::{TelegramConfig, TelegramGateway};
    use std::collections::BTreeMap;

    let (dir, _) = setup();
    let path = dir.path().join("work.db");
    let mut config = TelegramConfig {
        owner_id: 1,
        group_id: -2,
        topics: BTreeMap::new(),
    };
    drop(TelegramGateway::open(&path, config.clone(), None).unwrap());
    let mut store = DomainStore::open(&path).unwrap();
    store
        .insert_reminder(
            &Reminder {
                id: "r".into(),
                item_id: "bill".into(),
                due_at: 1,
                status: ReminderStatus::Pending,
                message: "private reminder".into(),
                fired_at: None,
            },
            1,
        )
        .unwrap();
    store.fire_due(2).unwrap();
    drop(store);
    let read = |config: TelegramConfig| {
        router(
            ApiState::new(path.clone(), TOKEN.into())
                .unwrap()
                .with_telegram(Some(config), true),
        )
    };
    let initial = json_body(
        read(config.clone())
            .oneshot(request("GET", "/v1/channels/telegram", json!(null), true))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(
        initial["health"]["repair_needed"],
        json!([{"kind":"unmapped_persona","topic_id":null,"persona_id":"budget"}])
    );
    assert!(initial["history"].as_array().unwrap().is_empty());
    assert!(!initial.to_string().contains("private reminder"));

    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("INSERT INTO telegram_outbox(key,owner,chat,topic,text,state) VALUES('notification:reminder:r',1,-2,42,'private','queued');
        INSERT INTO telegram_outbox(key,owner,chat,topic,text,decision,state) VALUES('decision:d',2,-2,43,'private','d','queued');
        INSERT INTO telegram_repairs(key,kind,chat,topic,persona) VALUES('old-unmapped','unmapped_persona',-2,NULL,'foreign');").unwrap();
    drop(db);
    config.topics.insert(99, "budget".into());
    let remapped = json_body(
        read(config.clone())
            .oneshot(request("GET", "/v1/channels/telegram", json!(null), true))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(
        remapped["health"]["repair_needed"],
        json!([{"kind":"route_changed","topic_id":42,"persona_id":"budget"}])
    );
    assert_eq!(remapped["history"][0]["topic_id"], 42);
    assert_eq!(remapped["health"]["unattributed_repairs_omitted"], true);
    assert!(!remapped.to_string().contains("foreign"));
    assert!(!remapped.to_string().contains("chat_id"));

    let mut other = config.clone();
    other.group_id = -3;
    let other_group = json_body(
        read(other)
            .oneshot(request("GET", "/v1/channels/telegram", json!(null), true))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(other_group["health"]["repair_needed"], json!([]));
    let mut other = config.clone();
    other.owner_id = 2;
    let other_owner = json_body(
        read(other)
            .oneshot(request("GET", "/v1/channels/telegram", json!(null), true))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(
        other_owner["health"]["repair_needed"],
        json!([{"kind":"route_changed","topic_id":43,"persona_id":"budget"}])
    );

    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute(
        "UPDATE telegram_outbox SET message=12 WHERE key='notification:reminder:r'",
        [],
    )
    .unwrap();
    drop(db);
    let sent = json_body(
        read(config.clone())
            .oneshot(request("GET", "/v1/channels/telegram", json!(null), true))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(sent["health"]["repair_needed"], json!([]));
    let mut store = DomainStore::open(&path).unwrap();
    store.answer_decision("d", "yes", "web", 3).unwrap();
    drop(store);
    let mut unmapped = config.clone();
    unmapped.topics.clear();
    let reminder_only = json_body(
        read(unmapped)
            .oneshot(request("GET", "/v1/channels/telegram", json!(null), true))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(
        reminder_only["health"]["repair_needed"],
        json!([{"kind":"unmapped_persona","topic_id":null,"persona_id":"budget"}])
    );
    let mut store = DomainStore::open(&path).unwrap();
    store.complete_item("bill", "paid", 4).unwrap();
    drop(store);
    config.topics.clear();
    let closed = json_body(
        read(config)
            .oneshot(request("GET", "/v1/channels/telegram", json!(null), true))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(closed["health"]["repair_needed"], json!([]));
}

#[tokio::test]
async fn telegram_current_reminder_health_works_before_worker_schema_exists() {
    use assistant::gateway::telegram::TelegramConfig;
    let (dir, _) = setup();
    let path = dir.path().join("work.db");
    let mut store = DomainStore::open(&path).unwrap();
    store.answer_decision("d", "yes", "web", 1).unwrap();
    store
        .insert_reminder(
            &Reminder {
                id: "r".into(),
                item_id: "bill".into(),
                due_at: 1,
                status: ReminderStatus::Pending,
                message: "private".into(),
                fired_at: None,
            },
            1,
        )
        .unwrap();
    store.fire_due(2).unwrap();
    drop(store);
    let config = TelegramConfig {
        owner_id: 1,
        group_id: -2,
        topics: Default::default(),
    };
    let app = router(
        ApiState::new(path, TOKEN.into())
            .unwrap()
            .with_telegram(Some(config), true),
    );
    let result = json_body(
        app.oneshot(request("GET", "/v1/channels/telegram", json!(null), true))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(
        result["health"]["repair_needed"],
        json!([{"kind":"unmapped_persona","topic_id":null,"persona_id":"budget"}])
    );
    assert!(result["health"]["failed_deliveries"].is_null());
}

#[test]
fn invalid_bearer_never_opens_telegram_worker() {
    use assistant::gateway::telegram::{TelegramConfig, TelegramGateway};
    let home = tempfile::tempdir().unwrap();
    let data = home.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let config_dir = home.path().join("config");
    std::fs::create_dir_all(&config_dir).unwrap();
    std::fs::write(
        config_dir.join("assistant.json"),
        json!({
            "mailbox": {"name":"fixture", "dir":home.path().join("mail")},
            "digest": {"at":"07:30", "time_zone":"UTC"},
            "telegram": {"owner_id":1, "group_id":-2, "topics":{}}
        })
        .to_string(),
    )
    .unwrap();
    let config = TelegramConfig {
        owner_id: 1,
        group_id: -2,
        topics: Default::default(),
    };
    let path = data.join("work.db");
    drop(TelegramGateway::open(&path, config, None).unwrap());
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute("INSERT INTO telegram_outbox(key,owner,chat,topic,text,state) VALUES('test',1,-2,1,'private','sending')", []).unwrap();
    drop(db);
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_assistant"))
        .arg("--home")
        .arg(home.path())
        .arg("legacy-serve")
        .env("ASSISTANT_TOKEN", "short")
        .env("ASSISTANT_TELEGRAM_BOT_TOKEN", "123:local-test-token")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("ASSISTANT_TOKEN"));
    let db = rusqlite::Connection::open(path).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT state FROM telegram_outbox WHERE key='test'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "sending"
    );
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
