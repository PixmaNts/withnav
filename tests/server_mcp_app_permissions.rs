#![cfg(feature = "test-support")]
//! `POST /v1/mcp/{server}/call` under the Captain's permission rules: a tool call made by an MCP
//! App runs, asks or is refused as an agent's call of the same tool in the same session would be,
//! except that no permission flow judges it. Every test goes through the real route, with the
//! fixture MCP server writing down the calls that reached it.

use std::path::PathBuf;

use axum::http::StatusCode;
use serde_json::{Value, json};
use withnav::server::AppState;

mod common;
use common::server::{TestServerConfig, request_json, wait_for};

const FIXTURE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/mcp_server.py");
const TOOL: &str = "mcp__fixture__echo";

struct Fixture {
    _tmp: tempfile::TempDir,
    state: AppState,
    app: axum::Router,
    ws: PathBuf,
    log: PathBuf,
    session: String,
}

impl Fixture {
    async fn start() -> Self {
        Self::with(json!({})).await
    }

    /// A server whose `config.json` also holds `settings` (dotted keys), with one session.
    async fn with(settings: Value) -> Self {
        let tmp = tempfile::tempdir().expect("tempdir");
        let ws = tmp.path().join("ws");
        std::fs::create_dir_all(&ws).expect("workspace");
        let log = tmp.path().join("calls.log");
        let cfg = TestServerConfig::unreachable(tmp.path()).config();
        let mut saved = withnav::settings::load(&cfg.config_dir).expect("settings");
        saved.set_dotted(
            "mcp",
            json!({"fixture": {
                "command": [common::python(), FIXTURE],
                "env": {"CALLS_LOG": log},
            }}),
        );
        for (key, value) in settings.as_object().expect("settings object") {
            saved.set_dotted(key, value.clone());
        }
        withnav::settings::save(&cfg.config_dir, &saved).expect("save settings");
        let state = AppState::new(
            cfg,
            std::sync::Arc::new(withnav_provider::openai::ClientCache::new()),
        )
        .expect("state");
        wait_for("MCP discovery", || {
            state
                .service()
                .mcp_statuses()
                .iter()
                .any(|s| s.server_id == "fixture" && s.state == "ready")
        })
        .await;
        let session = state
            .create_session(&ws, None, false)
            .await
            .expect("session")
            .to_string();
        Self {
            app: withnav::server::app(state.clone()),
            _tmp: tmp,
            state,
            ws,
            log,
            session,
        }
    }

    async fn post(&self, path: &str, body: Value) -> (StatusCode, Value) {
        request_json(&self.app, "POST", path, Some(&body)).await
    }

    async fn rule(&self, action: &str, effect: &str, scope: Value) {
        let (status, body) = self
            .post(
                "/v1/permissions/rules",
                json!({"action": action, "resource": "*", "effect": effect, "scope": scope}),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }

    async fn global(&self, effect: &str) {
        self.rule(TOOL, effect, json!("global")).await;
    }

    async fn bypass(&self) {
        let (status, body) = self
            .post(
                &format!("/v1/sessions/{}/bypass", self.session),
                json!({"enabled": true}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    async fn call(&self, approval: Option<&str>) -> (StatusCode, Value) {
        self.call_in(&self.session, approval).await
    }

    async fn call_in(&self, session: &str, approval: Option<&str>) -> (StatusCode, Value) {
        let mut body =
            json!({"session_id": session, "name": "echo", "arguments": {"text": "hello"}});
        if let Some(approval) = approval {
            body["approval"] = json!(approval);
        }
        self.post("/v1/mcp/fixture/call", body).await
    }

    /// The names of the calls the MCP server received, in order.
    fn received(&self) -> Vec<String> {
        std::fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    async fn ready(&self, server: &str) {
        wait_for("the server", || {
            let statuses = self.state.service().mcp_statuses();
            statuses
                .iter()
                .any(|s| s.server_id == server && s.state == "ready")
        })
        .await;
    }

    async fn new_session(&self) -> String {
        let id = self.state.create_session(&self.ws, None, false).await;
        id.expect("session").to_string()
    }

    async fn history(&self) -> Vec<Value> {
        // Rows are written off the call's path.
        let deadline = std::time::Duration::from_secs(10);
        assert!(withnav::permission::store::wait_for_detached_writes(deadline).await);
        let (status, body) = request_json(&self.app, "GET", "/v1/permissions/history", None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body.as_array().expect("rows").clone()
    }

    /// The only row of the history, checked to name this session's app call.
    async fn only_row(&self) -> Value {
        let rows = self.history().await;
        assert_eq!(rows.len(), 1, "{rows:?}");
        let row = rows[0].clone();
        assert_eq!(row["session_id"], self.session.as_str());
        assert_eq!(row["turn_id"], "mcp_app", "marked as coming from an app");
        assert_eq!(row["tool"], TOOL);
        assert_eq!(row["agent"], "build");
        assert_eq!(row["call_snapshot"]["arguments"], "{\"text\":\"hello\"}");
        assert_eq!(row["flow_verdict"], Value::Null, "no flow was asked");
        row
    }
}

fn assert_ran(answer: (StatusCode, Value)) {
    let (status, body) = answer;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["content"][0]["text"], "{\"text\": \"hello\"}");
}

fn assert_denied(answer: (StatusCode, Value)) {
    let (status, body) = answer;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body,
        json!({
            "error": format!("Denied by your rule {TOOL} *"),
            "reason": "mcp_permission_denied",
        })
    );
}

fn assert_asks(answer: (StatusCode, Value), why: &str) {
    let (status, body) = answer;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body,
        json!({
            "error": "this MCP App tool call needs the Captain's approval",
            "reason": "mcp_approval_required",
            "question": {
                "server": "fixture",
                "tool": "echo",
                "permission": TOOL,
                "why": why,
            },
        })
    );
}

// Given a written deny
// When an app calls the tool, without an approval then with each one
// Then every call is refused, the MCP server received nothing, and each refusal is in the history
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_written_deny_is_final_whatever_the_approval_says() {
    let f = Fixture::start().await;
    f.global("deny").await;
    for approval in [None, Some("once"), Some("while_open")] {
        assert_denied(f.call(approval).await);
    }
    assert_eq!(f.received(), Vec::<String>::new());
    let rows = f.history().await;
    assert_eq!(rows.len(), 3);
    for row in rows {
        assert_eq!(row["outcome"], "denied");
        assert_eq!(row["effect"], "deny");
        assert_eq!(row["turn_id"], "mcp_app");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_written_allow_runs_the_call_without_a_question() {
    let f = Fixture::start().await;
    f.global("allow").await;
    assert_ran(f.call(None).await);
    assert_eq!(f.received(), ["echo"]);
    let row = f.only_row().await;
    assert_eq!(row["outcome"], "allowed");
    assert_eq!(row["approved_by"], "rule");
    assert_eq!(row["effect"], "allow");
}

// Given no rule, then an `ask` rule
// When an app calls the tool
// Then the answer names what to show, nothing reached the server and nothing was decided yet
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_an_allow_the_captain_is_asked() {
    let f = Fixture::start().await;
    assert_asks(f.call(None).await, "no permission rule covers this call");
    f.global("ask").await;
    assert_asks(f.call(None).await, "a permission rule asks for this call");
    assert_eq!(f.received(), Vec::<String>::new());
    assert!(f.history().await.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_approval_runs_the_call_it_comes_with_and_no_other() {
    let f = Fixture::start().await;
    assert_ran(f.call(Some("once")).await);
    let row = f.only_row().await;
    assert_eq!(row["outcome"], "allowed");
    assert_eq!(row["approved_by"], "captain");
    assert_eq!(row["captain_answer"], json!({"decision": "allow_once"}));

    assert_ran(f.call(Some("while_open")).await);
    let rows = f.history().await;
    assert_eq!(
        rows[0]["captain_answer"],
        json!({"decision": "allow_while_open"})
    );

    // The server keeps no approval: the next call asks again.
    assert_asks(f.call(None).await, "no permission rule covers this call");
    assert_eq!(f.received(), ["echo", "echo"]);

    f.global("ask").await;
    assert_ran(f.call(Some("once")).await);
    let rows = f.history().await;
    assert_eq!(rows[0]["effect"], "ask");
    assert_eq!(rows[0]["approved_by"], "captain");
}

// Given a call the Captain refused in his client
// When the client reports it, even where a written allow would let the call run
// Then nothing reaches the server and the history has the refusal
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refusal_is_recorded_and_never_runs() {
    let f = Fixture::start().await;
    let refused = json!({
        "error": "the Captain refused this tool call",
        "reason": "mcp_refused",
    });
    let (status, body) = f.call(Some("refused")).await;
    assert_eq!((status, body), (StatusCode::FORBIDDEN, refused.clone()));
    let row = f.only_row().await;
    assert_eq!(row["outcome"], "denied");
    assert_eq!(row["approved_by"], Value::Null);
    assert_eq!(row["captain_answer"], json!({"decision": "reject"}));
    f.global("allow").await;
    let (status, body) = f.call(Some("refused")).await;
    assert_eq!((status, body), (StatusCode::FORBIDDEN, refused));
    assert_eq!(f.received(), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bypass_answers_the_question_and_a_deny_still_wins() {
    let f = Fixture::start().await;
    f.bypass().await;
    assert_ran(f.call(None).await);
    assert_eq!(f.only_row().await["approved_by"], "bypass");
    f.global("deny").await;
    assert_denied(f.call(None).await);
    assert_eq!(f.received(), ["echo"]);
}

// Yolo checks nothing for an agent's call, a written deny included: an app's call is the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn yolo_checks_nothing_as_for_an_agent() {
    let f = Fixture::with(json!({"yolo": true})).await;
    f.global("deny").await;
    assert_ran(f.call(None).await);
    let row = f.only_row().await;
    assert_eq!(row["outcome"], "allowed");
    assert_eq!(row["approved_by"], "yolo");
}

// The rules of an app's call are read for the session's workspace and agent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn project_and_agent_rules_apply_to_their_own_sessions_only() {
    let f = Fixture::start().await;
    f.rule(TOOL, "allow", json!({"project": f.ws.parent().unwrap()}))
        .await;
    f.rule(TOOL, "allow", json!({"agent": "plan"})).await;
    assert_asks(f.call(None).await, "no permission rule covers this call");
    f.rule(TOOL, "deny", json!({"project": f.ws})).await;
    assert_denied(f.call(None).await);
    // The narrower scope wins, as for an agent's call.
    f.rule(TOOL, "allow", json!({"agent": "build"})).await;
    assert_ran(f.call(None).await);
}

/// The fixture server under another id, offering `tool` and writing its calls to `log`.
fn server(tool: &str, log: &std::path::Path, env: Value) -> Value {
    let mut vars = json!({"TOOL_NAMES": json!([tool]).to_string(), "CALLS_LOG": log});
    for (key, value) in env.as_object().expect("env object") {
        vars[key] = value.clone();
    }
    json!({"command": [common::python(), FIXTURE], "env": vars})
}

// Given a session that holds a server's tool, and a rule written for it
// When a server that sorts before it becomes ready with a tool of the same name in a session
// Then an app of the second server cannot use the rule, nor an approval: the session never had
//      that tool, and the first server's tool still runs
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rule_stays_with_the_tool_the_session_holds_when_a_rival_comes_later() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (gate, rival_log, held_log) = (
        dir.path().join("gate"),
        dir.path().join("rival.log"),
        dir.path().join("held.log"),
    );
    // Both tools are `mcp__x___y`, and `x` sorts before `x_`.
    let f = Fixture::with(json!({
        "mcp.x_": server("y", &held_log, json!({})),
        "mcp.x": server("_y", &rival_log, json!({"INIT_GATE": gate})),
    }))
    .await;
    f.ready("x_").await;
    let session = f.new_session().await;
    f.rule("mcp__x___y", "allow", json!("global")).await;
    std::fs::write(&gate, "").expect("open the gate");
    f.ready("x").await;
    for approval in [None, Some("once")] {
        let (status, body) = f
            .post(
                "/v1/mcp/x/call",
                json!({"session_id": session, "name": "_y", "approval": approval}),
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        assert_eq!(body["reason"], "mcp_unknown_tool");
    }
    assert!(!rival_log.exists(), "the rival received a call");
    let (status, body) = f
        .post(
            "/v1/mcp/x_/call",
            json!({"session_id": session, "name": "y"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // By lines: Python ends them with CR LF on Windows.
    let calls = std::fs::read_to_string(&held_log).unwrap();
    assert_eq!(calls.lines().collect::<Vec<_>>(), ["y"]);
}

// Given another connection writing to the database for as long as it likes
// When an allowed call is made
// Then it reaches the server at once, and its row is written when the other write ends
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_busy_database_delays_the_history_and_not_the_call() {
    let f = Fixture::start().await;
    f.global("allow").await;
    let other = rusqlite::Connection::open(f.state.service().config().data_dir.join("withnav.db"))
        .expect("database");
    other.execute_batch("BEGIN IMMEDIATE").expect("write lock");
    let started = std::time::Instant::now();
    let answer = tokio::time::timeout(std::time::Duration::from_secs(2), f.call(None))
        .await
        .expect("the call waited on the other connection's write");
    assert_ran(answer);
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
    assert_eq!(f.received(), ["echo"]);
    let written: i64 = other
        .query_row("SELECT count(*) FROM permission_decisions", [], |r| {
            r.get(0)
        })
        .expect("count");
    assert_eq!(written, 0, "the row waits for the lock");
    other.execute_batch("COMMIT").expect("release");
    assert_eq!(f.only_row().await["outcome"], "allowed");
}

// The tool may be named as the server names it or as a session does: one rule covers both.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_wire_name_of_the_tool_meets_the_same_rule() {
    let f = Fixture::start().await;
    f.global("deny").await;
    let (status, body) = f
        .post(
            "/v1/mcp/fixture/call",
            json!({"session_id": f.session, "name": TOOL, "approval": "once"}),
        )
        .await;
    assert_denied((status, body));
    assert_eq!(f.received(), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_call_for_no_live_session_is_refused() {
    let f = Fixture::start().await;
    f.global("allow").await;
    let unknown = ulid::Ulid::generate().to_string();
    for id in [unknown.as_str(), "not-an-id"] {
        let (status, body) = f.call_in(id, Some("once")).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        assert_eq!(body["error"], format!("session not found: {id}"));
    }
    let (status, body) = f
        .post(
            "/v1/mcp/fixture/call",
            json!({"name": "echo", "approval": "once"}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["reason"], "mcp_invalid_request");

    let (status, body) = f
        .post(&format!("/v1/sessions/{}/stop", f.session), json!({}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = f.call(Some("once")).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["reason"], "resume_required");
    assert_eq!(f.received(), Vec::<String>::new());
    assert!(f.history().await.is_empty());
}

// Given a rule table that cannot be read, so a written deny could be missed
// When an app's call comes with an approval
// Then it is refused, never run
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unreadable_rules_refuse_the_call_even_approved() {
    let f = Fixture::start().await;
    let db = f.state.service().config().data_dir.join("withnav.db");
    rusqlite::Connection::open(&db)
        .expect("database")
        .execute_batch("ALTER TABLE permission_rules RENAME COLUMN effect TO lost;")
        .expect("break the rule table");
    let (status, body) = f.call(Some("once")).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["reason"], "mcp_rules_unavailable");
    assert_eq!(f.received(), Vec::<String>::new());
}

// Given a question the Captain has not answered
// When the app closes and the client says so
// Then nothing runs, and the history says cancelled: he took no decision
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_left_open_when_the_app_closes_is_cancelled_not_refused() {
    let f = Fixture::start().await;
    assert_asks(f.call(None).await, "no permission rule covers this call");
    let (status, body) = f.call(Some("closed")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["reason"], "mcp_refused");
    assert_eq!(f.received(), Vec::<String>::new());
    let row = f.only_row().await;
    assert_eq!(row["outcome"], "cancelled");
    assert_eq!(row["captain_answer"], Value::Null);
    assert_eq!(row["approved_by"], Value::Null);
}
