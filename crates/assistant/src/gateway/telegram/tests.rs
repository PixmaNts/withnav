use super::*;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path},
};

fn config() -> TelegramConfig {
    TelegramConfig {
        owner_id: 7,
        group_id: -1001,
        topics: [(9, "budget".into())].into(),
    }
}

fn now(s: i64) -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp(s).unwrap()
}

fn open(db: &Path, server: &MockServer) -> TelegramGateway {
    TelegramGateway::open_at(db, config(), Some("123:fake"), &server.uri()).unwrap()
}

fn message(owner: i64, chat: i64, topic: Option<i64>) -> Value {
    let mut msg = json!({"from":{"id":owner,"is_bot":false},"chat":{"id":chat,"type":"supergroup"},
        "message_id":17,"date":1,"text":"check this"});
    if let Some(topic) = topic {
        msg["message_thread_id"] = json!(topic);
    }
    msg
}

async fn reply(server: &MockServer, endpoint: &str, result: Value) {
    Mock::given(method("POST"))
        .and(path(format!("/bot123:fake/{endpoint}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok":true,"result":result})))
        .mount(server)
        .await;
}

#[tokio::test]
async fn routes_only_owner_group_and_known_topics_and_restores_offset() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("work.db");
    let server = MockServer::start().await;
    reply(
        &server,
        "getUpdates",
        json!([
            {"update_id":4,"message":message(7,-1001,Some(9))},
            {"update_id":1,"message":message(7,-1001,None)},
            {"update_id":2,"message":message(8,-1001,None)},
            {"update_id":3,"message":message(7,-1002,None)},
            {"update_id":5,"message":message(7,-1001,Some(99))},
            {"update_id":6,"message":message(7,-1001,Some(1))}
        ]),
    )
    .await;
    let mut gateway = open(&db, &server);
    gateway.step(now(1000), 0).await.unwrap();
    let inbox = gateway.instructions(10).unwrap();
    assert_eq!(
        inbox
            .iter()
            .map(|(_, i)| (i.update_id, i.persona_id.as_str()))
            .collect::<Vec<_>>(),
        [(1, "coordinator"), (4, "budget"), (6, "coordinator")]
    );
    gateway.acknowledge_instruction(inbox[0].0).unwrap();
    drop(gateway);
    let mut gateway = open(&db, &server);
    gateway.step(now(1001 + DAY), 0).await.unwrap();
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests[1].body_json::<Value>().unwrap()["offset"], 7);
    assert_eq!(gateway.instructions(10).unwrap().len(), 2);
    assert_eq!(gateway.health().unwrap().gap_at, Some(1001 + DAY));
}

#[tokio::test]
async fn malformed_known_updates_are_durably_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("work.db");
    let server = MockServer::start().await;
    let valid = message(7, -1001, None);
    let mut no_date = valid.clone();
    no_date.as_object_mut().unwrap().remove("date");
    let mut null_topic = valid.clone();
    null_topic["message_thread_id"] = Value::Null;
    let mut zero_id = valid.clone();
    zero_id["message_id"] = json!(0);
    reply(
        &server,
        "getUpdates",
        json!([
            {"update_id":1,"message":valid,"callback_query":{"id":false}},
            {"update_id":2,"message":no_date},
            {"update_id":3,"message":null_topic},
            {"update_id":4,"message":zero_id}
        ]),
    )
    .await;
    let mut gateway = open(&db, &server);
    gateway.step(now(1000), 0).await.unwrap();
    assert!(gateway.instructions(10).unwrap().is_empty());
    let count: i64 = gateway
        .db
        .query_row(
            "SELECT count(*) FROM telegram_inbox WHERE outcome='rejected'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 4);
    gateway.step(now(1001), 0).await.unwrap();
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests[1].body_json::<Value>().unwrap()["offset"], 5);
}

#[tokio::test]
async fn honors_429_and_does_not_retry_an_ambiguous_send_after_restart() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("work.db");
    let server = MockServer::start().await;
    let mut gateway = open(&db, &server);
    Mock::given(path("/bot123:fake/sendMessage"))
        .respond_with(
            ResponseTemplate::new(429)
                .set_body_json(json!({"ok":false,"parameters":{"retry_after":16}})),
        )
        .mount(&server)
        .await;
    gateway
        .enqueue_notification("digest", "coordinator", "Summary")
        .unwrap();
    gateway.step(now(1000), 0).await.unwrap();
    gateway.step(now(1015), 0).await.unwrap();
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
    assert_eq!(gateway.health().unwrap().status, "rate_limited");
    server.reset().await;
    Mock::given(path("/bot123:fake/sendMessage"))
        .respond_with(ResponseTemplate::new(500))
        .expect(1)
        .mount(&server)
        .await;
    reply(&server, "getUpdates", json!([])).await;
    gateway.step(now(1016), 0).await.unwrap();
    assert_eq!(gateway.health().unwrap().ambiguous_sends, 1);
    drop(gateway);
    let mut gateway = open(&db, &server);
    gateway.step(now(1100), 0).await.unwrap();
    assert_eq!(gateway.health().unwrap().ambiguous_sends, 1);
    server.verify().await;
}

#[tokio::test]
async fn disabled_and_single_worker() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("work.db");
    let mut gateway = TelegramGateway::open(&db, TelegramConfig::default(), None).unwrap();
    gateway.step(now(1000), 25).await.unwrap();
    assert_eq!(gateway.health().unwrap().status, "disabled");
    assert!(
        !gateway
            .enqueue_notification("digest", "coordinator", "summary")
            .unwrap()
    );
    assert!(TelegramGateway::open(&db, TelegramConfig::default(), None).is_err());
    assert_eq!(TelegramHealth::read(&db, false).unwrap().status, "disabled");
}

#[tokio::test]
async fn discovery_never_acknowledges_updates_or_prints_message_text() {
    let server = MockServer::start().await;
    reply(&server, "getMe", json!({"id":123,"username":"fixture_bot"})).await;
    reply(
        &server,
        "getUpdates",
        json!([{"update_id":55,"message":message(7,-1001,Some(9))}]),
    )
    .await;
    let result = whoami_at("123:fake", &server.uri()).await.unwrap();
    assert_eq!(
        result,
        json!({"bot_id":123,"bot_username":"fixture_bot","observed":[{"user_id":7,"chat_id":-1001,"topic_id":9}]})
    );
    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        requests[1].body_json::<Value>().unwrap(),
        json!({"timeout":0})
    );
}

#[tokio::test]
async fn reconciliation_recovers_todays_digest_once_in_general() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("work.db");
    let server = MockServer::start().await;
    reply(&server, "sendMessage", json!({"message_id":17})).await;
    reply(&server, "getUpdates", json!([])).await;
    let mut store = crate::store::WorkStore::open(&db).unwrap();
    store
        .compose_digest("daily", "2026-12-01", now(1000), |_, _| "Old digest".into())
        .unwrap();
    store
        .compose_digest("daily", "2026-12-02", now(1000), |_, _| {
            "Today's digest".into()
        })
        .unwrap();
    for secs in [1000, 1001] {
        let mut gateway = open(&db, &server);
        gateway.reconcile(Some(("daily", "2026-12-02"))).unwrap();
        gateway.step(now(secs), 0).await.unwrap();
    }
    let requests = server.received_requests().await.unwrap();
    let sent: Vec<_> = requests
        .iter()
        .filter(|r| r.url.path().ends_with("/sendMessage"))
        .collect();
    assert_eq!(sent.len(), 1);
    assert!(
        sent[0]
            .body_json::<Value>()
            .unwrap()
            .get("message_thread_id")
            .is_none()
    );
    assert_eq!(
        sent[0].body_json::<Value>().unwrap()["text"],
        "Today's digest"
    );
}

#[tokio::test]
async fn reconciliation_recovers_fired_reminder_after_restart_once_in_owner_topic() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("work.db");
    let mut domain = DomainStore::open(&db).unwrap();
    domain.insert_persona(&serde_json::from_value(json!({"id":"budget","name":"Budget","role":"budget","topic":"Budget","may":[],"asks_first":[]})).unwrap(), 1).unwrap();
    domain.insert_item(&serde_json::from_value(json!({"id":"bill","title":"Invoice","status":"open","persona_id":"budget","next_actor":"owner","waiting_for":"Payment","why":"Invoice","facts":{},"created_at":1})).unwrap(), 1).unwrap();
    domain.insert_reminder(&serde_json::from_value(json!({"id":"reminder","item_id":"bill","due_at":1000000,"status":"pending","message":"Invoice due","fired_at":null})).unwrap(), 1).unwrap();
    assert_eq!(domain.fire_due(1001000).unwrap().len(), 1);
    drop(domain); // The process stopped after claiming and before enqueuing.

    let server = MockServer::start().await;
    reply(&server, "sendMessage", json!({"message_id":17})).await;
    reply(&server, "getUpdates", json!([])).await;
    for secs in [1001, 1002] {
        let mut gateway = open(&db, &server);
        gateway.reconcile(None).unwrap();
        gateway.step(now(secs), 0).await.unwrap();
    }
    let requests = server.received_requests().await.unwrap();
    let sends: Vec<_> = requests
        .iter()
        .filter(|r| r.url.path().ends_with("/sendMessage"))
        .collect();
    assert_eq!(sends.len(), 1);
    let body = sends[0].body_json::<Value>().unwrap();
    assert_eq!(body["message_thread_id"], 9);
    assert!(body["text"].as_str().unwrap().contains("Invoice due"));
    assert!(body["text"].as_str().unwrap().contains("Late reminder"));
}

#[tokio::test]
async fn queued_reminder_is_not_sent_after_item_is_completed() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("work.db");
    let mut domain = DomainStore::open(&db).unwrap();
    domain.insert_persona(&serde_json::from_value(json!({"id":"budget","name":"Budget","role":"budget","topic":"Budget","may":[],"asks_first":[]})).unwrap(), 1).unwrap();
    domain.insert_item(&serde_json::from_value(json!({"id":"bill","title":"Invoice","status":"open","persona_id":"budget","next_actor":"owner","waiting_for":"Payment","why":"Invoice","facts":{},"created_at":1})).unwrap(), 1).unwrap();
    domain.insert_reminder(&serde_json::from_value(json!({"id":"reminder","item_id":"bill","due_at":1000000,"status":"pending","message":"Invoice due","fired_at":null})).unwrap(), 1).unwrap();
    domain.fire_due(1000000).unwrap();
    let server = MockServer::start().await;
    reply(&server, "getUpdates", json!([])).await;
    let mut gateway = open(&db, &server);
    gateway.reconcile(None).unwrap();
    domain.complete_item("bill", "paid", 1000001).unwrap();
    gateway.step(now(1001), 0).await.unwrap();
    assert!(
        !server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .any(|r| r.url.path().ends_with("/sendMessage"))
    );
}

#[tokio::test]
async fn owner_paid_text_is_queued_and_does_not_complete_bill_or_cancel_reminder() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("work.db");
    let mut domain = DomainStore::open(&db).unwrap();
    domain.insert_persona(&serde_json::from_value(json!({"id":"budget","name":"Budget","role":"budget","topic":"Budget","may":[],"asks_first":[]})).unwrap(), 1).unwrap();
    domain.insert_item(&serde_json::from_value(json!({"id":"bill","title":"Invoice","status":"open","persona_id":"budget","next_actor":"owner","waiting_for":"Payment","why":"Invoice","facts":{},"created_at":1})).unwrap(), 1).unwrap();
    domain.insert_reminder(&serde_json::from_value(json!({"id":"reminder","item_id":"bill","due_at":1001000,"status":"pending","message":"Invoice due","fired_at":null})).unwrap(), 1).unwrap();

    let server = MockServer::start().await;
    let mut paid = message(7, -1001, Some(9));
    paid["text"] = json!("paid");
    reply(
        &server,
        "getUpdates",
        json!([{"update_id":1,"message":paid}]),
    )
    .await;
    reply(&server, "sendMessage", json!({"message_id":17})).await;
    let mut gateway = open(&db, &server);
    gateway.step(now(1000), 0).await.unwrap();
    assert_eq!(gateway.instructions(10).unwrap()[0].1.text, "paid");
    assert_eq!(domain.item("bill").unwrap().unwrap().status, "open");
    assert_eq!(domain.fire_due(1001000).unwrap().len(), 1);
    gateway.reconcile(None).unwrap();
    gateway.step(now(1001), 0).await.unwrap();
    let sends = server.received_requests().await.unwrap();
    let send = sends
        .iter()
        .find(|r| r.url.path().ends_with("/sendMessage"))
        .unwrap()
        .body_json::<Value>()
        .unwrap();
    assert_eq!(send["message_thread_id"], 9);
    assert!(send["text"].as_str().unwrap().contains("Invoice due"));
    drop(gateway);
    let gateway = open(&db, &server);
    assert_eq!(gateway.instructions(10).unwrap().len(), 1);
    assert_eq!(domain.item("bill").unwrap().unwrap().status, "open");
}

#[tokio::test]
async fn missing_reminder_topic_is_visible_until_mapping_is_repaired() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("work.db");
    let mut domain = DomainStore::open(&db).unwrap();
    domain.insert_persona(&serde_json::from_value(json!({"id":"budget","name":"Budget","role":"budget","topic":"Budget","may":[],"asks_first":[]})).unwrap(), 1).unwrap();
    domain.insert_item(&serde_json::from_value(json!({"id":"bill","title":"Invoice","status":"open","persona_id":"budget","next_actor":"owner","waiting_for":"Payment","why":"Invoice","facts":{},"created_at":1})).unwrap(), 1).unwrap();
    domain.insert_reminder(&serde_json::from_value(json!({"id":"reminder","item_id":"bill","due_at":1000000,"status":"pending","message":"Invoice due","fired_at":null})).unwrap(), 1).unwrap();
    domain.fire_due(1000000).unwrap();
    let server = MockServer::start().await;
    let mut unmapped = config();
    unmapped.topics.clear();
    let mut gateway =
        TelegramGateway::open_at(&db, unmapped, Some("123:fake"), &server.uri()).unwrap();
    gateway.reconcile(None).unwrap();
    let health = TelegramHealth::read(&db, true).unwrap();
    assert_eq!(health.repair_needed.len(), 1);
    assert_eq!(health.repair_needed[0].kind, "unmapped_persona");
    assert_eq!(
        health.repair_needed[0].persona_id.as_deref(),
        Some("budget")
    );
    drop(gateway);
    let mut gateway = open(&db, &server);
    gateway.reconcile(None).unwrap();
    assert!(gateway.health().unwrap().repair_needed.is_empty());
    assert_eq!(
        gateway
            .db
            .query_row(
                "SELECT count(*) FROM telegram_outbox WHERE topic=9",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
}

#[tokio::test]
async fn remapped_pending_reminder_is_visible_and_never_rerouted_silently() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("work.db");
    let mut domain = DomainStore::open(&db).unwrap();
    domain.insert_persona(&serde_json::from_value(json!({"id":"budget","name":"Budget","role":"budget","topic":"Budget","may":[],"asks_first":[]})).unwrap(),1).unwrap();
    domain.insert_item(&serde_json::from_value(json!({"id":"bill","title":"Invoice","status":"open","persona_id":"budget","next_actor":"owner","waiting_for":"Payment","why":"Invoice","facts":{},"created_at":1})).unwrap(),1).unwrap();
    domain.insert_reminder(&serde_json::from_value(json!({"id":"reminder","item_id":"bill","due_at":1000000,"status":"pending","message":"Invoice due","fired_at":null})).unwrap(),1).unwrap();
    domain.fire_due(1000000).unwrap();
    let server = MockServer::start().await;
    reply(&server, "getUpdates", json!([])).await;
    let mut gateway = open(&db, &server);
    gateway.reconcile(None).unwrap();
    drop(gateway);
    let mut changed = config();
    changed.topics = [(10, "budget".into())].into();
    let mut gateway =
        TelegramGateway::open_at(&db, changed, Some("123:fake"), &server.uri()).unwrap();
    gateway.reconcile(None).unwrap();
    let health = gateway.health().unwrap();
    assert_eq!(health.repair_needed.len(), 1);
    assert_eq!(health.repair_needed[0].kind, "route_changed");
    assert_eq!(health.repair_needed[0].topic_id, Some(9));
    gateway.step(now(1001), 0).await.unwrap();
    assert!(
        !server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .any(|r| r.url.path().ends_with("/sendMessage"))
    );
}

#[tokio::test]
async fn rejected_topic_and_dead_chat_are_distinct_repairs_without_general_fallback() {
    for (description, expected) in [
        ("Bad Request: message thread not found", "dead_topic"),
        (
            "Forbidden: bot was kicked from the supergroup chat",
            "dead_chat",
        ),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join("work.db");
        let server = MockServer::start().await;
        Mock::given(path("/bot123:fake/sendMessage"))
            .respond_with(
                ResponseTemplate::new(400)
                    .set_body_json(json!({"ok":false,"error_code":400,"description":description})),
            )
            .expect(1)
            .mount(&server)
            .await;
        reply(&server, "getUpdates", json!([])).await;
        let mut gateway = open(&db, &server);
        gateway
            .enqueue_notification("bill", "budget", "Invoice")
            .unwrap();
        gateway.step(now(1000), 0).await.unwrap();
        let health = gateway.health().unwrap();
        assert_eq!(health.failed_deliveries, 1);
        assert_eq!(health.repair_needed.len(), 1);
        assert_eq!(health.repair_needed[0].kind, expected);
        assert_eq!(
            health.repair_needed[0].topic_id,
            (expected == "dead_topic").then_some(9)
        );
        assert_eq!(
            server
                .received_requests()
                .await
                .unwrap()
                .iter()
                .filter(|r| r.url.path().ends_with("/sendMessage"))
                .count(),
            1
        );
    }
}

#[tokio::test]
async fn explicitly_repaired_topic_retries_only_definite_rejections() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("work.db");
    let server = MockServer::start().await;
    Mock::given(path("/bot123:fake/sendMessage"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({"ok":false,"error_code":400,"description":"Bad Request: message thread not found"})))
        .mount(&server).await;
    reply(&server, "getUpdates", json!([])).await;
    let mut gateway = open(&db, &server);
    gateway
        .enqueue_notification("bill", "budget", "Invoice")
        .unwrap();
    gateway.step(now(1000), 0).await.unwrap();
    gateway.db.execute("INSERT INTO telegram_outbox(key,owner,chat,topic,text,state) VALUES('ambiguous',7,-1001,9,'already uncertain','ambiguous')", []).unwrap();
    drop(gateway);
    server.reset().await;
    reply(&server, "sendMessage", json!({"message_id":17})).await;
    reply(&server, "getUpdates", json!([])).await;
    let mut gateway = open(&db, &server);
    assert_eq!(gateway.retry_repaired_target(-1001, Some(9)).unwrap(), 1);
    assert!(gateway.health().unwrap().repair_needed.is_empty());
    gateway.step(now(1001), 0).await.unwrap();
    assert_eq!(gateway.health().unwrap().ambiguous_sends, 1);
    assert_eq!(
        server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|r| r.url.path().ends_with("/sendMessage"))
            .count(),
        1
    );
}

#[tokio::test]
async fn long_decision_says_details_were_shortened_on_send_and_edit() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("work.db");
    let mut domain = DomainStore::open(&db).unwrap();
    domain.insert_persona(&serde_json::from_value(json!({"id":"budget","name":"Budget","role":"budget","topic":"Budget","may":[],"asks_first":[]})).unwrap(), 1).unwrap();
    domain.insert_item(&serde_json::from_value(json!({"id":"bill","title":"Invoice","status":"open","persona_id":"budget","next_actor":"owner","waiting_for":"Decision","why":"Invoice","facts":{},"created_at":1})).unwrap(), 1).unwrap();
    let decision: Decision = serde_json::from_value(json!({"id":"long","item_id":"bill","persona_id":"budget","kind":"choice","title":"Invoice?","context":"😀".repeat(3000),"options":["Yes","No"],"status":"pending","created_at":1})).unwrap();
    domain.insert_decision(&decision, 1).unwrap();
    let server = MockServer::start().await;
    reply(&server, "getUpdates", json!([])).await;
    reply(&server, "sendMessage", json!({"message_id":17})).await;
    reply(&server, "editMessageText", json!(true)).await;
    let mut gateway = open(&db, &server);
    gateway.enqueue_decision(&decision).unwrap();
    gateway.step(now(1000), 0).await.unwrap();
    domain
        .answer_decision("long", "Yes", "web", 1000001)
        .unwrap();
    gateway.step(now(1001), 0).await.unwrap();
    let requests = server.received_requests().await.unwrap();
    for request in requests.iter().filter(|r| {
        r.url.path().ends_with("/sendMessage") || r.url.path().ends_with("/editMessageText")
    }) {
        let body = request.body_json::<Value>().unwrap();
        let text = body["text"].as_str().unwrap();
        assert!(text.contains("Shortened; full details in the web app."));
        assert!(text.encode_utf16().count() <= 4096);
    }
}

#[tokio::test]
async fn canonical_web_answer_wins_and_removes_buttons() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("work.db");
    let mut domain = DomainStore::open(&db).unwrap();
    domain.insert_persona(&serde_json::from_value(json!({"id":"budget","name":"Budget","role":"budget","topic":"Budget","may":[],"asks_first":[]})).unwrap(),1).unwrap();
    domain.insert_item(&serde_json::from_value(json!({"id":"item","title":"Invoice","status":"open","persona_id":"budget","next_actor":"owner","waiting_for":"Decision","why":"Invoice","facts":{},"created_at":1})).unwrap(),1).unwrap();
    let decision: Decision = serde_json::from_value(json!({"id":"d","item_id":"item","persona_id":"budget","kind":"choice","title":"Which invoice?","context":"Choose one","options":["Left","Right"],"status":"pending","created_at":1})).unwrap();
    domain.insert_decision(&decision, 1).unwrap();
    let server = MockServer::start().await;
    reply(&server, "getUpdates", json!([])).await;
    reply(&server, "sendMessage", json!({"message_id":17})).await;
    let mut gateway = open(&db, &server);
    gateway.enqueue_decision(&decision).unwrap();
    gateway.step(now(1000), 0).await.unwrap();
    let requests = server.received_requests().await.unwrap();
    let sent = requests[0].body_json::<Value>().unwrap();
    assert_eq!(sent["message_thread_id"], 9);
    let token = sent["reply_markup"]["inline_keyboard"][0][0]["callback_data"]
        .as_str()
        .unwrap();
    assert!(token.len() <= 64 && !token.contains("Left"));

    domain
        .answer_decision("d", "Right", "web", 1000001)
        .unwrap();
    server.reset().await;
    reply(&server,"getUpdates",json!([{"update_id":10,"callback_query":{"id":"cb","from":{"id":7,"is_bot":false},"data":token,"message":message(123,-1001,Some(9))}}])).await;
    reply(&server, "editMessageText", json!({"message_id":17})).await;
    reply(&server, "answerCallbackQuery", json!(true)).await;
    gateway.step(now(1001), 0).await.unwrap();
    let requests = server.received_requests().await.unwrap();
    let edit = requests[0].body_json::<Value>().unwrap();
    assert_eq!(edit["reply_markup"]["inline_keyboard"], json!([]));
    assert!(
        edit["text"]
            .as_str()
            .unwrap()
            .contains("Answered on web: Right")
    );
    assert_eq!(
        requests[2].body_json::<Value>().unwrap()["text"],
        "Decision is no longer available"
    );
    assert_eq!(
        domain.decision("d").unwrap().unwrap().answer.as_deref(),
        Some("Right")
    );

    let mut withdrawn = decision.clone();
    withdrawn.id = "withdrawn".into();
    domain.insert_decision(&withdrawn, 1002000).unwrap();
    let mut telegram_wins = decision;
    telegram_wins.id = "telegram-wins".into();
    domain.insert_decision(&telegram_wins, 1002000).unwrap();
    gateway.enqueue_decision(&telegram_wins).unwrap();
    server.reset().await;
    reply(&server, "getUpdates", json!([])).await;
    reply(&server, "sendMessage", json!({"message_id":18})).await;
    gateway.step(now(1002), 0).await.unwrap();
    let requests = server.received_requests().await.unwrap();
    let send = requests[0].body_json::<Value>().unwrap();
    let token = &send["reply_markup"]["inline_keyboard"][0][0]["callback_data"];

    server.reset().await;
    let callback = |id: i64, owner: i64, message_id: i64| {
        let mut msg = message(123, -1001, Some(9));
        msg["message_id"] = json!(message_id);
        json!({"update_id":id,"callback_query":{"id":id.to_string(),"from":{"id":owner,"is_bot":false},"data":token,"message":msg}})
    };
    reply(
        &server,
        "getUpdates",
        json!([callback(11_i64, 8, 18), callback(12, 7, 17)]),
    )
    .await;
    reply(&server, "answerCallbackQuery", json!(true)).await;
    reply(&server, "sendMessage", json!({"message_id":19})).await;
    gateway.enqueue_decision(&withdrawn).unwrap();
    gateway.step(now(1003), 0).await.unwrap();
    let requests = server.received_requests().await.unwrap();
    let outcomes: Vec<Value> = requests
        .iter()
        .filter(|r| r.url.path().ends_with("/answerCallbackQuery"))
        .map(|r| r.body_json::<Value>().unwrap()["text"].clone())
        .collect();
    assert_eq!(outcomes, [json!("Not authorized"), json!("Invalid button")]);
    server.reset().await;
    let winning_callback = callback(13, 7, 18);
    let following_message = json!({"update_id":14,"message":message(7,-1001,None)});
    reply(
        &server,
        "getUpdates",
        json!([winning_callback, following_message]),
    )
    .await;
    Mock::given(path("/bot123:fake/answerCallbackQuery"))
        .and(wiremock::matchers::body_json(
            json!({"callback_query_id":"13","text":"Answer recorded"}),
        ))
        .respond_with(ResponseTemplate::new(500))
        .expect(1)
        .mount(&server)
        .await;
    gateway.step(now(1003), 0).await.unwrap();
    let health = TelegramHealth::read(&db, true).unwrap();
    assert_eq!(health.status, "unchecked");
    assert!(health.error.unwrap().contains("will not be replayed"));
    assert_eq!(
        domain
            .decision("telegram-wins")
            .unwrap()
            .unwrap()
            .answer
            .as_deref(),
        Some("Left")
    );
    assert!(matches!(
        domain.answer_decision("telegram-wins", "Right", "web", 1003001),
        Err(DomainError::Stale(_))
    ));

    domain
        .withdraw_decision("withdrawn", "Recovered", 1004000)
        .unwrap();
    server.reset().await;
    reply(
        &server,
        "getUpdates",
        json!([winning_callback, following_message]),
    )
    .await;
    reply(&server, "editMessageText", json!(true)).await;
    gateway.step(now(1004), 0).await.unwrap();
    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        requests
            .iter()
            .find(|r| r.url.path().ends_with("/getUpdates"))
            .unwrap()
            .body_json::<Value>()
            .unwrap()["offset"],
        14
    );
    assert!(
        !requests
            .iter()
            .any(|r| r.url.path().ends_with("/answerCallbackQuery"))
    );
    assert_eq!(gateway.instructions(10).unwrap()[0].1.update_id, 14);
    assert_eq!(gateway.health().unwrap().status, "ok");
    assert!(requests.iter().any(|r| {
        let b = r.body_json::<Value>().unwrap();
        b["message_id"] == 19
            && b["text"]
                .as_str()
                .is_some_and(|s| s.contains("Withdrawn: Recovered"))
    }));
}
