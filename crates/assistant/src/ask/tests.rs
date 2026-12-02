use super::*;
use crate::dirs::AssistantDirs;
use crate::gateway::telegram::TelegramConfig;
use serde_json::Value;
use wiremock::matchers::{body_string_contains, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const COORDINATOR: &str = "Coordinate the owner's requests";
const BUDGET: &str = "Help the owner reason about budgets";

struct Home {
    _root: tempfile::TempDir,
    dirs: AssistantDirs,
}

impl Home {
    /// A fresh assistant home whose only model is the scripted `server`.
    fn new(server: &MockServer) -> Self {
        let root = tempfile::tempdir().unwrap();
        let dirs = AssistantDirs::under(&root.path().join("assistant")).unwrap();
        dirs.create().unwrap();
        std::fs::write(
            dirs.models_path(),
            json!({
                "providers": {"mock": {
                    "base_url": format!("{}/v1", server.uri()),
                    "api_key_env": "ASSISTANT_TEST_KEY_NEVER_SET",
                    "headers": {},
                    "connect_timeout_ms": 2000,
                    "request_timeout_ms": 20000
                }},
                "models": {"mock/mock-model": {
                    "provider": "mock", "model": "mock-model",
                    "reasoning_history": "preserve", "context_window": 128000,
                    "supports_tools": true
                }}
            })
            .to_string(),
        )
        .unwrap();
        std::fs::write(
            dirs.config_dir.join("config.json"),
            json!({"default_agent": "assistant",
                   "agents": {"assistant": {"model": "mock/mock-model"}}})
            .to_string(),
        )
        .unwrap();
        withnav_harness::provider::auth::set_key(&dirs.config_dir, "mock", "test-key").unwrap();
        Self { _root: root, dirs }
    }

    fn db(&self) -> PathBuf {
        self.dirs.work_db()
    }

    /// Starts the four persona services and the dispatcher, as a fresh process would.
    fn dispatcher(&self) -> (Arc<PersonaHost>, Dispatcher) {
        let host = Arc::new(PersonaHost::start(&self.dirs, None).unwrap());
        let dispatcher = Dispatcher::open(&self.db(), host.clone(), Duration::from_secs(20))
            .unwrap()
            .expect("no other dispatcher");
        (host, dispatcher)
    }
}

fn says(text: &str) -> ResponseTemplate {
    let chunk = json!({"choices": [{"index": 0, "finish_reason": "stop",
        "delta": {"content": text}}]});
    ResponseTemplate::new(200).set_body_raw(
        format!("data: {chunk}\n\ndata: [DONE]\n\n"),
        "text/event-stream",
    )
}

/// The scripted model: the answer depends on whose contract opens the request.
async fn model(coordinator: &str, budget: &str) -> MockServer {
    let server = MockServer::start().await;
    for (contract, answer) in [(COORDINATOR, coordinator), (BUDGET, budget)] {
        Mock::given(method("POST"))
            .and(body_string_contains(contract))
            .respond_with(says(answer))
            .mount(&server)
            .await;
    }
    server
}

async fn chat_requests(server: &MockServer) -> Vec<Value> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.method.as_str() == "POST")
        .map(|r| serde_json::from_slice(&r.body).unwrap())
        .collect()
}

fn tool_names(request: &Value) -> Vec<String> {
    request
        .get("tools")
        .and_then(Value::as_array)
        .map(|tools| {
            tools
                .iter()
                .filter_map(|t| t["function"]["name"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn no_tools(request: &Value) -> bool {
    tool_names(request).is_empty()
}

/// The Coordinator's only tool: loading a skill.
fn only_skill(request: &Value) -> bool {
    tool_names(request) == ["skill"]
}

fn web(id: &str) -> Channel {
    Channel::Web {
        client_id: Some(id.into()),
    }
}

// Given a web Ask message posted twice with the same client id
// When the dispatcher answers it, then a new process starts over the same home
// Then the owner message and the answer exist once, and the model was asked once
#[tokio::test(flavor = "multi_thread")]
async fn a_web_message_is_admitted_and_answered_once_across_a_restart() {
    let server = model("Coordinator here.", "unused").await;
    let home = Home::new(&server);
    let mut conversations = Conversations::open(&home.db()).unwrap();
    let first = conversations
        .admit(
            Persona::Coordinator,
            &web("c1"),
            "What is due this week?",
            1,
        )
        .unwrap();
    let again = conversations
        .admit(
            Persona::Coordinator,
            &web("c1"),
            "What is due this week?",
            2,
        )
        .unwrap();
    assert!(first.new && !again.new);
    assert_eq!(first.message, again.message);
    assert_eq!(
        conversations.awaiting(Persona::Coordinator).unwrap(),
        std::slice::from_ref(&first.message.id)
    );

    let (host, dispatcher) = home.dispatcher();
    assert_eq!(dispatcher.run_once().await.unwrap(), 1);
    drop(dispatcher);
    host.close().await;
    drop(host);

    let (host, dispatcher) = home.dispatcher();
    assert_eq!(dispatcher.run_once().await.unwrap(), 0);
    host.close().await;

    let thread = conversations.thread(Persona::Coordinator).unwrap();
    assert_eq!(thread.len(), 2, "{thread:?}");
    assert_eq!(thread[1].author, Author::Persona);
    assert_eq!(thread[1].text, "Coordinator here.");
    assert_eq!(
        thread[1].reply_to.as_deref(),
        Some(first.message.id.as_str())
    );
    assert!(
        conversations
            .awaiting(Persona::Coordinator)
            .unwrap()
            .is_empty()
    );
    let requests = chat_requests(&server).await;
    assert_eq!(requests.len(), 1);
    assert!(only_skill(&requests[0]));
    let created = DomainStore::open(&home.db())
        .unwrap()
        .after(0)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == "message.created")
        .count();
    assert_eq!(created, 2);
}

fn update(id: i64, topic: Option<i64>, message_id: i64, text: &str) -> Value {
    let mut msg = json!({"from":{"id":7,"is_bot":false},"chat":{"id":-1001,"type":"supergroup"},
        "message_id":message_id,"date":1,"text":text});
    if let Some(topic) = topic {
        msg["message_thread_id"] = json!(topic);
    }
    json!({"update_id": id, "message": msg})
}

async fn telegram_reply(server: &MockServer, endpoint: &str, result: Value) {
    Mock::given(method("POST"))
        .and(path(format!("/bot123:fake/{endpoint}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok":true,"result":result})))
        .mount(server)
        .await;
}

#[tokio::test]
async fn telegram_admission_drains_more_than_one_batch() {
    let server = model("Coordinator here.", "Budget here.").await;
    let home = Home::new(&server);
    let telegram = MockServer::start().await;
    let updates: Vec<_> = (1..=60)
        .map(|id| update(id, Some(9), id, "hello"))
        .collect();
    telegram_reply(&telegram, "getUpdates", json!(updates)).await;
    let config = TelegramConfig {
        owner_id: 7,
        group_id: -1001,
        topics: [(9, "budget".into())].into(),
    };
    let mut gateway =
        TelegramGateway::open_at(&home.db(), config, Some("123:fake"), &telegram.uri()).unwrap();
    gateway
        .step(time::OffsetDateTime::from_unix_timestamp(1000).unwrap(), 0)
        .await
        .unwrap();
    assert_eq!(admit_telegram(&gateway, &home.db(), 1000).unwrap(), 60);
    assert!(gateway.instructions(1).unwrap().is_empty());
}

// Given an owner message in Telegram General, one in the Budget topic and one on the web
// When the gateway's inbox is admitted (twice, as after a crash before acknowledgement) and the
//   dispatcher answers
// Then General and the web share the Coordinator's conversation, Budget answers in its own
//   service with its own contract, and each Telegram answer goes back to its topic, once
#[tokio::test(flavor = "multi_thread")]
async fn telegram_topics_reach_their_persona_and_answers_return_to_the_same_topic() {
    let server = model("Coordinator here.", "Budget here.").await;
    let home = Home::new(&server);
    let telegram = MockServer::start().await;
    telegram_reply(
        &telegram,
        "getUpdates",
        json!([
            update(1, None, 11, "hello from General"),
            update(2, Some(9), 12, "how much left?")
        ]),
    )
    .await;
    telegram_reply(&telegram, "sendMessage", json!({"message_id": 100})).await;
    let config = TelegramConfig {
        owner_id: 7,
        group_id: -1001,
        topics: [(9, "budget".into())].into(),
    };
    let mut gateway =
        TelegramGateway::open_at(&home.db(), config, Some("123:fake"), &telegram.uri()).unwrap();
    let at = time::OffsetDateTime::from_unix_timestamp(1000).unwrap();
    gateway.step(at, 0).await.unwrap();
    let pending = gateway.instructions(10).unwrap();
    assert_eq!(pending.len(), 2);

    // A crash between admission and acknowledgement replays the same inbox entries.
    let mut conversations = Conversations::open(&home.db()).unwrap();
    for (sequence, instruction) in &pending {
        let persona = Persona::conversational(&instruction.persona_id).unwrap();
        let channel = Channel::Telegram {
            sequence: *sequence,
            target: ReplyTarget::from(instruction),
        };
        assert!(
            conversations
                .admit(persona, &channel, &instruction.text, 5)
                .unwrap()
                .new
        );
    }
    assert_eq!(admit_telegram(&gateway, &home.db(), 6).unwrap(), 0);
    assert!(gateway.instructions(10).unwrap().is_empty());
    conversations
        .admit(Persona::Coordinator, &web("w1"), "and from the web", 7)
        .unwrap();

    let (host, dispatcher) = home.dispatcher();
    assert_eq!(dispatcher.run_once().await.unwrap(), 3);
    host.close().await;

    let general = conversations.thread(Persona::Coordinator).unwrap();
    let vias: Vec<_> = general.iter().map(|m| (m.author, m.via.as_str())).collect();
    assert_eq!(
        vias,
        [
            (Author::Owner, "telegram"),
            (Author::Owner, "web"),
            (Author::Persona, "telegram"),
            (Author::Persona, "web"),
        ]
    );
    let budget = conversations.thread(Persona::Budget).unwrap();
    assert_eq!(budget.len(), 2);
    assert_eq!(budget[1].text, "Budget here.");

    // Each persona's request carries only its own contract; only the Coordinator's offers a
    // tool, the skill loader, and the skill catalog.
    let requests = chat_requests(&server).await;
    assert_eq!(requests.len(), 3);
    for request in &requests {
        let body = request.to_string();
        assert!(
            body.contains(COORDINATOR) != body.contains(BUDGET),
            "{body}"
        );
        if body.contains(COORDINATOR) {
            assert!(only_skill(request) && body.contains("workflow-authoring"));
        } else {
            assert!(no_tools(request) && !body.contains("workflow-authoring"));
        }
    }
    // Both Coordinator turns ran in one conversation: the second request carries the first.
    let second = requests
        .iter()
        .filter(|r| r.to_string().contains(COORDINATOR))
        .nth(1)
        .unwrap()
        .to_string();
    assert!(second.contains("hello from General") && second.contains("Coordinator here."));

    // The answers leave in their own topics; the web message has no Telegram reply.
    gateway.step(at, 0).await.unwrap();
    gateway.step(at, 0).await.unwrap();
    let sent: Vec<Value> = telegram
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.url.path().ends_with("/sendMessage"))
        .map(|r| serde_json::from_slice(&r.body).unwrap())
        .collect();
    assert_eq!(sent.len(), 2, "{sent:?}");
    let general_reply = sent
        .iter()
        .find(|b| b["text"] == "Coordinator here.")
        .unwrap();
    assert!(general_reply.get("message_thread_id").is_none());
    let budget_reply = sent.iter().find(|b| b["text"] == "Budget here.").unwrap();
    assert_eq!(budget_reply["message_thread_id"], 9);
}

const SKILL_BODY: &str = "Help the owner specify a recurring process";

fn calls_skill(name: &str) -> ResponseTemplate {
    let chunk = json!({"choices": [{"index": 0, "finish_reason": "tool_calls",
        "delta": {"tool_calls": [{"index": 0, "id": "call_1", "function": {
            "name": "skill", "arguments": json!({"name": name}).to_string()}}]}}]});
    ResponseTemplate::new(200).set_body_raw(
        format!("data: {chunk}\n\ndata: [DONE]\n\n"),
        "text/event-stream",
    )
}

// Given the Coordinator and Budget, and a model that asks for the workflow-authoring skill
// When the owner asks each of them to set up a workflow
// Then the Coordinator loads the skill and answers with it in context, while Budget's request
//   offers no skill tool and no catalog, and its call for the skill is refused
#[tokio::test(flavor = "multi_thread")]
async fn only_the_coordinator_loads_the_workflow_authoring_skill() {
    let server = MockServer::start().await;
    // Once the skill's text is in the conversation, answer; before, ask for the skill.
    Mock::given(method("POST"))
        .and(body_string_contains(SKILL_BODY))
        .respond_with(says("Which event starts it?"))
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(body_string_contains("\"role\":\"tool\""))
        .respond_with(says("I cannot load that."))
        .with_priority(2)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(calls_skill("workflow-authoring"))
        .with_priority(3)
        .mount(&server)
        .await;
    let home = Home::new(&server);
    let mut conversations = Conversations::open(&home.db()).unwrap();
    conversations
        .admit(Persona::Coordinator, &web("c"), "Set up a bill workflow", 1)
        .unwrap();
    conversations
        .admit(Persona::Budget, &web("b"), "Set up a bill workflow", 2)
        .unwrap();
    let (host, dispatcher) = home.dispatcher();
    assert_eq!(dispatcher.run_once().await.unwrap(), 2);
    host.close().await;

    let coordinator = conversations.thread(Persona::Coordinator).unwrap();
    assert_eq!(coordinator[1].text, "Which event starts it?");
    let requests = chat_requests(&server).await;
    let (mine, budget): (Vec<_>, Vec<_>) = requests
        .iter()
        .partition(|r| r.to_string().contains(COORDINATOR));
    assert!(mine.iter().all(|r| only_skill(r)));
    assert!(
        mine[0].to_string().contains("Skills are reusable"),
        "catalog offered"
    );
    assert!(mine[0].to_string().contains("workflow-authoring"));
    assert!(mine.last().unwrap().to_string().contains(SKILL_BODY));
    for request in &budget {
        let body = request.to_string();
        assert!(no_tools(request), "{body}");
        // The model's own call names the skill; nothing of the skill reaches Budget.
        assert!(
            !body.contains(SKILL_BODY) && !body.contains("Skills are reusable"),
            "{body}"
        );
    }
    let budget_thread = conversations.thread(Persona::Budget).unwrap();
    assert_eq!(budget_thread.len(), 2);
    assert_ne!(budget_thread[1].text, "Which event starts it?");
}

// Given Budget's service and a session of Budget's opened, on purpose, in the Coordinator's
//   folder, where the shipped skill is discoverable and validated
// When the model calls the skill
// Then Budget's request still offers no tool and no catalog, and the call is refused by
//   Budget's tool ceiling (not for want of a skill), so the skill's text never reaches it
#[tokio::test(flavor = "multi_thread")]
async fn the_ceiling_hides_and_refuses_a_discoverable_skill_for_another_persona() {
    let server = MockServer::start().await;
    for (priority, needle, answer) in [
        (1, "disabled by this session's policy", "refused"),
        (2, SKILL_BODY, "leaked"),
    ] {
        Mock::given(method("POST"))
            .and(body_string_contains(needle))
            .respond_with(says(answer))
            .with_priority(priority)
            .mount(&server)
            .await;
    }
    Mock::given(method("POST"))
        .respond_with(calls_skill("workflow-authoring"))
        .with_priority(3)
        .mount(&server)
        .await;
    let home = Home::new(&server);
    let host = PersonaHost::start(&home.dirs, None).unwrap();
    let budget = host.service(Persona::Budget).unwrap();
    let workspace = host.workspace(Persona::Coordinator);
    let found = withnav_harness::agent::skills::Skills::load(
        &home.dirs.session_config().rules_roots,
        workspace,
        &withnav_harness::settings::load(&home.dirs.config_dir).unwrap(),
    );
    assert_eq!(found.listed().len(), 1, "the skill is discoverable there");
    let id = budget
        .create_session_as(workspace, None, false, Some("budget"))
        .await
        .unwrap();
    let end = crate::host::send_and_wait(
        budget,
        id,
        "user:http",
        "Set up a bill workflow",
        Duration::from_secs(20),
    )
    .await
    .unwrap();
    host.close().await;
    assert_eq!(
        (end.outcome.as_str(), end.text.as_str()),
        ("done", "refused")
    );
    let requests = chat_requests(&server).await;
    assert_eq!(requests.len(), 2);
    for request in &requests {
        let body = request.to_string();
        assert!(body.contains(BUDGET) && !body.contains(COORDINATOR));
        assert!(no_tools(request), "{body}");
        assert!(!body.contains("Skills are reusable"), "no catalog: {body}");
        assert!(!body.contains(SKILL_BODY), "{body}");
    }
}

// Given a persona whose answer ends with a blocked action
// When the answer is recorded, and recorded again as after a replay
// Then one pending decision and one open item exist for the owner, nothing else changed, and
//   the visible answer has no protocol line
#[tokio::test(flavor = "multi_thread")]
async fn a_blocked_action_becomes_one_decision_and_is_never_performed() {
    let server = model(
        "I cannot pay bills.\nNEEDS_DECISION: Pay the 42 EUR power bill",
        "unused",
    )
    .await;
    let home = Home::new(&server);
    let mut conversations = Conversations::open(&home.db()).unwrap();
    conversations
        .admit(Persona::Coordinator, &web("pay"), "Pay the power bill", 1)
        .unwrap();
    let dispatch = conversations.due(i64::MAX, 10).unwrap().remove(0);
    let (host, dispatcher) = home.dispatcher();
    assert_eq!(dispatcher.run_once().await.unwrap(), 1);
    host.close().await;
    assert_eq!(
        conversations
            .answer(&dispatch, "NEEDS_DECISION: something else", 3)
            .unwrap(),
        None
    );

    let reply = conversations
        .thread(Persona::Coordinator)
        .unwrap()
        .remove(1);
    assert_eq!(reply.text, "I cannot pay bills.");
    let store = DomainStore::open(&home.db()).unwrap();
    let decisions = store.decisions().unwrap();
    assert_eq!(decisions.len(), 1);
    let decision = &decisions[0];
    assert_eq!(reply.decision_id.as_deref(), Some(decision.id.as_str()));
    assert_eq!(decision.status, DecisionStatus::Pending);
    assert_eq!(decision.persona_id, "coordinator");
    assert_eq!(decision.title, "Pay the 42 EUR power bill");
    assert_eq!(decision.options, ["Approve", "Not now"]);
    let items = store.items().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].next_actor, "owner");
    assert!(!items[0].is_closed());
}

// Given a dispatch whose persona never answers
// When it fails MAX_ATTEMPTS times
// Then it waits between attempts, and the owner gets one failure notice in the same topic
#[test]
fn a_message_without_an_answer_ends_with_one_notice() {
    let root = tempfile::tempdir().unwrap();
    let db = root.path().join("work.db");
    // The gateway owns the outbox table a Telegram answer is queued in.
    drop(TelegramGateway::open(&db, TelegramConfig::default(), None).unwrap());
    let mut conversations = Conversations::open(&db).unwrap();
    let target = ReplyTarget {
        owner_id: 7,
        chat_id: -1001,
        topic_id: 9,
    };
    conversations
        .admit(
            Persona::Budget,
            &Channel::Telegram {
                sequence: 4,
                target,
            },
            "how much left?",
            1,
        )
        .unwrap();
    let mut now = 10;
    for attempt in 1..MAX_ATTEMPTS {
        let dispatch = conversations.due(now, 10).unwrap().remove(0);
        assert_eq!(conversations.attempt_failed(&dispatch, now).unwrap(), None);
        assert!(
            conversations.due(now, 10).unwrap().is_empty(),
            "attempt {attempt} waits"
        );
        now += 10 * 60_000;
    }
    let dispatch = conversations.due(now, 10).unwrap().remove(0);
    let notice = conversations
        .attempt_failed(&dispatch, now)
        .unwrap()
        .unwrap();
    assert!(notice.failed);
    assert_eq!(conversations.attempt_failed(&dispatch, now).unwrap(), None);
    assert!(conversations.due(i64::MAX, 10).unwrap().is_empty());
    let queued: Vec<(i64, String)> = {
        let conn = rusqlite::Connection::open(&db).unwrap();
        let mut stmt = conn
            .prepare("SELECT topic,text FROM telegram_outbox")
            .unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    };
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].0, 9);
    assert!(queued[0].1.starts_with("Budget could not answer"));
}

#[test]
fn only_a_trailing_marker_line_raises_a_decision() {
    assert_eq!(split_decision("Hello."), ("Hello.".into(), None));
    assert_eq!(
        split_decision("Sure.\nNEEDS_DECISION:  Order the bike  \n"),
        ("Sure.".into(), Some("Order the bike".into()))
    );
    assert_eq!(
        split_decision("NEEDS_DECISION: Delete the mail"),
        (
            "This needs your decision: Delete the mail".into(),
            Some("Delete the mail".into())
        )
    );
    let quoted = "You wrote NEEDS_DECISION: x\nI will not.";
    assert_eq!(split_decision(quoted), (quoted.into(), None));
    assert_eq!(
        split_decision("Text\nNEEDS_DECISION:"),
        ("Text\nNEEDS_DECISION:".into(), None)
    );
}

#[test]
fn a_bad_client_id_or_text_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let mut conversations = Conversations::open(&root.path().join("work.db")).unwrap();
    for (channel, text) in [
        (web("has space"), "hi"),
        (web(""), "hi"),
        (web("ok"), "   "),
        (web("ok2"), &"x".repeat(MAX_TEXT + 1)),
    ] {
        assert!(matches!(
            conversations.admit(Persona::Coordinator, &channel, text, 1),
            Err(Error::Invalid(_))
        ));
    }
    assert!(
        conversations
            .thread(Persona::Coordinator)
            .unwrap()
            .is_empty()
    );
}

mod http {
    use super::*;
    use crate::api::{ApiState, router};
    use axum::body::Body;
    use axum::http::{Request, StatusCode, header};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";

    async fn call(app: &axum::Router, request: Request<Body>) -> (StatusCode, Value) {
        let response = app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    fn post(body: Value, auth: bool) -> Request<Body> {
        let mut request = Request::post("/v1/ask").header(header::CONTENT_TYPE, "application/json");
        if auth {
            request = request.header(header::AUTHORIZATION, format!("Bearer {TOKEN}"));
        }
        request.body(Body::from(body.to_string())).unwrap()
    }

    // Given the HTTP API with an Ask wakeup
    // When the owner posts the same message twice, and a stranger posts one
    // Then one owner message is queued in the Coordinator's thread, the dispatcher is woken
    //   once, and the stranger is refused
    #[tokio::test]
    async fn ask_admits_the_owners_message_once_and_wakes_the_dispatcher() {
        let root = tempfile::tempdir().unwrap();
        let db = root.path().join("work.db");
        let wake = Arc::new(tokio::sync::Notify::new());
        let app = router(
            ApiState::new(db.clone(), TOKEN.into())
                .unwrap()
                .with_ask_wakeup(wake.clone()),
        );
        let (status, _) = call(&app, post(json!({"text":"hi"}), false)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let body = json!({"text":"What is due?","client_id":"c-1"});
        let (status, first) = call(&app, post(body.clone(), true)).await;
        assert_eq!(status, StatusCode::ACCEPTED);
        tokio::time::timeout(Duration::from_secs(1), wake.notified())
            .await
            .expect("woken");
        let (status, again) = call(&app, post(body, true)).await;
        assert_eq!(status, StatusCode::ACCEPTED);
        assert_eq!(first["message"], again["message"]);
        assert!(
            tokio::time::timeout(Duration::from_millis(50), wake.notified())
                .await
                .is_err(),
            "a duplicate does not wake the dispatcher"
        );
        let (status, thread) = call(
            &app,
            Request::get("/v1/ask")
                .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(thread["thread"], "coordinator");
        assert_eq!(thread["messages"].as_array().unwrap().len(), 1);
        assert_eq!(thread["messages"][0]["author"], "owner");
        assert_eq!(thread["messages"][0]["via"], "web");
        assert_eq!(thread["awaiting"], json!([first["message"]["id"]]));
        let (status, _) = call(
            &app,
            Request::get("/v1/threads/mail-extraction")
                .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _) = call(&app, post(json!({"text":"  "}), true)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
}

mod held {
    use super::*;
    use withnav_harness::permission::store::PermissionStore;

    /// A home whose shipped skill validation the owner revoked, so the Coordinator's skill
    /// call stops on a permission request.
    pub(super) async fn revoked(server: &MockServer) -> Home {
        let home = Home::new(server);
        let (host, dispatcher) = home.dispatcher();
        drop(dispatcher);
        host.close().await;
        let store = PermissionStore::open(&home.dirs.data_dir).unwrap();
        let id = store.list_validations().unwrap()[0].id;
        assert!(store.revoke_validation(id).unwrap());
        home
    }

    pub(super) async fn scripted() -> MockServer {
        let server = MockServer::start().await;
        for (priority, needle, answer) in [
            (1, SKILL_BODY, "Which event starts it?"),
            (
                2,
                "The owner declined this.",
                "Understood, without the skill.",
            ),
        ] {
            Mock::given(method("POST"))
                .and(body_string_contains(needle))
                .respond_with(says(answer))
                .with_priority(priority)
                .mount(&server)
                .await;
        }
        Mock::given(method("POST"))
            .respond_with(calls_skill("workflow-authoring"))
            .with_priority(3)
            .mount(&server)
            .await;
        server
    }

    pub(super) fn decision(home: &Home, id: &str) -> Decision {
        DomainStore::open(&home.db())
            .unwrap()
            .decision(id)
            .unwrap()
            .unwrap()
    }

    // Given a Coordinator turn that stops on a permission request
    // When the owner answers "Allow once" (a later message to the Coordinator waits meanwhile)
    // Then the owner first sees one notice and one pending question, nothing runs before the
    //   answer, and afterwards the same session resumes, the call runs once, the answer is
    //   recorded once, the question's item closes and the queued message is answered next
    #[tokio::test(flavor = "multi_thread")]
    async fn a_permission_request_is_asked_once_and_resumes_on_allow() {
        let server = scripted().await;
        let home = revoked(&server).await;
        let mut conversations = Conversations::open(&home.db()).unwrap();
        conversations
            .admit(Persona::Coordinator, &web("c"), "Set up a bill workflow", 1)
            .unwrap();
        let (host, dispatcher) = home.dispatcher();
        assert_eq!(dispatcher.run_once().await.unwrap(), 0);
        let thread = conversations.thread(Persona::Coordinator).unwrap();
        assert_eq!(thread.len(), 2);
        let question = thread[1].decision_id.clone().unwrap();
        assert!(
            thread[1].text.contains("needs your permission"),
            "{}",
            thread[1].text
        );
        let pending = decision(&home, &question);
        assert_eq!(pending.status, DecisionStatus::Pending);
        assert_eq!(pending.options, [ALLOW_ONCE, DENY]);
        assert_eq!(pending.persona_id, "coordinator");

        conversations
            .admit(Persona::Coordinator, &web("c2"), "And another thing", 2)
            .unwrap();
        // Unanswered: nothing resumes, the new message waits behind the held call.
        assert_eq!(dispatcher.run_once().await.unwrap(), 0);
        assert_eq!(chat_requests(&server).await.len(), 1);

        DomainStore::open(&home.db())
            .unwrap()
            .answer_decision(&question, ALLOW_ONCE, "web", 3)
            .unwrap();
        assert_eq!(dispatcher.run_once().await.unwrap(), 2);
        assert_eq!(dispatcher.run_once().await.unwrap(), 0);
        host.close().await;

        let thread = conversations.thread(Persona::Coordinator).unwrap();
        let replies = |to: &str| -> Vec<&str> {
            thread
                .iter()
                .filter(|m| {
                    m.reply_to.as_deref() == Some(to)
                        && m.decision_id.as_deref() != Some(question.as_str())
                })
                .map(|m| m.text.as_str())
                .collect()
        };
        // One answer per owner message: the held one after the answer, the queued one next.
        assert_eq!(replies(&thread[0].id), ["Which event starts it?"]);
        assert_eq!(replies(&thread[2].id).len(), 1, "{thread:?}");
        let store = DomainStore::open(&home.db()).unwrap();
        let item = store
            .item(&format!(
                "ask-permission-item-{}",
                &question["ask-permission-".len()..]
            ))
            .unwrap()
            .unwrap();
        assert!(item.is_closed());
        assert!(
            conversations
                .awaiting(Persona::Coordinator)
                .unwrap()
                .is_empty()
        );
        // The skill text reached the model only after the answer, in the same session.
        let requests = chat_requests(&server).await;
        assert!(!requests[0].to_string().contains(SKILL_BODY));
        assert!(requests[1].to_string().contains(SKILL_BODY));
        assert!(requests[1].to_string().contains("Set up a bill workflow"));
    }

    // Given a held call
    // When the owner answers "Deny"
    // Then the call never runs and the persona answers from the refusal
    #[tokio::test(flavor = "multi_thread")]
    async fn deny_refuses_the_call_and_the_persona_answers_without_it() {
        let server = scripted().await;
        let home = revoked(&server).await;
        let mut conversations = Conversations::open(&home.db()).unwrap();
        conversations
            .admit(Persona::Coordinator, &web("c"), "Set up a bill workflow", 1)
            .unwrap();
        let (host, dispatcher) = home.dispatcher();
        dispatcher.run_once().await.unwrap();
        let question = conversations.thread(Persona::Coordinator).unwrap()[1]
            .decision_id
            .clone()
            .unwrap();
        DomainStore::open(&home.db())
            .unwrap()
            .answer_decision(&question, DENY, "telegram", 3)
            .unwrap();
        assert_eq!(dispatcher.run_once().await.unwrap(), 1);
        host.close().await;
        let last = conversations
            .thread(Persona::Coordinator)
            .unwrap()
            .pop()
            .unwrap();
        assert_eq!(last.text, "Understood, without the skill.");
        assert!(
            chat_requests(&server)
                .await
                .iter()
                .all(|r| !r.to_string().contains(SKILL_BODY))
        );
    }

    // Given a held call and a restart before the owner answers
    // When the next process opens its dispatcher
    // Then the question is withdrawn with its reason (no dead button) and the owner is told,
    //   once, that nothing ran
    #[tokio::test(flavor = "multi_thread")]
    async fn a_restart_withdraws_an_unanswered_permission_question() {
        let server = scripted().await;
        let home = revoked(&server).await;
        let mut conversations = Conversations::open(&home.db()).unwrap();
        conversations
            .admit(Persona::Coordinator, &web("c"), "Set up a bill workflow", 1)
            .unwrap();
        let (host, dispatcher) = home.dispatcher();
        dispatcher.run_once().await.unwrap();
        let question = conversations.thread(Persona::Coordinator).unwrap()[1]
            .decision_id
            .clone()
            .unwrap();
        drop(dispatcher);
        host.close().await;
        drop(host);

        let (host, dispatcher) = home.dispatcher();
        assert_eq!(dispatcher.run_once().await.unwrap(), 0);
        drop(dispatcher);
        host.close().await;
        drop(host);
        let (host, _again) = home.dispatcher();
        host.close().await;

        let withdrawn = decision(&home, &question);
        assert_eq!(withdrawn.status, DecisionStatus::Withdrawn);
        assert!(withdrawn.withdrawn_reason.unwrap().contains("restarted"));
        let thread = conversations.thread(Persona::Coordinator).unwrap();
        assert_eq!(thread.iter().filter(|m| m.failed).count(), 1);
        assert!(
            thread
                .last()
                .unwrap()
                .text
                .contains("That call was not run")
        );
        assert!(
            conversations
                .awaiting(Persona::Coordinator)
                .unwrap()
                .is_empty()
        );
        assert!(
            DomainStore::open(&home.db())
                .unwrap()
                .answer_decision(&question, ALLOW_ONCE, "web", 9)
                .is_err()
        );
    }
}

// Given the Shopper with its scoped search server and no permission rule
// When the owner asks it to search
// Then the search call is held as one owner question, nothing reaches the server before the
//   answer, and "Allow once" runs that one search in the same conversation
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_shopper_search_waits_for_the_owner_then_runs_once() {
    const SEARCH: &str = "mcp__searxng__searxng_web_search";
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(body_string_contains("\"role\":\"tool\""))
        .respond_with(says("Found it."))
        .with_priority(1)
        .mount(&server)
        .await;
    let call = json!({"choices": [{"index": 0, "finish_reason": "tool_calls",
        "delta": {"tool_calls": [{"index": 0, "id": "s1", "function": {
            "name": SEARCH, "arguments": json!({"text":"mcp-probe-result"}).to_string()}}]}}]});
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            format!("data: {call}\n\ndata: [DONE]\n\n"),
            "text/event-stream",
        ))
        .with_priority(2)
        .mount(&server)
        .await;
    let home = Home::new(&server);
    let tools = home.dirs.data_dir.join("tools.json");
    std::fs::write(&tools, json!(["searxng_web_search"]).to_string()).unwrap();
    std::fs::write(
        home.dirs.config_dir.join("persona-mcp.json"),
        json!({"shopper": {"searxng": {
            "command": ["python3", concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/mcp_server.py")],
            "env": {"TOOLS_FILE": tools}
        }}})
        .to_string(),
    )
    .unwrap();
    let mut conversations = Conversations::open(&home.db()).unwrap();
    conversations
        .admit(Persona::Shopper, &web("s"), "Find a bike under 500 EUR", 1)
        .unwrap();
    let (host, dispatcher) = home.dispatcher();
    host.service(Persona::Shopper).unwrap().wait_for_mcp().await;
    assert_eq!(dispatcher.run_once().await.unwrap(), 0);
    let thread = conversations.thread(Persona::Shopper).unwrap();
    let question = thread[1].decision_id.clone().expect("held as a question");
    let asked = DomainStore::open(&home.db())
        .unwrap()
        .decision(&question)
        .unwrap()
        .unwrap();
    assert_eq!(asked.persona_id, "shopper");
    assert!(asked.title.contains(SEARCH), "{}", asked.title);
    assert_eq!(chat_requests(&server).await.len(), 1);
    assert!(
        !chat_requests(&server).await[0]
            .to_string()
            .contains("\"role\":\"tool\"")
    );

    DomainStore::open(&home.db())
        .unwrap()
        .answer_decision(&question, ALLOW_ONCE, "web", 2)
        .unwrap();
    assert_eq!(dispatcher.run_once().await.unwrap(), 1);
    host.close().await;
    let last = conversations
        .thread(Persona::Shopper)
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(last.text, "Found it.");
    let requests = chat_requests(&server).await;
    assert_eq!(requests.len(), 2);
    assert_eq!(tool_names(&requests[0]), [SEARCH]);
    let result = requests[1]["messages"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    assert_eq!(result["role"], "tool");
    // The fixture server answers a search with its arguments: the call reached it.
    assert_eq!(result["content"], "{\"text\": \"mcp-probe-result\"}");
}

mod crash {
    use super::held::{decision, revoked, scripted};
    use super::*;
    use crate::personas::CONVERSATIONAL;

    fn sql(home: &Home, statement: &str) {
        rusqlite::Connection::open(home.db())
            .unwrap()
            .execute_batch(statement)
            .unwrap();
    }

    fn column(home: &Home, query: &str) -> i64 {
        rusqlite::Connection::open(home.db())
            .unwrap()
            .query_row(query, [], |r| r.get(0))
            .unwrap()
    }

    /// Opens a dispatcher as a restarted process would: what the last one left is settled.
    async fn restart(home: &Home) -> (Arc<PersonaHost>, Dispatcher) {
        home.dispatcher()
    }

    fn question_of(conversations: &Conversations) -> String {
        conversations
            .thread(Persona::Coordinator)
            .unwrap()
            .into_iter()
            .find_map(|m| m.decision_id)
            .unwrap()
    }

    // Given two messages to the Coordinator due in the same pass, the first stopping on a
    //   permission request
    // When the pass runs
    // Then the second is not sent into the waiting session: it stays queued, the question
    //   stays pending, and after "Allow once" both are answered
    #[tokio::test(flavor = "multi_thread")]
    async fn a_message_due_behind_a_held_call_in_the_same_pass_waits() {
        let server = scripted().await;
        let home = revoked(&server).await;
        let mut conversations = Conversations::open(&home.db()).unwrap();
        let first = conversations
            .admit(
                Persona::Coordinator,
                &web("first"),
                "Set up a bill workflow",
                1,
            )
            .unwrap();
        let second = conversations
            .admit(Persona::Coordinator, &web("second"), "And another thing", 2)
            .unwrap();
        assert_eq!(conversations.due(i64::MAX, 10).unwrap().len(), 2);
        let (host, dispatcher) = home.dispatcher();
        assert_eq!(dispatcher.run_once().await.unwrap(), 0);
        assert_eq!(chat_requests(&server).await.len(), 1);
        let question = question_of(&conversations);
        assert_eq!(decision(&home, &question).status, DecisionStatus::Pending);
        let thread = conversations.thread(Persona::Coordinator).unwrap();
        assert!(
            thread
                .iter()
                .all(|m| m.reply_to.as_deref() != Some(second.message.id.as_str()))
        );
        assert_eq!(
            conversations.awaiting(Persona::Coordinator).unwrap(),
            [first.message.id.clone(), second.message.id.clone()]
        );

        DomainStore::open(&home.db())
            .unwrap()
            .answer_decision(&question, ALLOW_ONCE, "web", 3)
            .unwrap();
        assert_eq!(dispatcher.run_once().await.unwrap(), 2);
        host.close().await;
        assert!(
            conversations
                .awaiting(Persona::Coordinator)
                .unwrap()
                .is_empty()
        );
    }

    // Given a persona with no tool a rerun could repeat
    // When its turn is in flight (marked durably before the model is asked) and the process
    //   stops before the answer is recorded
    // Then a restart queues it again and it is answered once
    #[tokio::test(flavor = "multi_thread")]
    async fn an_interrupted_turn_without_effects_is_asked_again() {
        let server = MockServer::start().await;
        let probe = Arc::new(std::sync::Mutex::new(None::<PathBuf>));
        let seen = probe.clone();
        Mock::given(method("POST"))
            .respond_with(move |_: &wiremock::Request| {
                // The marker is committed before the turn reaches the model.
                let db = seen.lock().unwrap().clone().unwrap();
                let started: i64 = rusqlite::Connection::open(db)
                    .unwrap()
                    .query_row("SELECT started FROM assistant_ask_dispatch", [], |r| {
                        r.get(0)
                    })
                    .unwrap();
                says(&format!("started={started}"))
            })
            .mount(&server)
            .await;
        let home = Home::new(&server);
        *probe.lock().unwrap() = Some(home.db());
        let mut conversations = Conversations::open(&home.db()).unwrap();
        conversations
            .admit(Persona::Budget, &web("b"), "How much is left?", 1)
            .unwrap();
        let (host, dispatcher) = home.dispatcher();
        assert!(!host.may_have_effects(Persona::Budget));
        drop(dispatcher);
        host.close().await;
        // The crash window: marked in flight, no answer recorded.
        sql(
            &home,
            "UPDATE assistant_ask_dispatch SET started=1, effects=0",
        );

        let (host, dispatcher) = restart(&home).await;
        assert_eq!(
            column(&home, "SELECT started FROM assistant_ask_dispatch"),
            0
        );
        assert_eq!(dispatcher.run_once().await.unwrap(), 1);
        host.close().await;
        let thread = conversations.thread(Persona::Budget).unwrap();
        assert_eq!(thread.len(), 2);
        assert_eq!(thread[1].text, "started=1");
        assert!(!thread[1].failed);
    }

    // Given a persona whose turn can call a tool with effects
    // When the process stops while its turn is in flight
    // Then a restart never reruns it: the owner is told its outcome is unknown, once
    #[tokio::test(flavor = "multi_thread")]
    async fn an_interrupted_turn_with_effects_is_reported_unknown_not_rerun() {
        let server = model("unused", "unused").await;
        let home = Home::new(&server);
        let mut conversations = Conversations::open(&home.db()).unwrap();
        conversations
            .admit(Persona::Shopper, &web("s"), "Find a bike", 1)
            .unwrap();
        sql(
            &home,
            "UPDATE assistant_ask_dispatch SET started=1, effects=1",
        );
        let (host, dispatcher) = restart(&home).await;
        assert_eq!(dispatcher.run_once().await.unwrap(), 0);
        drop(dispatcher);
        host.close().await;
        let (host, dispatcher) = restart(&home).await;
        assert_eq!(dispatcher.run_once().await.unwrap(), 0);
        host.close().await;
        let thread = conversations.thread(Persona::Shopper).unwrap();
        assert_eq!(thread.len(), 2, "{thread:?}");
        assert!(thread[1].failed);
        assert!(
            thread[1].text.contains("whether it did is unknown"),
            "{}",
            thread[1].text
        );
        assert!(chat_requests(&server).await.is_empty());
        assert!(conversations.awaiting(Persona::Shopper).unwrap().is_empty());
    }

    // Given the owner answered a held call and the process stopped before passing it on
    // When the next process starts
    // Then the answer stands, the call is reported as not run, and nothing is resumed
    #[tokio::test(flavor = "multi_thread")]
    async fn an_answer_not_yet_passed_on_is_reported_not_run() {
        let server = scripted().await;
        let home = revoked(&server).await;
        let mut conversations = Conversations::open(&home.db()).unwrap();
        conversations
            .admit(Persona::Coordinator, &web("c"), "Set up a bill workflow", 1)
            .unwrap();
        let (host, dispatcher) = home.dispatcher();
        dispatcher.run_once().await.unwrap();
        drop(dispatcher);
        host.close().await;
        let question = question_of(&conversations);
        DomainStore::open(&home.db())
            .unwrap()
            .answer_decision(&question, ALLOW_ONCE, "web", 2)
            .unwrap();

        let (host, _dispatcher) = restart(&home).await;
        host.close().await;
        let answered = decision(&home, &question);
        assert_eq!(answered.status, DecisionStatus::Answered);
        let last = conversations
            .thread(Persona::Coordinator)
            .unwrap()
            .pop()
            .unwrap();
        assert!(last.failed);
        assert!(last.text.contains("before passing it on"), "{}", last.text);
        assert!(last.text.contains("was not run"), "{}", last.text);
        assert_eq!(chat_requests(&server).await.len(), 1);
    }

    // Given the owner's answer was being passed to the session when the process stopped
    // When the next process starts
    // Then the owner is told the call's outcome is unknown and it is not repeated
    #[tokio::test(flavor = "multi_thread")]
    async fn an_answer_being_passed_on_is_reported_unknown() {
        let server = scripted().await;
        let home = revoked(&server).await;
        let mut conversations = Conversations::open(&home.db()).unwrap();
        conversations
            .admit(Persona::Coordinator, &web("c"), "Set up a bill workflow", 1)
            .unwrap();
        let (host, dispatcher) = home.dispatcher();
        dispatcher.run_once().await.unwrap();
        drop(dispatcher);
        host.close().await;
        let question = question_of(&conversations);
        DomainStore::open(&home.db())
            .unwrap()
            .answer_decision(&question, ALLOW_ONCE, "web", 2)
            .unwrap();
        // The crash window: marked as being passed on, its result not recorded.
        sql(&home, "UPDATE assistant_ask_permission SET answering=1");

        let (host, dispatcher) = restart(&home).await;
        assert_eq!(dispatcher.run_once().await.unwrap(), 0);
        host.close().await;
        assert_eq!(decision(&home, &question).status, DecisionStatus::Answered);
        let last = conversations
            .thread(Persona::Coordinator)
            .unwrap()
            .pop()
            .unwrap();
        assert!(last.failed);
        assert!(last.text.contains("is unknown"), "{}", last.text);
        assert!(last.text.contains("not repeated"), "{}", last.text);
        assert_eq!(chat_requests(&server).await.len(), 1);
    }

    // Given a turn that cannot start (the model alias is unknown)
    // When the dispatcher runs, even for a persona with effectful tools
    // Then nothing reached a session, so the message is queued for a retry, not given up
    #[tokio::test(flavor = "multi_thread")]
    async fn a_turn_that_never_started_is_retried() {
        let server = model("unused", "unused").await;
        let home = Home::new(&server);
        let mut conversations = Conversations::open(&home.db()).unwrap();
        conversations
            .admit(Persona::Budget, &web("b"), "How much is left?", 1)
            .unwrap();
        let host = Arc::new(PersonaHost::start(&home.dirs, Some("nope/nope".into())).unwrap());
        let dispatcher = Dispatcher::open(&home.db(), host.clone(), Duration::from_secs(5))
            .unwrap()
            .unwrap();
        assert_eq!(dispatcher.run_once().await.unwrap(), 0);
        host.close().await;
        assert_eq!(
            column(&home, "SELECT attempts FROM assistant_ask_dispatch"),
            1
        );
        assert_eq!(
            column(&home, "SELECT started FROM assistant_ask_dispatch"),
            0
        );
        assert_eq!(conversations.thread(Persona::Budget).unwrap().len(), 1);
        assert!(chat_requests(&server).await.is_empty());
    }

    // Which personas a rerun could repeat an effect for.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn only_a_persona_with_an_effectful_tool_or_server_counts_as_effectful() {
        let server = model("unused", "unused").await;
        let home = Home::new(&server);
        let host = PersonaHost::start(&home.dirs, None).unwrap();
        for persona in CONVERSATIONAL {
            assert!(!host.may_have_effects(persona), "{persona:?}");
        }
        host.close().await;
        std::fs::write(
            home.dirs.config_dir.join("persona-mcp.json"),
            json!({"shopper": {"searxng": {"command": ["python3",
                concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/mcp_server.py")]}}})
            .to_string(),
        )
        .unwrap();
        let host = PersonaHost::start(&home.dirs, None).unwrap();
        assert!(host.may_have_effects(Persona::Shopper));
        for persona in [Persona::Coordinator, Persona::Budget, Persona::Ops] {
            assert!(!host.may_have_effects(persona), "{persona:?}");
        }
        host.close().await;
    }
}

// Given a Shopper search the owner allowed
// When the search runs and the model then fails
// Then the message is ended with a notice naming the search, and the turn is not rerun
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_turn_that_used_an_effectful_tool_and_failed_is_not_rerun() {
    const SEARCH: &str = "mcp__searxng__searxng_web_search";
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(body_string_contains("\"role\":\"tool\""))
        .respond_with(
            ResponseTemplate::new(400).set_body_json(json!({"error": {"message": "bad"}})),
        )
        .with_priority(1)
        .mount(&server)
        .await;
    let call = json!({"choices": [{"index": 0, "finish_reason": "tool_calls",
        "delta": {"tool_calls": [{"index": 0, "id": "s1", "function": {
            "name": SEARCH, "arguments": json!({"text":"bike"}).to_string()}}]}}]});
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            format!("data: {call}\n\ndata: [DONE]\n\n"),
            "text/event-stream",
        ))
        .with_priority(2)
        .mount(&server)
        .await;
    let home = Home::new(&server);
    let tools = home.dirs.data_dir.join("tools.json");
    std::fs::write(&tools, json!(["searxng_web_search"]).to_string()).unwrap();
    std::fs::write(
        home.dirs.config_dir.join("persona-mcp.json"),
        json!({"shopper": {"searxng": {
            "command": ["python3", concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/mcp_server.py")],
            "env": {"TOOLS_FILE": tools}
        }}})
        .to_string(),
    )
    .unwrap();
    let mut conversations = Conversations::open(&home.db()).unwrap();
    conversations
        .admit(Persona::Shopper, &web("s"), "Find a bike", 1)
        .unwrap();
    let (host, dispatcher) = home.dispatcher();
    host.service(Persona::Shopper).unwrap().wait_for_mcp().await;
    dispatcher.run_once().await.unwrap();
    let question = conversations
        .thread(Persona::Shopper)
        .unwrap()
        .into_iter()
        .find_map(|m| m.decision_id)
        .unwrap();
    DomainStore::open(&home.db())
        .unwrap()
        .answer_decision(&question, ALLOW_ONCE, "web", 2)
        .unwrap();
    assert_eq!(dispatcher.run_once().await.unwrap(), 1);
    let calls = chat_requests(&server).await.len();
    assert_eq!(dispatcher.run_once().await.unwrap(), 0);
    host.close().await;
    assert_eq!(chat_requests(&server).await.len(), calls, "not rerun");
    let last = conversations
        .thread(Persona::Shopper)
        .unwrap()
        .pop()
        .unwrap();
    assert!(last.failed);
    assert!(last.text.contains(SEARCH), "{}", last.text);
    assert!(conversations.awaiting(Persona::Shopper).unwrap().is_empty());
}

mod one_pass {
    use super::held::{decision, revoked, scripted};
    use super::*;

    fn question(conversations: &Conversations) -> String {
        conversations
            .thread(Persona::Coordinator)
            .unwrap()
            .into_iter()
            .find_map(|m| m.decision_id)
            .unwrap()
    }

    // Given a one-pass run (`tick`) whose Coordinator turn stops on a permission request
    // When the pass ends
    // Then the question is withdrawn at once (its session ends with the process), the owner is
    //   told the call did not run and that questions wait only under `serve`, and a later
    //   pass changes nothing
    #[tokio::test(flavor = "multi_thread")]
    async fn a_call_held_in_a_one_pass_run_is_withdrawn_when_it_ends() {
        let server = scripted().await;
        let home = revoked(&server).await;
        let mut conversations = Conversations::open(&home.db()).unwrap();
        conversations
            .admit(Persona::Coordinator, &web("c"), "Set up a bill workflow", 1)
            .unwrap();
        let timeout = Duration::from_secs(20);
        assert_eq!(run_one_pass(&home.dirs, None, timeout).await.unwrap(), 1);
        let question = question(&conversations);
        let withdrawn = decision(&home, &question);
        assert_eq!(withdrawn.status, DecisionStatus::Withdrawn);
        assert!(
            withdrawn
                .withdrawn_reason
                .unwrap()
                .contains("assistant tick")
        );
        let thread = conversations.thread(Persona::Coordinator).unwrap();
        let last = thread.last().unwrap();
        assert!(
            last.failed && last.text.contains("That call was not run"),
            "{}",
            last.text
        );
        assert!(last.text.contains("assistant serve"), "{}", last.text);
        assert!(
            conversations
                .awaiting(Persona::Coordinator)
                .unwrap()
                .is_empty()
        );

        assert_eq!(run_one_pass(&home.dirs, None, timeout).await.unwrap(), 0);
        assert_eq!(conversations.thread(Persona::Coordinator).unwrap(), thread);
        assert_eq!(chat_requests(&server).await.len(), 1);
    }

    // Given a held call a stopped `serve` left open, and nothing due
    // When a one-pass run starts
    // Then it settles the question as after a restart, without asking any model
    #[tokio::test(flavor = "multi_thread")]
    async fn a_one_pass_run_with_nothing_due_settles_what_a_stopped_server_left() {
        let server = scripted().await;
        let home = revoked(&server).await;
        let mut conversations = Conversations::open(&home.db()).unwrap();
        conversations
            .admit(Persona::Coordinator, &web("c"), "Set up a bill workflow", 1)
            .unwrap();
        let (host, dispatcher) = home.dispatcher();
        dispatcher.run_once().await.unwrap();
        drop(dispatcher);
        host.close().await;
        drop(host);
        let question = question(&conversations);
        assert_eq!(decision(&home, &question).status, DecisionStatus::Pending);

        assert_eq!(
            run_one_pass(&home.dirs, None, Duration::from_secs(20))
                .await
                .unwrap(),
            1
        );
        let withdrawn = decision(&home, &question);
        assert_eq!(withdrawn.status, DecisionStatus::Withdrawn);
        assert!(withdrawn.withdrawn_reason.unwrap().contains("restarted"));
        assert!(
            conversations
                .awaiting(Persona::Coordinator)
                .unwrap()
                .is_empty()
        );
        assert_eq!(chat_requests(&server).await.len(), 1);
    }

    // Given a server (another dispatcher) holding a live permission question
    // When a one-pass run starts on the same home
    // Then it leaves the question alone: the live session can still take the answer
    #[tokio::test(flavor = "multi_thread")]
    async fn a_one_pass_run_never_settles_the_questions_of_a_live_server() {
        let server = scripted().await;
        let home = revoked(&server).await;
        let mut conversations = Conversations::open(&home.db()).unwrap();
        conversations
            .admit(Persona::Coordinator, &web("c"), "Set up a bill workflow", 1)
            .unwrap();
        let (host, dispatcher) = home.dispatcher();
        dispatcher.run_once().await.unwrap();
        let question = question(&conversations);
        assert_eq!(
            run_one_pass(&home.dirs, None, Duration::from_secs(20))
                .await
                .unwrap(),
            0
        );
        assert_eq!(decision(&home, &question).status, DecisionStatus::Pending);
        DomainStore::open(&home.db())
            .unwrap()
            .answer_decision(&question, ALLOW_ONCE, "web", 2)
            .unwrap();
        assert_eq!(dispatcher.run_once().await.unwrap(), 1);
        host.close().await;
    }
}
