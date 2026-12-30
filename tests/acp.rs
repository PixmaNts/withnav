//! `nav acp` through the real binary: one JSON-RPC message per line on stdin and stdout, against a
//! server of its own in a temporary home and a scripted model.
use std::collections::VecDeque;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

mod common;

use common::sse::{http_sse, text_chunk, text_response, tool_call_chunk};
use common::sse::{spawn_capturing_provider, spawn_streaming_provider, sse_body};

const WAIT: Duration = Duration::from_secs(30);

/// A temporary home with its configuration, and the owner the adapters start in it.
struct Home {
    env: common::TestEnv,
    _guard: common::owner::OwnerGuard,
}

impl Home {
    fn new(provider: &str) -> Self {
        let env = common::TestEnv::new();
        let config = env.root.join("config/withnav");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(
            config.join("config.json"),
            r#"{"agents":{"build":{"model":"mock/model"}}}"#,
        )
        .unwrap();
        let model = |name: &str| {
            json!({"provider": "mock", "model": name, "context_window": 128000,
                "supports_tools": true})
        };
        let mut sees = model("model");
        sees["images"] = json!(true);
        std::fs::write(
            config.join("models.json"),
            json!({"providers": {"mock": {"base_url": provider}},
                "models": {"mock/model": sees, "mock/other": model("other")}})
            .to_string(),
        )
        .unwrap();
        withnav::provider::auth::set_key(&config, "mock", "test-key").unwrap();
        let guard = common::owner::OwnerGuard::new(&env.root.join("data/withnav"));
        Self { env, _guard: guard }
    }

    async fn scripted(responses: Vec<Vec<u8>>) -> Self {
        Self::new(&spawn_capturing_provider(responses).await.url)
    }

    fn ws(&self) -> PathBuf {
        self.env.ws.clone()
    }

    fn client(&self) -> Client {
        let root = &self.env.root;
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_nav"));
        common::isolate(&mut command, root);
        command
            .arg("acp")
            .current_dir(&self.env.home)
            .env("HOME", &self.env.home)
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_DATA_HOME", root.join("data"));
        let mut child = Command::from(command)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .expect("nav acp");
        Client {
            input: child.stdin.take(),
            output: BufReader::new(child.stdout.take().unwrap()).lines(),
            child,
            workspace: self.ws(),
            next: 0,
            backlog: VecDeque::new(),
        }
    }

    /// An initialized client with one new session.
    async fn session(&self, capabilities: Value) -> (Client, String) {
        let mut client = self.client();
        client
            .call(
                "initialize",
                json!({"protocolVersion": 1, "clientCapabilities": capabilities}),
            )
            .await;
        let session = client.open("session/new", json!({})).await;
        let id = session["result"]["sessionId"]
            .as_str()
            .unwrap_or_else(|| panic!("{session}"))
            .to_string();
        client
            .until(|m| update(m) == "available_commands_update")
            .await;
        (client, id)
    }
}

struct Client {
    child: Child,
    workspace: PathBuf,
    input: Option<ChildStdin>,
    output: Lines<BufReader<ChildStdout>>,
    next: u64,
    backlog: VecDeque<Value>,
}

/// `path` without the verbatim prefix that canonical Windows paths start with.
fn plain(path: &std::path::Path) -> String {
    let path = path.display().to_string();
    path.strip_prefix(r"\\?\")
        .map_or(path.clone(), str::to_owned)
}

fn update(message: &Value) -> &str {
    message["params"]["update"]["sessionUpdate"]
        .as_str()
        .unwrap_or_default()
}

/// Every text of the updates of one kind, joined.
fn said(messages: &[Value], kind: &str) -> String {
    messages
        .iter()
        .filter(|m| update(m) == kind)
        .filter_map(|m| m["params"]["update"]["content"]["text"].as_str())
        .collect()
}

fn prompt(session: &str, text: &str) -> Value {
    json!({"sessionId": session, "prompt": [{"type": "text", "text": text}]})
}

impl Client {
    async fn raw(&mut self, line: &[u8]) {
        let input = self.input.as_mut().unwrap();
        input.write_all(line).await.unwrap();
        input.write_all(b"\n").await.unwrap();
    }

    async fn send(&mut self, mut message: Value) {
        message["jsonrpc"] = json!("2.0");
        self.raw(message.to_string().as_bytes()).await;
    }

    async fn request(&mut self, method: &str, params: Value) -> u64 {
        self.next += 1;
        let id = self.next;
        self.send(json!({"id": id, "method": method, "params": params}))
            .await;
        id
    }

    /// The next message; anything on stdout that is not protocol fails the test.
    async fn read(&mut self) -> Value {
        let line = tokio::time::timeout(WAIT, self.output.next_line())
            .await
            .expect("nav acp went silent")
            .unwrap()
            .expect("nav acp ended");
        let message: Value = serde_json::from_str(&line).expect("stdout carries protocol only");
        assert_eq!(message["jsonrpc"], "2.0", "{line}");
        message
    }

    /// Every message up to the first that matches, which is the last returned.
    async fn until(&mut self, wanted: impl Fn(&Value) -> bool) -> Vec<Value> {
        let mut seen = Vec::new();
        loop {
            let message = match self.backlog.pop_front() {
                Some(message) => message,
                None => self.read().await,
            };
            let done = wanted(&message);
            seen.push(message);
            if done {
                return seen;
            }
        }
    }

    async fn response(&mut self, id: u64) -> Vec<Value> {
        self.until(|m| m["id"] == id && m["method"].is_null()).await
    }

    async fn call(&mut self, method: &str, params: Value) -> Value {
        let id = self.request(method, params).await;
        self.response(id).await.pop().unwrap()
    }

    /// `session/new`, `load` or `resume` in the test workspace.
    async fn open(&mut self, method: &str, mut params: Value) -> Value {
        if params["cwd"].is_null() {
            params["cwd"] = json!(self.workspace);
        }
        if params["mcpServers"].is_null() {
            params["mcpServers"] = json!([]);
        }
        self.call(method, params).await
    }

    async fn requested(&mut self, method: &str) -> Vec<Value> {
        self.until(|m| m["method"] == method).await
    }

    /// Ends the input and waits for the process to stop on its own.
    async fn leave(mut self) {
        drop(self.input.take());
        let status = tokio::time::timeout(WAIT, self.child.wait())
            .await
            .expect("nav acp stops at end of input")
            .unwrap();
        assert!(status.success());
        // Nothing it started holds its stdout: the server it left running is detached.
        while tokio::time::timeout(WAIT, self.output.next_line())
            .await
            .expect("stdout closes with nav acp")
            .unwrap()
            .is_some()
        {}
    }
}

fn bash(command: &str) -> Vec<u8> {
    http_sse(&sse_body(&[&tool_call_chunk(
        "call-1",
        "bash",
        &json!({"command": command}),
    )]))
}

#[tokio::test]
async fn initialize_answers_the_only_version_spoken_with_true_capabilities() {
    let home = Home::scripted(vec![]).await;
    let mut client = home.client();
    let answer = client
        .call("initialize", json!({"protocolVersion": 7}))
        .await;
    let result = &answer["result"];
    assert_eq!(result["protocolVersion"], 1);
    assert_eq!(result["agentCapabilities"]["loadSession"], true);
    assert_eq!(
        result["agentCapabilities"]["mcpCapabilities"]["http"],
        false
    );
    assert_eq!(
        result["agentCapabilities"]["sessionCapabilities"],
        json!({"list": {}, "resume": {}, "close": {}})
    );
    client.leave().await;
}

#[tokio::test]
async fn bad_lines_are_answered_and_the_connection_goes_on() {
    let home = Home::scripted(vec![]).await;
    let mut client = home.client();
    client.raw(b"not json").await;
    assert_eq!(client.read().await["error"]["code"], -32700);
    client.raw(&vec![b'x'; 25 * 1024 * 1024]).await;
    assert_eq!(client.read().await["error"]["code"], -32700);
    client.raw(br#"{"id": 9}"#).await;
    assert_eq!(client.read().await["error"]["code"], -32600);
    let unknown = client.call("session/set_mode", json!({})).await;
    assert_eq!(unknown["error"]["code"], -32601);
    client.leave().await;
}

#[tokio::test]
async fn a_new_session_needs_an_absolute_cwd_and_is_answered_before_its_updates() {
    let home = Home::scripted(vec![]).await;
    let mut client = home.client();
    client
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    let relative = client.open("session/new", json!({"cwd": "ws"})).await;
    assert_eq!(relative["error"]["code"], -32602);

    let id = client
        .request(
            "session/new",
            json!({"cwd": home.ws(), "mcpServers": [{"name": "files", "command": "x",
                "args": [], "env": []}]}),
        )
        .await;
    let before = client.response(id).await;
    assert_eq!(before.len(), 1, "nothing precedes the answer: {before:?}");
    let result = &before[0]["result"];
    let ids: Vec<&str> = result["configOptions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["model", "agent", "bypass"]);

    let after = client.until(|m| update(m) == "agent_message_chunk").await;
    let commands = after
        .iter()
        .find(|m| update(m) == "available_commands_update")
        .unwrap();
    let names = commands["params"]["update"]["availableCommands"].to_string();
    assert!(
        names.contains("compact") && !names.contains("bypass"),
        "{names}"
    );
    assert!(after.iter().any(|m| update(m) == "usage_update"));
    assert!(said(&after, "agent_message_chunk").contains("files"));
    client.leave().await;
}

#[tokio::test]
async fn an_answer_is_sent_once_and_ends_the_turn() {
    let thought = json!({"choices": [{"index": 0, "delta": {"reasoning_content": "hmm"}}]});
    let home = Home::scripted(vec![http_sse(&sse_body(&[
        &thought.to_string(),
        &text_chunk("forty-two"),
    ]))])
    .await;
    let (mut client, session) = home.session(json!({})).await;
    let id = client
        .request("session/prompt", prompt(&session, "what?"))
        .await;
    let seen = client.response(id).await;
    assert_eq!(seen.last().unwrap()["result"]["stopReason"], "end_turn");
    assert_eq!(said(&seen, "agent_thought_chunk"), "hmm");
    assert_eq!(said(&seen, "agent_message_chunk"), "forty-two");
    assert_eq!(said(&seen, "user_message_chunk"), "");
    client.leave().await;
}

#[tokio::test]
async fn an_edit_shows_its_location_its_diff_and_its_state() {
    let home = Home::scripted(vec![
        http_sse(&sse_body(&[&tool_call_chunk(
            "call-1",
            "edit",
            &json!({"path": "a.txt", "old_string": "one", "new_string": "two"}),
        )])),
        text_response("done"),
    ])
    .await;
    std::fs::write(home.ws().join("a.txt"), "one\n").unwrap();
    let (mut client, session) = home.session(json!({})).await;
    let id = client
        .request("session/prompt", prompt(&session, "edit"))
        .await;
    let mut seen = Vec::new();
    loop {
        seen.extend(
            client
                .until(|m| m["method"] == "session/request_permission" || m["id"] == id)
                .await,
        );
        let last = seen.last().unwrap();
        if last["method"].is_null() {
            break;
        }
        let answer = json!({"id": last["id"],
            "result": {"outcome": {"outcome": "selected", "optionId": "allow_once"}}});
        client.send(answer).await;
    }
    let calls: Vec<&Value> = seen
        .iter()
        .filter(|m| update(m).starts_with("tool_call"))
        .map(|m| &m["params"]["update"])
        .collect();
    let path = std::fs::canonicalize(home.ws()).unwrap().join("a.txt");
    assert_eq!(calls[0]["sessionUpdate"], "tool_call");
    assert_eq!(calls[0]["kind"], "edit");
    assert_eq!(calls[0]["title"], "edit a.txt");
    assert_eq!(calls[0]["locations"][0]["path"], json!(path));
    assert_eq!(
        calls[0]["content"][0],
        json!({"type": "diff", "path": path, "oldText": "one", "newText": "two"})
    );
    assert_eq!(calls.last().unwrap()["status"], "completed");
    assert!(calls.last().unwrap()["content"].is_null(), "the diff stays");
    client.leave().await;
}

#[tokio::test]
async fn a_permission_offers_what_nav_offers_and_a_refusal_runs_nothing() {
    let home = Home::scripted(vec![bash("touch ran"), text_response("ok")]).await;
    let (mut client, session) = home.session(json!({})).await;
    let id = client
        .request("session/prompt", prompt(&session, "go"))
        .await;
    let seen = client.requested("session/request_permission").await;
    assert!(seen.iter().any(|m| update(m) == "tool_call"));
    let ask = seen.last().unwrap();
    let kinds: Vec<&str> = ask["params"]["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["allow_once", "allow_always", "reject_once"]);
    assert_eq!(ask["params"]["toolCall"]["toolCallId"], "call-1");
    client
        .send(json!({"id": ask["id"],
            "result": {"outcome": {"outcome": "selected", "optionId": "reject"}}}))
        .await;
    let rest = client.response(id).await;
    assert_eq!(rest.last().unwrap()["result"]["stopReason"], "end_turn");
    assert!(
        rest.iter()
            .any(|m| m["params"]["update"]["status"] == "failed")
    );
    assert!(!home.ws().join("ran").exists());
    client.leave().await;
}

#[tokio::test]
async fn a_permission_answered_elsewhere_is_withdrawn() {
    let home = Home::scripted(vec![bash("touch ran"), text_response("ok")]).await;
    let (mut first, session) = home.session(json!({})).await;
    let id = first
        .request("session/prompt", prompt(&session, "go"))
        .await;
    let ask = first
        .requested("session/request_permission")
        .await
        .pop()
        .unwrap();

    let mut second = home.client();
    second
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    second
        .open("session/resume", json!({"sessionId": session}))
        .await;
    let again = second
        .requested("session/request_permission")
        .await
        .pop()
        .unwrap();
    second
        .send(json!({"id": again["id"],
            "result": {"outcome": {"outcome": "selected", "optionId": "allow_once"}}}))
        .await;

    let seen = first.response(id).await;
    assert!(
        seen.iter()
            .any(|m| m["method"] == "$/cancel_request" && m["params"]["requestId"] == ask["id"])
    );
    assert_eq!(seen.last().unwrap()["result"]["stopReason"], "end_turn");
    // A late answer changes nothing.
    first
        .send(json!({"id": ask["id"],
            "result": {"outcome": {"outcome": "selected", "optionId": "reject"}}}))
        .await;
    assert!(home.ws().join("ran").exists());
    first.leave().await;
    second.leave().await;
}

#[tokio::test]
async fn a_question_waits_in_nav_when_the_client_leaves() {
    let home = Home::scripted(vec![bash("touch ran"), text_response("after")]).await;
    let (mut client, session) = home.session(json!({})).await;
    client
        .request("session/prompt", prompt(&session, "go"))
        .await;
    client.requested("session/request_permission").await;
    client.leave().await;
    assert!(!home.ws().join("ran").exists());

    let mut back = home.client();
    back.call("initialize", json!({"protocolVersion": 1})).await;
    back.open("session/resume", json!({"sessionId": session}))
        .await;
    let ask = back
        .requested("session/request_permission")
        .await
        .pop()
        .unwrap();
    back.send(json!({"id": ask["id"],
        "result": {"outcome": {"outcome": "selected", "optionId": "allow_once"}}}))
        .await;
    back.until(|m| m["params"]["update"]["content"]["text"] == "after")
        .await;
    assert!(home.ws().join("ran").exists());
    back.leave().await;
}

#[tokio::test]
async fn cancel_in_the_middle_of_a_tool_stops_it_and_the_session_goes_on() {
    let home = Home::scripted(vec![bash("touch begun; sleep 60"), text_response("next")]).await;
    let (mut client, session) = home.session(json!({})).await;
    let id = client
        .request("session/prompt", prompt(&session, "go"))
        .await;
    let ask = client
        .requested("session/request_permission")
        .await
        .pop()
        .unwrap();
    client
        .send(json!({"id": ask["id"],
            "result": {"outcome": {"outcome": "selected", "optionId": "allow_once"}}}))
        .await;
    common::server::wait_for("the command started", || home.ws().join("begun").exists()).await;
    client
        .send(json!({"method": "session/cancel", "params": {"sessionId": session}}))
        .await;
    let seen = client.response(id).await;
    assert_eq!(seen.last().unwrap()["result"]["stopReason"], "cancelled");
    assert!(
        seen.iter()
            .any(|m| m["params"]["update"]["status"] == "failed")
    );

    let next = client
        .request("session/prompt", prompt(&session, "again"))
        .await;
    let seen = client.response(next).await;
    assert_eq!(seen.last().unwrap()["result"]["stopReason"], "end_turn");
    assert_eq!(said(&seen, "agent_message_chunk"), "next");
    client.leave().await;
}

#[tokio::test]
async fn load_replays_the_history_once_and_resume_replays_none() {
    let home = Home::scripted(vec![text_response("first answer"), text_response("second")]).await;
    let (mut client, session) = home.session(json!({})).await;
    let id = client
        .request("session/prompt", prompt(&session, "hello"))
        .await;
    client.response(id).await;
    let listed = client.call("session/list", json!({})).await;
    assert_eq!(listed["result"]["sessions"][0]["sessionId"], session);
    assert_eq!(
        listed["result"]["sessions"][0]["cwd"],
        json!(plain(&std::fs::canonicalize(home.ws()).unwrap()))
    );
    let closed = client
        .call("session/close", json!({"sessionId": session}))
        .await;
    assert_eq!(closed["result"], json!({}));
    let gone = client.call("session/prompt", prompt(&session, "x")).await;
    assert_eq!(gone["error"]["code"], -32002);
    client.leave().await;

    let mut client = home.client();
    client
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    let id = client
        .request(
            "session/load",
            json!({"sessionId": session, "cwd": home.ws(), "mcpServers": []}),
        )
        .await;
    let replay = client.response(id).await;
    assert_eq!(said(&replay, "user_message_chunk"), "hello");
    assert_eq!(said(&replay, "agent_message_chunk"), "first answer");
    let id = client
        .request("session/prompt", prompt(&session, "more"))
        .await;
    let live = client.response(id).await;
    assert_eq!(said(&live, "agent_message_chunk"), "second");
    assert_eq!(said(&live, "user_message_chunk"), "");
    client.leave().await;

    let mut client = home.client();
    client
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    let id = client
        .request(
            "session/resume",
            json!({"sessionId": session, "cwd": home.ws(), "mcpServers": []}),
        )
        .await;
    assert_eq!(client.response(id).await.len(), 1);
    client.leave().await;
}

#[tokio::test]
async fn a_client_leaving_mid_turn_leaves_the_turn_running() {
    let mut provider = spawn_streaming_provider().await;
    let home = Home::new(&provider.url);
    let (mut client, session) = home.session(json!({})).await;
    client
        .request("session/prompt", prompt(&session, "go"))
        .await;
    let (_, answer) = provider.requests.recv().await.unwrap();
    answer.send(text_chunk("late")).unwrap();
    client.until(|m| update(m) == "agent_message_chunk").await;
    client.leave().await;
    drop(answer);

    let mut back = home.client();
    back.call("initialize", json!({"protocolVersion": 1})).await;
    let mut seen = Vec::new();
    // The turn may still be settling: what it says then arrives after the answer.
    let id = back
        .request(
            "session/load",
            json!({"sessionId": session, "cwd": home.ws(), "mcpServers": []}),
        )
        .await;
    seen.extend(back.response(id).await);
    if said(&seen, "agent_message_chunk").is_empty() {
        seen.extend(back.until(|m| update(m) == "agent_message_chunk").await);
    }
    assert_eq!(said(&seen, "agent_message_chunk"), "late");
    back.leave().await;
}

#[tokio::test]
async fn an_ask_is_a_form_when_the_client_has_one_and_a_message_otherwise() {
    let ask = http_sse(&sse_body(&[&tool_call_chunk(
        "call-1",
        "ask",
        &json!({"question": "Which?", "options": [{"label": "red"}, {"label": "blue"}]}),
    )]));
    let home = Home::scripted(vec![
        ask.clone(),
        text_response("blue it is"),
        ask,
        text_response("red it is"),
    ])
    .await;
    let (mut client, session) = home.session(json!({"elicitation": {"form": {}}})).await;
    let id = client
        .request("session/prompt", prompt(&session, "go"))
        .await;
    let form = client.requested("elicitation/create").await.pop().unwrap();
    assert_eq!(form["params"]["message"], "Which?");
    assert_eq!(
        form["params"]["requestedSchema"]["properties"]["answer"]["enum"],
        json!(["red", "blue"])
    );
    client
        .send(json!({"id": form["id"],
            "result": {"action": "accept", "content": {"answer": "blue"}}}))
        .await;
    let seen = client.response(id).await;
    assert_eq!(seen.last().unwrap()["result"]["stopReason"], "end_turn");
    assert_eq!(said(&seen, "agent_message_chunk"), "blue it is");
    client.leave().await;

    let (mut client, session) = home.session(json!({})).await;
    let id = client
        .request("session/prompt", prompt(&session, "go"))
        .await;
    let seen = client.response(id).await;
    let text = said(&seen, "agent_message_chunk");
    assert!(
        text.contains("Which?") && text.contains("2. blue"),
        "{text}"
    );
    assert!(!seen.iter().any(|m| m["method"] == "elicitation/create"));
    let id = client
        .request("session/prompt", prompt(&session, "red"))
        .await;
    let seen = client.response(id).await;
    assert_eq!(said(&seen, "agent_message_chunk"), "red it is");
    client.leave().await;
}

#[tokio::test]
async fn a_secret_is_never_asked_over_the_connection() {
    let home = Home::scripted(vec![http_sse(&sse_body(&[&tool_call_chunk(
        "call-1",
        "request_secret",
        &json!({"name": "API_KEY", "label": "Key", "reason": "tests"}),
    )]))])
    .await;
    let (mut client, session) = home.session(json!({"elicitation": {"form": {}}})).await;
    let id = client
        .request("session/prompt", prompt(&session, "go"))
        .await;
    let seen = client.response(id).await;
    assert_eq!(seen.last().unwrap()["result"]["stopReason"], "end_turn");
    assert!(said(&seen, "agent_message_chunk").contains("nav tui --session"));
    assert!(!seen.iter().any(|m| m["method"] == "elicitation/create"));
    let id = client
        .request("session/prompt", prompt(&session, "sk-123"))
        .await;
    let seen = client.response(id).await;
    assert!(said(&seen, "agent_message_chunk").contains("not sent"));
    client.leave().await;
}

#[tokio::test]
async fn config_options_change_the_session_and_a_bad_value_is_refused() {
    let home = Home::scripted(vec![]).await;
    let (mut client, session) = home.session(json!({})).await;
    let changed = client
        .call(
            "session/set_config_option",
            json!({"sessionId": session, "configId": "model", "value": "mock/other"}),
        )
        .await;
    assert_eq!(
        changed["result"]["configOptions"][0]["currentValue"],
        "mock/other"
    );
    let refused = client
        .call(
            "session/set_config_option",
            json!({"sessionId": session, "configId": "agent", "value": "nobody"}),
        )
        .await;
    assert_eq!(refused["error"]["code"], -32602);
    client.leave().await;
}

#[tokio::test]
async fn two_sessions_run_at_once_in_one_connection() {
    let mut provider = spawn_streaming_provider().await;
    let home = Home::new(&provider.url);
    let (mut client, first) = home.session(json!({})).await;
    let second = client.open("session/new", json!({})).await["result"]["sessionId"]
        .as_str()
        .unwrap()
        .to_string();
    let one = client
        .request("session/prompt", prompt(&first, "alpha"))
        .await;
    let (body, slow) = provider.requests.recv().await.unwrap();
    assert!(body.contains("alpha"));
    let two = client
        .request("session/prompt", prompt(&second, "beta"))
        .await;
    let (_, quick) = provider.requests.recv().await.unwrap();
    quick.send(text_chunk("B")).unwrap();
    drop(quick);
    let seen = client.response(two).await;
    assert_eq!(said(&seen, "agent_message_chunk"), "B");
    slow.send(text_chunk("A")).unwrap();
    drop(slow);
    let seen = client.response(one).await;
    assert_eq!(said(&seen, "agent_message_chunk"), "A");
    client.leave().await;
}

#[tokio::test]
async fn a_prompt_takes_text_links_embedded_text_and_images_and_refuses_the_rest() {
    let provider = spawn_capturing_provider(vec![text_response("ok")]).await;
    let home = Home::new(&provider.url);
    let (mut client, session) = home.session(json!({})).await;
    let audio = client
        .call(
            "session/prompt",
            json!({"sessionId": session, "prompt": [{"type": "audio", "data": "",
                "mimeType": "audio/wav"}]}),
        )
        .await;
    assert_eq!(audio["error"]["code"], -32602);
    let pixel = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
    let id = client
        .request(
            "session/prompt",
            json!({"sessionId": session, "prompt": [
                {"type": "text", "text": "look"},
                {"type": "resource_link", "name": "notes", "uri": "file:///tmp/notes"},
                {"type": "resource", "resource": {"uri": "file:///tmp/b", "text": "embedded-body"}},
                {"type": "image", "mimeType": "image/png", "data": pixel},
            ]}),
        )
        .await;
    let seen = client.response(id).await;
    assert_eq!(seen.last().unwrap()["result"]["stopReason"], "end_turn");
    let body = provider.bodies().remove(0);
    for part in [
        "look",
        "[notes](file:///tmp/notes)",
        "embedded-body",
        "data:image/png;base64,",
    ] {
        assert!(body.contains(part), "{part}: {body}");
    }
    client
        .call(
            "session/set_config_option",
            json!({"sessionId": session, "configId": "model", "value": "mock/other"}),
        )
        .await;
    let blind = client
        .call(
            "session/prompt",
            json!({"sessionId": session, "prompt": [{"type": "image", "mimeType": "image/png",
                "data": pixel}]}),
        )
        .await;
    assert_eq!(blind["error"]["code"], -32602);
    client.leave().await;
}

#[tokio::test]
async fn loading_an_open_session_again_does_not_double_its_updates() {
    let home = Home::scripted(vec![text_response("one"), text_response("two")]).await;
    let (mut client, session) = home.session(json!({})).await;
    let id = client
        .request("session/prompt", prompt(&session, "a"))
        .await;
    client.response(id).await;
    let elsewhere = client
        .open("session/load", json!({"sessionId": session, "cwd": "/"}))
        .await;
    assert_eq!(elsewhere["error"]["code"], -32602);
    for _ in 0..2 {
        client
            .open("session/resume", json!({"sessionId": session}))
            .await;
    }
    let id = client
        .request("session/prompt", prompt(&session, "b"))
        .await;
    let seen = client.response(id).await;
    assert_eq!(said(&seen, "agent_message_chunk"), "two");
    client.leave().await;
}

#[tokio::test]
async fn stop_reasons_are_the_turns_own() {
    let cut = json!({"choices": [{"index": 0, "finish_reason": "length",
        "delta": {"content": "half"}}]});
    let home = Home::scripted(vec![
        http_sse(&sse_body(&[&cut.to_string()])),
        b"HTTP/1.1 400 Bad Request\r\nContent-Length: 4\r\nConnection: close\r\n\r\nnope".to_vec(),
    ])
    .await;
    let (mut client, session) = home.session(json!({})).await;
    let answer = client.call("session/prompt", prompt(&session, "a")).await;
    assert_eq!(answer["result"]["stopReason"], "max_tokens");
    let failed = client.call("session/prompt", prompt(&session, "b")).await;
    assert_eq!(failed["error"]["code"], -32603, "{failed}");
    client.leave().await;
}

#[tokio::test]
async fn a_server_that_dies_mid_turn_ends_the_prompt_with_an_error() {
    let mut provider = spawn_streaming_provider().await;
    let home = Home::new(&provider.url);
    let (mut client, session) = home.session(json!({})).await;
    let id = client
        .request("session/prompt", prompt(&session, "go"))
        .await;
    let _held = provider.requests.recv().await.unwrap();
    home._guard.kill();
    let answer = client.response(id).await.pop().unwrap();
    assert_eq!(answer["error"]["code"], -32603, "{answer}");
    client.leave().await;
}

#[tokio::test]
async fn bypass_is_an_option_that_skips_questions_and_keeps_a_written_deny() {
    use withnav::permission::rules::{Effect, RuleOrigin, RuleScope};
    let home = Home::scripted(vec![
        bash("touch ran"),
        text_response("ran"),
        bash("rm ran"),
        text_response("refused"),
    ])
    .await;
    withnav::permission::store::PermissionStore::open(home.env.root.join("data/withnav"))
        .unwrap()
        .add(
            "bash",
            "rm *",
            Effect::Deny,
            RuleScope::Global,
            RuleOrigin::Manual,
        )
        .unwrap();
    let (mut client, session) = home.session(json!({})).await;
    let value = |options: &Value| {
        let all = options.as_array().unwrap();
        let option = all.iter().find(|o| o["id"] == "bypass").unwrap();
        (option["category"].clone(), option["currentValue"].clone())
    };
    let set = json!({"sessionId": session, "configId": "bypass", "value": "on"});
    let changed = client.call("session/set_config_option", set).await;
    assert_eq!(
        value(&changed["result"]["configOptions"]),
        (json!("mode"), json!("on"))
    );

    let id = client
        .request("session/prompt", prompt(&session, "go"))
        .await;
    let seen = client.response(id).await;
    assert!(
        !seen
            .iter()
            .any(|m| m["method"] == "session/request_permission")
    );
    assert!(home.ws().join("ran").exists());
    let id = client
        .request("session/prompt", prompt(&session, "remove"))
        .await;
    let seen = client.response(id).await;
    assert!(
        seen.iter()
            .any(|m| m["params"]["update"]["status"] == "failed")
    );
    assert!(
        home.ws().join("ran").exists(),
        "a written deny still applies"
    );

    // Switched off by another client: this one is told.
    let mut second = home.client();
    second
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    second
        .open("session/resume", json!({"sessionId": session}))
        .await;
    second
        .call(
            "session/set_config_option",
            json!({"sessionId": session, "configId": "bypass", "value": "off"}),
        )
        .await;
    let told = client.until(|m| update(m) == "config_option_update").await;
    let options = &told.last().unwrap()["params"]["update"]["configOptions"];
    assert_eq!(value(options), (json!("mode"), json!("off")));
    second.leave().await;

    client.leave().await;
}

fn allow(id: &Value) -> Value {
    json!({"id": id, "result": {"outcome": {"outcome": "selected", "optionId": "allow_once"}}})
}

async fn second_client(home: &Home, session: &str) -> Client {
    let mut second = home.client();
    second
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    second
        .open("session/resume", json!({"sessionId": session}))
        .await;
    second
}

async fn cancel(client: &mut Client, session: &str) {
    client
        .send(json!({"method": "session/cancel", "params": {"sessionId": session}}))
        .await;
}

#[tokio::test]
async fn only_an_explicit_selection_of_an_offered_option_grants() {
    let selected = json!({"outcome": {"outcome": "selected", "optionId": "allow_once"}});
    let bad = [
        json!({"result": {"outcome": {"outcome": "cancelled", "optionId": "allow_once"}}}),
        json!({"result": {"optionId": "allow_once"}}),
        json!({"result": {"outcome": {"outcome": "selected", "optionId": "allow_forever"}}}),
        json!({"result": selected, "error": {"code": 1, "message": "no"}}),
        json!({"jsonrpc": "1.0", "result": selected}),
    ];
    for reply in bad {
        let home = Home::scripted(vec![bash("touch ran"), text_response("ok")]).await;
        let (mut client, session) = home.session(json!({})).await;
        let id = client
            .request("session/prompt", prompt(&session, "go"))
            .await;
        let ask = client
            .requested("session/request_permission")
            .await
            .pop()
            .unwrap();
        let mut message = reply.clone();
        message["id"] = ask["id"].clone();
        if message["jsonrpc"].is_null() {
            message["jsonrpc"] = json!("2.0");
        }
        client.raw(message.to_string().as_bytes()).await;
        client.response(id).await;
        // A second answer to the same request changes nothing either.
        client.send(allow(&ask["id"])).await;
        client.call("session/list", json!({})).await;
        assert!(!home.ws().join("ran").exists(), "granted by {reply}");
        client.leave().await;
    }
}

#[tokio::test]
async fn a_form_answer_outside_the_offer_is_not_sent() {
    let ask = http_sse(&sse_body(&[&tool_call_chunk(
        "call-1",
        "ask",
        &json!({"question": "Which?", "options": [{"label": "red"}, {"label": "blue"}]}),
    )]));
    for content in [
        json!({"answer": ["blue"]}),
        json!({"answer": "blue", "custom": 7}),
    ] {
        let home = Home::scripted(vec![ask.clone(), text_response("taken")]).await;
        let (mut client, session) = home.session(json!({"elicitation": {"form": {}}})).await;
        let id = client
            .request("session/prompt", prompt(&session, "go"))
            .await;
        let form = client.requested("elicitation/create").await.pop().unwrap();
        client
            .send(json!({"id": form["id"], "result": {"action": "accept", "content": content}}))
            .await;
        let seen = client.response(id).await;
        let text = said(&seen, "agent_message_chunk");
        assert!(text.contains("still waits"), "{content}: {text}");
        client.leave().await;
    }
}

#[tokio::test]
async fn answering_a_subagent_permission_leaves_the_prompt_to_end() {
    let mut provider = spawn_streaming_provider().await;
    let home = Home::new(&provider.url);
    let (mut client, session) = home.session(json!({})).await;
    let id = client
        .request("session/prompt", prompt(&session, "delegate"))
        .await;
    let mut pending = Vec::new();
    let call = |name: &str, args: Value| tool_call_chunk("call-1", name, &args);
    let (_, parent) = provider.requests.recv().await.unwrap();
    parent
        .send(call("task", json!({"agent": "mousse", "prompt": "CHILD"})))
        .unwrap();
    drop(parent);
    let (_, child) = common::sse::request_matching(&mut provider.requests, &mut pending, |b| {
        b.contains("CHILD") && !b.contains("delegate")
    })
    .await;
    child
        .send(call("bash", json!({"command": "touch child"})))
        .unwrap();
    drop(child);
    let (_, parent) = common::sse::request_matching(&mut provider.requests, &mut pending, |b| {
        b.contains("delegate")
    })
    .await;
    let ask = client
        .requested("session/request_permission")
        .await
        .pop()
        .unwrap();
    client.send(allow(&ask["id"])).await;
    common::server::wait_for("the child ran", || home.ws().join("child").exists()).await;
    parent.send(text_chunk("parent done")).unwrap();
    drop(parent);
    let seen = client.response(id).await;
    assert_eq!(seen.last().unwrap()["result"]["stopReason"], "end_turn");
    client.leave().await;
}

#[tokio::test]
async fn cancel_and_close_touch_only_this_clients_own_prompt() {
    let mut provider = spawn_streaming_provider().await;
    let home = Home::new(&provider.url);
    let (mut client, session) = home.session(json!({})).await;
    let id = client
        .request("session/prompt", prompt(&session, "go"))
        .await;
    let (_, answer) = provider.requests.recv().await.unwrap();
    let mut other = second_client(&home, &session).await;
    cancel(&mut other, &session).await;
    other
        .call("session/close", json!({"sessionId": session}))
        .await;
    answer.send(text_chunk("whole")).unwrap();
    drop(answer);
    let seen = client.response(id).await;
    assert_eq!(seen.last().unwrap()["result"]["stopReason"], "end_turn");
    assert_eq!(said(&seen, "agent_message_chunk"), "whole");
    client.leave().await;
    other.leave().await;
}

#[tokio::test]
async fn cancel_withdraws_the_permission_and_keeps_the_session_and_its_bypass() {
    let home = Home::scripted(vec![
        bash("touch ran"),
        bash("touch begun; sleep 60"),
        text_response("next"),
    ])
    .await;
    let (mut client, session) = home.session(json!({})).await;
    let id = client
        .request("session/prompt", prompt(&session, "ask"))
        .await;
    let ask = client
        .requested("session/request_permission")
        .await
        .pop()
        .unwrap();
    cancel(&mut client, &session).await;
    let seen = client.response(id).await;
    assert_eq!(seen.last().unwrap()["result"]["stopReason"], "cancelled");
    assert!(
        seen.iter()
            .any(|m| m["method"] == "$/cancel_request" && m["params"]["requestId"] == ask["id"])
    );

    let set = json!({"sessionId": session, "configId": "bypass", "value": "on"});
    client.call("session/set_config_option", set).await;
    let id = client
        .request("session/prompt", prompt(&session, "sleep"))
        .await;
    common::server::wait_for("the command started", || home.ws().join("begun").exists()).await;
    cancel(&mut client, &session).await;
    let seen = client.response(id).await;
    assert_eq!(seen.last().unwrap()["result"]["stopReason"], "cancelled");
    let id = client
        .request("session/prompt", prompt(&session, "again"))
        .await;
    let seen = client.response(id).await;
    assert_eq!(said(&seen, "agent_message_chunk"), "next");
    assert!(
        !seen.iter().any(|m| {
            let options = &m["params"]["update"]["configOptions"];
            options.to_string().contains(r#""currentValue":"off""#)
        }),
        "bypass stays on"
    );
    assert!(!home.ws().join("ran").exists());
    client.leave().await;
}

#[tokio::test]
async fn a_restarted_server_is_found_again_and_no_prompt_is_sent_twice() {
    let mut provider = spawn_streaming_provider().await;
    let home = Home::new(&provider.url);
    let (mut client, session) = home.session(json!({})).await;
    let id = client
        .request("session/prompt", prompt(&session, "first"))
        .await;
    let _held = provider.requests.recv().await.unwrap();
    home._guard.kill();
    let lost = client.response(id).await.pop().unwrap();
    assert!(
        lost["error"]["message"]
            .as_str()
            .unwrap()
            .contains("unknown"),
        "{lost}"
    );

    let id = client
        .request("session/prompt", prompt(&session, "second"))
        .await;
    let (body, answer) = provider.requests.recv().await.unwrap();
    let sent_again = body.matches("\"content\":\"first\"").count();
    assert!(sent_again <= 1, "{body}");
    answer.send(text_chunk("back")).unwrap();
    drop(answer);
    let seen = client.response(id).await;
    assert_eq!(said(&seen, "agent_message_chunk"), "back", "{seen:?}");
    client.leave().await;
}

#[tokio::test]
async fn a_client_that_reads_nothing_is_made_to_wait() {
    let home = Home::scripted(vec![]).await;
    let mut client = home.client();
    let junk = b"x\n".repeat(512 * 1024);
    let input = client.input.as_mut().unwrap();
    // The flush counts: on Windows tokio holds this much itself before the pipe refuses it.
    let taken = tokio::time::timeout(Duration::from_secs(5), async {
        input.write_all(&junk).await?;
        input.flush().await
    })
    .await;
    assert!(
        taken.is_err(),
        "every line was taken in with nothing read back"
    );
}

#[tokio::test]
async fn a_bad_envelope_and_a_second_initialize_are_refused() {
    let home = Home::scripted(vec![]).await;
    let mut client = home.client();
    client
        .raw(br#"{"id": 90, "method": "initialize", "params": {"protocolVersion": 1}}"#)
        .await;
    assert_eq!(client.read().await["error"]["code"], -32600);
    for id in ["{}", "1.5", "true", "9223372036854775808"] {
        let line = format!(r#"{{"jsonrpc":"2.0","id":{id},"method":"session/list"}}"#);
        client.raw(line.as_bytes()).await;
        let refused = client.read().await;
        assert_eq!(refused["error"]["code"], -32600, "{id}");
        assert!(refused["id"].is_null());
    }
    let version = json!({"protocolVersion": 1});
    let first = client.call("initialize", version.clone()).await;
    assert!(first["result"].is_object());
    let again = client.call("initialize", version).await;
    assert_eq!(again["error"]["code"], -32600);
    client.leave().await;
}

#[tokio::test]
async fn under_bypass_the_floor_still_asks_and_a_written_loop_deny_still_refuses() {
    use withnav::permission::rules::{Effect, RuleOrigin, RuleScope};
    let mut provider = spawn_streaming_provider().await;
    let home = Home::new(&provider.url);
    let config = home.env.root.join("config/withnav/config.json");
    let written = std::fs::read(&config).unwrap();
    let (mut client, session) = home.session(json!({})).await;
    let set = json!({"sessionId": session, "configId": "bypass", "value": "on"});
    client.call("session/set_config_option", set).await;
    let id = client
        .request("session/prompt", prompt(&session, "floor"))
        .await;
    let (_, answer) = provider.requests.recv().await.unwrap();
    // Forward slashes: bash would take a backslash for an escape and write another file.
    let command = format!("echo x >> {}", plain(&config).replace('\\', "/"));
    answer
        .send(tool_call_chunk(
            "call-1",
            "bash",
            &json!({"command": command}),
        ))
        .unwrap();
    drop(answer);
    let ask = client
        .requested("session/request_permission")
        .await
        .pop()
        .unwrap();
    assert!(
        ask["params"]["toolCall"]["title"]
            .as_str()
            .unwrap()
            .contains("config.json")
    );
    assert_eq!(std::fs::read(&config).unwrap(), written);
    cancel(&mut client, &session).await;
    client.response(id).await;
    client.leave().await;

    // The loop check asks nothing under bypass; only a written `doom_loop` deny stops it.
    let same = bash("echo x >> loop");
    let home = Home::scripted(vec![
        same.clone(),
        same.clone(),
        same,
        text_response("done"),
    ])
    .await;
    withnav::permission::store::PermissionStore::open(home.env.root.join("data/withnav"))
        .unwrap()
        .add(
            "doom_loop",
            "*",
            Effect::Deny,
            RuleScope::Global,
            RuleOrigin::Manual,
        )
        .unwrap();
    let (mut client, session) = home.session(json!({})).await;
    let set = json!({"sessionId": session, "configId": "bypass", "value": "on"});
    client.call("session/set_config_option", set).await;
    let id = client
        .request("session/prompt", prompt(&session, "loop"))
        .await;
    let seen = client.response(id).await;
    assert!(
        !seen
            .iter()
            .any(|m| m["method"] == "session/request_permission")
    );
    let ran = std::fs::read_to_string(home.ws().join("loop")).unwrap();
    assert_eq!(ran, "x\nx\n", "the third identical call is refused");
    client.leave().await;
}

#[tokio::test]
async fn an_expired_permission_is_not_asked_again() {
    let home = Home::scripted(vec![bash("touch ran")]).await;
    let (mut client, session) = home.session(json!({})).await;
    client
        .request("session/prompt", prompt(&session, "go"))
        .await;
    client.requested("session/request_permission").await;
    let owner: Value = serde_json::from_slice(
        &std::fs::read(home.env.root.join("data/withnav/server/owner.json")).unwrap(),
    )
    .unwrap();
    reqwest::Client::new()
        .post(format!(
            "http://127.0.0.1:{}/v1/sessions/{session}/stop",
            owner["port"]
        ))
        .bearer_auth(owner["token"].as_str().unwrap())
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    client.leave().await;

    let mut back = home.client();
    back.call("initialize", json!({"protocolVersion": 1})).await;
    back.open("session/load", json!({"sessionId": session}))
        .await;
    back.until(|m| update(m) == "available_commands_update")
        .await;
    let listed = back.request("session/list", json!({})).await;
    let rest = back.response(listed).await;
    assert!(
        !rest
            .iter()
            .any(|m| m["method"] == "session/request_permission"),
        "{rest:?}"
    );
    back.leave().await;
}

#[tokio::test]
async fn what_happened_while_the_stream_was_lost_is_shown_on_rejoining() {
    let home = Home::scripted(vec![text_response("missed"), text_response("mine")]).await;
    let (mut client, session) = home.session(json!({})).await;
    let owner: Value = serde_json::from_slice(
        &std::fs::read(home.env.root.join("data/withnav/server/owner.json")).unwrap(),
    )
    .unwrap();
    reqwest::Client::new()
        .post(format!(
            "http://127.0.0.1:{}/v1/sessions/{session}/stop",
            owner["port"]
        ))
        .bearer_auth(owner["token"].as_str().unwrap())
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let mut other = second_client(&home, &session).await;
    let id = other
        .request("session/prompt", prompt(&session, "theirs"))
        .await;
    other.response(id).await;
    let id = client
        .request("session/prompt", prompt(&session, "ours"))
        .await;
    let seen = client.response(id).await;
    assert_eq!(said(&seen, "user_message_chunk"), "theirs");
    assert_eq!(said(&seen, "agent_message_chunk"), "missedmine");
    client.leave().await;
    other.leave().await;
}

fn record(home: &Home) -> Value {
    let path = home.env.root.join("data/withnav/server/owner.json");
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

/// A request to the server itself, as another of its clients.
async fn post(home: &Home, path: &str, body: Value) -> Value {
    let owner = record(home);
    reqwest::Client::new()
        .post(format!("http://127.0.0.1:{}{path}", owner["port"]))
        .bearer_auth(owner["token"].as_str().unwrap())
        .json(&body)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap()
}

#[tokio::test]
async fn a_cancel_that_names_a_finished_turn_leaves_the_running_one() {
    let mut provider = spawn_streaming_provider().await;
    let home = Home::new(&provider.url);
    let (mut client, session) = home.session(json!({})).await;
    let old = post(
        &home,
        &format!("/v1/sessions/{session}/messages"),
        common::server::text_message("one"),
    )
    .await;
    let (_, answer) = provider.requests.recv().await.unwrap();
    answer.send(text_chunk("1")).unwrap();
    drop(answer);
    client.until(|m| update(m) == "agent_message_chunk").await;

    let id = client
        .request("session/prompt", prompt(&session, "two"))
        .await;
    let (_, answer) = provider.requests.recv().await.unwrap();
    post(
        &home,
        &format!("/v1/sessions/{session}/cancel"),
        json!({"command_id": old["command_id"]}),
    )
    .await;
    answer.send(text_chunk("2")).unwrap();
    drop(answer);
    let seen = client.response(id).await;
    assert_eq!(seen.last().unwrap()["result"]["stopReason"], "end_turn");
    client.leave().await;
}

#[tokio::test]
async fn cancel_settles_the_permission_of_a_child_agent() {
    let mut provider = spawn_streaming_provider().await;
    let home = Home::new(&provider.url);
    let (mut client, session) = home.session(json!({})).await;
    let id = client
        .request("session/prompt", prompt(&session, "delegate"))
        .await;
    let mut pending = Vec::new();
    let call = |name: &str, args: Value| tool_call_chunk("call-1", name, &args);
    let (_, parent) = provider.requests.recv().await.unwrap();
    parent
        .send(call("task", json!({"agent": "mousse", "prompt": "CHILD"})))
        .unwrap();
    drop(parent);
    let (_, child) = common::sse::request_matching(&mut provider.requests, &mut pending, |b| {
        b.contains("CHILD") && !b.contains("delegate")
    })
    .await;
    child
        .send(call("bash", json!({"command": "touch child"})))
        .unwrap();
    drop(child);
    let ask = client
        .requested("session/request_permission")
        .await
        .pop()
        .unwrap();
    cancel(&mut client, &session).await;
    let seen = client.response(id).await;
    assert_eq!(seen.last().unwrap()["result"]["stopReason"], "cancelled");
    if !seen.iter().any(|m| m["method"] == "$/cancel_request") {
        client
            .until(|m| m["method"] == "$/cancel_request" && m["params"]["requestId"] == ask["id"])
            .await;
    }
    // The child ends as a stopped one does, and nothing calls the model again.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let owner = record(&home);
    let listed: Value = reqwest::Client::new()
        .get(format!("http://127.0.0.1:{}/v1/sessions", owner["port"]))
        .query(&[("workspace", home.ws().to_str().unwrap())])
        .bearer_auth(owner["token"].as_str().unwrap())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let child = listed["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| !s["parent_session_id"].is_null())
        .unwrap();
    assert_eq!(child["child_status"], "stopped", "{child}");
    let mut calls = 0;
    while provider.requests.try_recv().is_ok() {
        calls += 1;
    }
    assert!(calls <= 1, "only the cancelled turn's own request: {calls}");
    client.leave().await;
}

#[tokio::test]
async fn a_queued_prompt_cancelled_or_closed_never_runs() {
    let mut provider = spawn_streaming_provider().await;
    let home = Home::new(&provider.url);
    let (mut client, session) = home.session(json!({})).await;
    let running = client
        .request("session/prompt", prompt(&session, "first"))
        .await;
    let (_, answer) = provider.requests.recv().await.unwrap();
    let mut other = second_client(&home, &session).await;
    let queued = other
        .request("session/prompt", prompt(&session, "WITHDRAWN-A"))
        .await;
    cancel(&mut other, &session).await;
    let seen = other.response(queued).await;
    assert_eq!(seen.last().unwrap()["result"]["stopReason"], "cancelled");
    let queued = other
        .request("session/prompt", prompt(&session, "WITHDRAWN-B"))
        .await;
    other
        .request("session/close", json!({"sessionId": session}))
        .await;
    let seen = other.response(queued).await;
    assert_eq!(seen.last().unwrap()["result"]["stopReason"], "cancelled");
    answer.send(text_chunk("1")).unwrap();
    drop(answer);
    client.response(running).await;
    let id = client
        .request("session/prompt", prompt(&session, "last"))
        .await;
    let (body, answer) = provider.requests.recv().await.unwrap();
    assert!(
        body.contains("last") && !body.contains("WITHDRAWN"),
        "{body}"
    );
    drop(answer);
    client.response(id).await;
    client.leave().await;
    other.leave().await;
}

#[tokio::test]
async fn a_prompt_already_started_with_another_message_is_not_said_cancelled() {
    let mut provider = spawn_streaming_provider().await;
    let home = Home::new(&provider.url);
    let (mut client, session) = home.session(json!({})).await;
    let messages = format!("/v1/sessions/{session}/messages");
    post(&home, &messages, common::server::text_message("busy")).await;
    let (_, answer) = provider.requests.recv().await.unwrap();
    let id = client
        .request("session/prompt", prompt(&session, "MINE"))
        .await;
    // Answered once the server took the prompt: theirs is queued behind it.
    client
        .until(|m| update(m) == "user_message_chunk" || update(m) == "usage_update")
        .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    post(&home, &messages, common::server::text_message("THEIRS")).await;
    drop(answer);
    let (body, answer) = provider.requests.recv().await.unwrap();
    assert!(body.contains("MINE") && body.contains("THEIRS"), "{body}");
    cancel(&mut client, &session).await;
    client
        .until(|m| said(std::slice::from_ref(m), "agent_message_chunk").contains("Not cancelled"))
        .await;
    answer.send(text_chunk("both")).unwrap();
    drop(answer);
    let seen = client.response(id).await;
    assert_eq!(seen.last().unwrap()["result"]["stopReason"], "end_turn");
    client.leave().await;
}

/// Stands between `nav acp` and the server, to fail the event stream on demand.
struct Proxy {
    /// 0 forwards; 1 closes every event stream at once; 2 refuses it for good;
    /// 3 and 5 let a permission answer settle the permission and tell the client
    /// it was stale, or already started; 4 refuses a cancel request; 6 refuses a
    /// permission answer.
    mode: std::sync::Arc<tokio::sync::watch::Sender<u8>>,
    task: tokio::task::JoinHandle<()>,
    real: Vec<u8>,
}

impl Proxy {
    /// Takes the server's place in its own record.
    async fn install(home: &Home) -> Self {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let path = home.env.root.join("data/withnav/server/owner.json");
        let real = std::fs::read(&path).unwrap();
        let mut record = record(home);
        let port = record["port"].as_u64().unwrap() as u16;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let own = listener.local_addr().unwrap().port();
        record["port"] = json!(own);
        std::fs::write(&path, record.to_string()).unwrap();
        let mode = std::sync::Arc::new(tokio::sync::watch::channel(0u8).0);
        let watched = mode.clone();
        let task = tokio::spawn(async move {
            let mut streams = tokio::task::JoinSet::new();
            while let Ok((mut inbound, _)) = listener.accept().await {
                let mut mode = watched.subscribe();
                streams.spawn(async move {
                    let mut head = Vec::new();
                    let mut byte = [0u8; 1];
                    while !head.ends_with(b"\r\n\r\n") {
                        if inbound.read_exact(&mut byte).await.is_err() {
                            return;
                        }
                        head.push(byte[0]);
                    }
                    let head = String::from_utf8(head).unwrap();
                    let request = head.lines().next().unwrap_or_default().to_string();
                    let events = request.contains("/events");
                    let mut mode_now = *mode.borrow();
                    if !events
                        && (mode_now == 4 && request.contains("/cancel")
                            || mode_now == 6 && request.contains("/permissions/"))
                    {
                        let text = "HTTP/1.1 503 Service Unavailable\r\nconnection: close\r\ncontent-length: 0\r\n\r\n";
                        let _ = inbound.write_all(text.as_bytes()).await;
                        return;
                    }
                    if !events && matches!(mode_now, 3 | 5) && request.contains("/permissions/") {
                        let length = head
                            .lines()
                            .find_map(|line| {
                                let (name, value) = line.split_once(':')?;
                                name.eq_ignore_ascii_case("content-length")
                                    .then(|| value.trim().parse::<usize>().ok())
                                    .flatten()
                            })
                            .unwrap_or(0);
                        let mut body = vec![0u8; length];
                        if inbound.read_exact(&mut body).await.is_err() {
                            return;
                        }
                        let mut outbound =
                            tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
                        let forwarded = head
                            .replace(&format!(":{own}\r\n"), &format!(":{port}\r\n"))
                            .replacen("\r\n", "\r\nconnection: close\r\n", 1);
                        outbound.write_all(forwarded.as_bytes()).await.unwrap();
                        outbound.write_all(&body).await.unwrap();
                        let mut settled = Vec::new();
                        let _ = outbound.read_to_end(&mut settled).await;
                        let reply = if mode_now == 3 {
                            r#"{"reason":"permission_stale"}"#
                        } else {
                            r#"{"reason":"permission_already_started"}"#
                        };
                        let text = format!(
                            "HTTP/1.1 409 Conflict\r\ncontent-type: application/json\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{reply}",
                            reply.len()
                        );
                        let _ = inbound.write_all(text.as_bytes()).await;
                        return;
                    }
                    mode_now = *mode.borrow();
                    let answer = match mode_now {
                        1 => "200 OK\r\ncontent-type: text/event-stream",
                        _ => "401 Unauthorized",
                    };
                    if events && matches!(mode_now, 1 | 2) {
                        let text = format!(
                            "HTTP/1.1 {answer}\r\nconnection: close\r\ncontent-length: 0\r\n\r\n"
                        );
                        let _ = inbound.write_all(text.as_bytes()).await;
                        return;
                    }
                    let head = head
                        .replace(&format!(":{own}\r\n"), &format!(":{port}\r\n"))
                        .replacen("\r\n", "\r\nconnection: close\r\n", 1);
                    let mut outbound = tokio::net::TcpStream::connect(("127.0.0.1", port))
                        .await
                        .unwrap();
                    outbound.write_all(head.as_bytes()).await.unwrap();
                    let copy = tokio::io::copy_bidirectional(&mut inbound, &mut outbound);
                    if events {
                        tokio::select! {
                            _ = copy => {}
                            _ = mode.wait_for(|mode| matches!(*mode, 1 | 2)) => {}
                        }
                    } else {
                        let _ = copy.await;
                    }
                });
            }
        });
        Self { mode, task, real }
    }

    /// Gone, and the record names the server again.
    fn remove(&self, home: &Home) {
        self.task.abort();
        let path = home.env.root.join("data/withnav/server/owner.json");
        std::fs::write(path, &self.real).unwrap();
    }
}

#[tokio::test]
async fn a_history_that_cannot_be_replayed_fails_every_waiting_request() {
    let home = Home::scripted(vec![text_response("one")]).await;
    let (mut client, session) = home.session(json!({})).await;
    let id = client
        .request("session/prompt", prompt(&session, "a"))
        .await;
    client.response(id).await;
    client.leave().await;
    let proxy = Proxy::install(&home).await;
    proxy.mode.send_replace(1);
    let mut client = home.client();
    client
        .call("initialize", json!({"protocolVersion": 1}))
        .await;
    let load = client
        .request(
            "session/load",
            json!({"sessionId": session, "cwd": home.ws(), "mcpServers": []}),
        )
        .await;
    let queued = client
        .request("session/prompt", prompt(&session, "b"))
        .await;
    let mut seen = client.response(load).await;
    assert_eq!(seen.last().unwrap()["error"]["code"], -32603);
    seen.extend(client.response(queued).await);
    assert!(seen.last().unwrap()["error"].is_object());
    client.leave().await;
    proxy.remove(&home);
}

#[tokio::test]
async fn a_refused_stream_makes_the_next_request_look_for_the_server_again() {
    let home = Home::scripted(vec![text_response("found")]).await;
    // A first client starts the server, so that the proxy can take its place.
    let (first, _) = home.session(json!({})).await;
    first.leave().await;
    let proxy = Proxy::install(&home).await;
    let (mut client, session) = home.session(json!({})).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    proxy.mode.send_replace(2);
    tokio::time::sleep(Duration::from_secs(1)).await;
    proxy.remove(&home);
    let id = client
        .request("session/prompt", prompt(&session, "a"))
        .await;
    let seen = client.response(id).await;
    assert_eq!(said(&seen, "agent_message_chunk"), "found", "{seen:?}");
    client.leave().await;
}

/// Another client, or the review, settled the permission just before this answer reached nav: the
/// editor is told so, and its prompt still ends with the turn, after the agent's answer.
#[tokio::test]
async fn a_permission_settled_elsewhere_is_told_and_the_prompt_ends_with_its_turn() {
    for (mode, told) in [(3, "settled elsewhere"), (5, "already allowed")] {
        let home = Home::scripted(vec![bash("touch ran"), text_response("all done")]).await;
        let (first, _) = home.session(json!({})).await;
        first.leave().await;
        let proxy = Proxy::install(&home).await;
        proxy.mode.send_replace(mode);
        let (mut client, session) = home.session(json!({})).await;
        let id = client
            .request("session/prompt", prompt(&session, "go"))
            .await;
        let ask = client
            .requested("session/request_permission")
            .await
            .pop()
            .unwrap();
        client.send(allow(&ask["id"])).await;
        let seen = client.response(id).await;
        let text = said(&seen, "agent_message_chunk");
        assert!(text.contains(told), "{text}");
        assert!(
            text.ends_with("all done"),
            "the prompt ended before its turn: {text:?}"
        );
        assert_eq!(seen.last().unwrap()["result"]["stopReason"], "end_turn");
        assert!(home.ws().join("ran").exists());
        client.leave().await;
        proxy.remove(&home);
    }
}

/// An answer nav could not take: the editor is told that the permission still waits, and its
/// prompt ends instead of waiting for an answer nobody can give there any more.
#[tokio::test]
async fn a_permission_answer_that_fails_ends_the_prompt_and_the_call_does_not_run() {
    let home = Home::scripted(vec![bash("touch ran"), text_response("ok")]).await;
    let (first, _) = home.session(json!({})).await;
    first.leave().await;
    let proxy = Proxy::install(&home).await;
    proxy.mode.send_replace(6);
    let (mut client, session) = home.session(json!({})).await;
    let id = client
        .request("session/prompt", prompt(&session, "go"))
        .await;
    let ask = client
        .requested("session/request_permission")
        .await
        .pop()
        .unwrap();
    client.send(allow(&ask["id"])).await;
    let seen = client.response(id).await;
    let text = said(&seen, "agent_message_chunk");
    assert!(text.contains("still waits in nav"), "{text}");
    assert_eq!(seen.last().unwrap()["result"]["stopReason"], "end_turn");
    assert!(!home.ws().join("ran").exists());
    client.leave().await;
    proxy.remove(&home);
}

/// The server cannot be reached when the editor cancels: the editor is told
/// the cancel did not happen instead of silence.
#[tokio::test]
async fn a_cancel_that_cannot_reach_the_server_is_told_to_the_editor() {
    let mut provider = spawn_streaming_provider().await;
    let home = Home::new(&provider.url);
    let (first, _) = home.session(json!({})).await;
    first.leave().await;
    let proxy = Proxy::install(&home).await;
    let (mut client, session) = home.session(json!({})).await;
    let id = client
        .request("session/prompt", prompt(&session, "hello"))
        .await;
    let (_, answer) = provider.requests.recv().await.unwrap();
    proxy.mode.send_replace(4);
    cancel(&mut client, &session).await;
    let told = client
        .until(|m| said(std::slice::from_ref(m), "agent_message_chunk").contains("Not cancelled"))
        .await;
    assert!(!told.is_empty());
    proxy.mode.send_replace(0);
    answer.send(text_chunk("finished")).unwrap();
    drop(answer);
    let seen = client.response(id).await;
    assert_eq!(seen.last().unwrap()["result"]["stopReason"], "end_turn");
    client.leave().await;
    proxy.remove(&home);
}
