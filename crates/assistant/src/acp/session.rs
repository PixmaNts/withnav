//! One conversation with the agent over an open [`Link`].

use std::time::Duration;

use serde_json::{Value, json};
use tokio::task::JoinSet;
use tokio::time::Instant;
use withnav_harness::mcp::{redact, redact_value};

use super::link::Link;
use super::mode::{Modes, is_bypass};
use super::{End, Mode, PermissionOption, PermissionRequest, ToolUse, Work};

const PROTOCOL_VERSION: u64 = 1;
/// The code of a request refused until someone signs in.
const AUTH_REQUIRED: i64 = -32000;
const METHOD_NOT_FOUND: i64 = -32601;
/// Longest the agent may take to end a turn it was asked to cancel.
const CANCEL_GRACE: Duration = Duration::from_secs(5);
const MAX_ANSWER_BYTES: usize = 256 * 1024;
const MAX_TOOLS: usize = 100;
const MAX_TEXT_CHARS: usize = 200;
/// Permission questions waiting at once; past it they are refused.
const MAX_ASKS: usize = 16;
const MAX_OPTIONS: usize = 16;

/// Why a request of ours got no result.
pub(super) enum Failure {
    /// The agent answered with an error.
    Agent { code: i64, message: String },
    /// The link is over.
    Link(String),
}

impl Failure {
    pub fn sign_in(&self) -> bool {
        matches!(self, Self::Agent { code, .. } if *code == AUTH_REQUIRED)
    }

    pub fn why(self) -> String {
        match self {
            Self::Agent { message, .. } => format!("the agent answered with an error: {message}"),
            Self::Link(why) => why,
        }
    }
}

/// What a message of the agent asks of the caller; the rest is handled on reading.
enum Incoming {
    Response(u64, Result<Value, Failure>),
    Permission(Value, Value),
    Handled,
}

pub(super) struct Session {
    pub link: Link,
    next_id: u64,
    id: Option<String>,
    /// The prompt is sent: what the agent says from now on is its answer.
    prompted: bool,
    pub modes: Modes,
    pub mode_note: Option<String>,
    pub agent_name: Option<String>,
    pub agent_version: Option<String>,
    pub answer: String,
    pub tools: Vec<ToolUse>,
    pub truncated: bool,
}

/// The questions being answered: the task, the agent's request id and the options of each.
#[derive(Default)]
struct Asks {
    tasks: JoinSet<Option<String>>,
    open: Vec<(tokio::task::Id, Value, Vec<PermissionOption>)>,
}

impl Session {
    pub fn new(link: Link) -> Self {
        Self {
            link,
            next_id: 0,
            id: None,
            prompted: false,
            modes: Modes::default(),
            mode_note: None,
            agent_name: None,
            agent_version: None,
            answer: String::new(),
            tools: Vec::new(),
            truncated: false,
        }
    }

    fn clean(&self, text: &str) -> String {
        short(&redact(text, &self.link.secrets))
    }

    fn request(&mut self, method: &str, params: Value) -> Result<u64, String> {
        self.next_id += 1;
        let id = self.next_id;
        self.link
            .send(json!({"id": id, "method": method, "params": params}))?;
        Ok(id)
    }

    /// A request answered before the prompt: nothing is granted while it waits.
    async fn call(&mut self, method: &str, params: Value) -> Result<Value, Failure> {
        let sent = self.request(method, params).map_err(Failure::Link)?;
        loop {
            let message = self.link.recv().await.map_err(Failure::Link)?;
            match self.incoming(message) {
                Incoming::Response(id, result) if id == sent => return result,
                Incoming::Permission(id, _) => self.decide(id, None),
                _ => {}
            }
        }
    }

    /// `initialize` and `session/new`.
    pub async fn open(&mut self, cwd: &std::path::Path) -> Result<(), Failure> {
        let hello = self
            .call(
                "initialize",
                json!({
                    "protocolVersion": PROTOCOL_VERSION,
                    "clientCapabilities": {
                        "fs": {"readTextFile": false, "writeTextFile": false},
                        "terminal": false,
                    },
                    "clientInfo": {"name": "bosco", "version": env!("CARGO_PKG_VERSION")},
                }),
            )
            .await?;
        if hello["protocolVersion"] != PROTOCOL_VERSION {
            return Err(Failure::Link(
                "the agent does not speak version 1 of the protocol".into(),
            ));
        }
        self.agent_name = hello["agentInfo"]["name"].as_str().map(|s| self.clean(s));
        self.agent_version = hello["agentInfo"]["version"]
            .as_str()
            .map(|s| self.clean(s));
        let opened = self
            .call("session/new", json!({"cwd": cwd, "mcpServers": []}))
            .await?;
        let id = opened["sessionId"]
            .as_str()
            .ok_or_else(|| Failure::Link("the agent gave no session id".into()))?;
        self.id = Some(id.into());
        self.modes.read(&opened);
        Ok(())
    }

    /// Takes the wanted mode, or notes why the agent keeps its own.
    pub async fn set_mode(&mut self, wanted: &Mode) -> Result<(), Failure> {
        let (name, choice) = match wanted {
            Mode::Own => return Ok(()),
            Mode::Bypass => (
                "bypass",
                self.modes.choices().into_iter().find(|c| is_bypass(&c.id)),
            ),
            Mode::Named(name) => (
                name.as_str(),
                self.modes.choices().into_iter().find(|c| &c.id == name),
            ),
        };
        let Some(choice) = choice else {
            self.mode_note = Some(format!(
                "{name} is not offered by this agent, which keeps its own mode"
            ));
            return Ok(());
        };
        if self.modes.current().as_ref() == Some(&choice.id) {
            return Ok(());
        }
        let session = self.id.clone();
        let done = match &choice.option {
            Some((config, value)) => {
                let params = json!({"sessionId": session, "configId": config, "value": value});
                self.call("session/set_config_option", params)
                    .await
                    .map(|result| self.modes.read(&result))
            }
            None => {
                let params = json!({"sessionId": session, "modeId": choice.id});
                self.call("session/set_mode", params)
                    .await
                    .map(|_| self.modes.set_current(&json!(choice.id)))
            }
        };
        match done {
            Err(Failure::Agent { message, .. }) => {
                self.mode_note = Some(format!(
                    "switching to {name} failed, the agent keeps its own mode: {}",
                    self.clean(&message)
                ));
                Ok(())
            }
            other => other,
        }
    }

    /// Sends the prompt and follows the turn to its end.
    pub async fn prompt<H, F>(&mut self, work: &Work, permission: &H) -> End
    where
        H: Fn(PermissionRequest) -> F,
        F: Future<Output = Option<String>> + Send + 'static,
    {
        let params = json!({
            "sessionId": self.id,
            "prompt": [{"type": "text", "text": work.prompt}],
        });
        let sent = match self.request("session/prompt", params) {
            Ok(sent) => sent,
            Err(why) => return End::NotStarted { why },
        };
        self.prompted = true;
        let mut asks = Asks::default();
        let mut left = work.deadline;
        // Set once a cancel is sent: how the turn then ends, and until when it may take.
        let mut stopping: Option<(bool, Instant)> = None;
        loop {
            let working = stopping.is_none() && asks.open.is_empty();
            let started = Instant::now();
            let until = stopping.map_or(started, |(_, until)| until);
            let stop = tokio::select! {
                message = self.link.recv() => {
                    let message = match message {
                        Ok(message) => message,
                        Err(why) => match stopping {
                            Some((timed_out, _)) => return cut(timed_out, false),
                            None => return End::Unknown { why },
                        },
                    };
                    match self.incoming(message) {
                        Incoming::Response(id, result) if id == sent => match stopping {
                            Some((timed_out, _)) => return cut(timed_out, true),
                            None => return self.ended(result),
                        },
                        Incoming::Permission(id, params) => {
                            if stopping.is_some() {
                                self.decide(id, None);
                            } else {
                                self.put(&mut asks, id, params, permission);
                            }
                        }
                        _ => {}
                    }
                    None
                }
                Some(done) = asks.tasks.join_next_with_id() => {
                    // A handler that panicked chose nothing.
                    let (task, chosen) = match done {
                        Ok((task, chosen)) => (task, chosen),
                        Err(error) => (error.id(), None),
                    };
                    if let Some(index) = asks.open.iter().position(|ask| ask.0 == task) {
                        let (_, id, options) = asks.open.swap_remove(index);
                        self.decide(id, pick(&options, chosen));
                    }
                    None
                }
                _ = work.cancel.cancelled(), if stopping.is_none() => Some(false),
                _ = tokio::time::sleep(left), if working => Some(true),
                _ = tokio::time::sleep_until(until), if stopping.is_some() => {
                    return cut(stopping.is_some_and(|(timed_out, _)| timed_out), false);
                }
            };
            if working {
                left = left.saturating_sub(started.elapsed());
            }
            if let Some(timed_out) = stop {
                stopping = Some((timed_out, Instant::now() + CANCEL_GRACE));
                let params = json!({"sessionId": self.id});
                // An agent that cannot be told is killed at the end of the grace.
                let _ = self
                    .link
                    .send(json!({"method": "session/cancel", "params": params}));
                asks.tasks.abort_all();
                for (_, id, _) in asks.open.drain(..) {
                    self.decide(id, None);
                }
            }
        }
    }

    fn ended(&mut self, result: Result<Value, Failure>) -> End {
        let result = match result {
            Ok(result) => result,
            Err(failure) => {
                let why = self.clean(&failure.why());
                return End::Unknown { why };
            }
        };
        match result["stopReason"].as_str() {
            Some("end_turn") => End::Finished,
            Some("max_tokens" | "max_turn_requests") => {
                self.truncated = true;
                End::Finished
            }
            Some("refusal") => End::Refused,
            Some("cancelled") => End::Cancelled { confirmed: true },
            _ => End::Unknown {
                why: "the agent ended the turn without a known reason".into(),
            },
        }
    }

    fn put<H, F>(&mut self, asks: &mut Asks, id: Value, params: Value, permission: &H)
    where
        H: Fn(PermissionRequest) -> F,
        F: Future<Output = Option<String>> + Send + 'static,
    {
        if params["sessionId"].as_str() != self.id.as_deref() {
            return self.decide(id, None);
        }
        let options: Vec<PermissionOption> = params["options"]
            .as_array()
            .into_iter()
            .flatten()
            .take(MAX_OPTIONS)
            .filter_map(|o| {
                Some(PermissionOption {
                    id: o["optionId"].as_str()?.into(),
                    name: self.clean(o["name"].as_str().unwrap_or_default()),
                    kind: o["kind"].as_str().unwrap_or_default().into(),
                })
            })
            .collect();
        if asks.open.len() >= MAX_ASKS {
            return self.decide(id, pick(&options, None));
        }
        let request = PermissionRequest {
            call: redact_value(&params["toolCall"], &self.link.secrets),
            options: options.clone(),
        };
        // A handler that panics or is dropped chose nothing.
        let task = asks.tasks.spawn(permission(request));
        asks.open.push((task.id(), id, options));
    }

    /// Answers a permission question with `option`, or `cancelled` without one.
    fn decide(&mut self, id: Value, option: Option<String>) {
        let outcome = match option {
            Some(option) => json!({"outcome": "selected", "optionId": option}),
            None => json!({"outcome": "cancelled"}),
        };
        // A lost answer grants nothing.
        let _ = self
            .link
            .send(json!({"id": id, "result": {"outcome": outcome}}));
    }

    fn incoming(&mut self, message: Value) -> Incoming {
        let params = &message["params"];
        let id = message.get("id").cloned();
        match (message["method"].as_str(), id) {
            (Some("session/request_permission"), Some(id)) => {
                return Incoming::Permission(id, params.clone());
            }
            (Some(_), Some(id)) => {
                let error = json!({"code": METHOD_NOT_FOUND, "message": "method not found"});
                let _ = self.link.send(json!({"id": id, "error": error}));
            }
            (Some("session/update"), None)
                if params["sessionId"].as_str() == self.id.as_deref() =>
            {
                self.update(&params["update"]);
            }
            (None, Some(id)) => {
                if let Some(id) = id.as_u64() {
                    let error = &message["error"];
                    let result = if error.is_object() {
                        Err(Failure::Agent {
                            code: error["code"].as_i64().unwrap_or_default(),
                            message: short(error["message"].as_str().unwrap_or_default()),
                        })
                    } else {
                        Ok(message["result"].clone())
                    };
                    return Incoming::Response(id, result);
                }
            }
            _ => {}
        }
        Incoming::Handled
    }

    fn update(&mut self, update: &Value) {
        // Without a session yet, nothing is ours.
        if self.id.is_none() {
            return;
        }
        self.modes.update(update);
        if !self.prompted {
            return;
        }
        match update["sessionUpdate"].as_str() {
            Some("agent_message_chunk") => {
                let text = update["content"]["text"].as_str().unwrap_or_default();
                let mut end = text.len().min(MAX_ANSWER_BYTES - self.answer.len());
                while !text.is_char_boundary(end) {
                    end -= 1;
                }
                self.truncated |= end < text.len();
                self.answer.push_str(&text[..end]);
            }
            Some("tool_call" | "tool_call_update") => self.tool(update),
            _ => {}
        }
    }

    fn tool(&mut self, update: &Value) {
        let Some(id) = update["toolCallId"].as_str().map(short) else {
            return;
        };
        let index = match self.tools.iter().position(|tool| tool.id == id) {
            Some(index) => index,
            None if self.tools.len() < MAX_TOOLS => {
                self.tools.push(ToolUse {
                    id,
                    title: String::new(),
                    kind: "other".into(),
                    status: "pending".into(),
                });
                self.tools.len() - 1
            }
            None => {
                self.truncated = true;
                return;
            }
        };
        let field = |key: &str| update[key].as_str().map(|s| self.clean(s));
        let (title, kind, status) = (field("title"), field("kind"), field("status"));
        let tool = &mut self.tools[index];
        tool.title = title.unwrap_or(std::mem::take(&mut tool.title));
        tool.kind = kind.unwrap_or(std::mem::take(&mut tool.kind));
        tool.status = status.unwrap_or(std::mem::take(&mut tool.status));
    }
}

fn cut(timed_out: bool, confirmed: bool) -> End {
    if timed_out {
        End::TimedOut { confirmed }
    } else {
        End::Cancelled { confirmed }
    }
}

/// The option to answer with: the one chosen if it was offered, else the refusal offered.
fn pick(options: &[PermissionOption], chosen: Option<String>) -> Option<String> {
    chosen
        .filter(|chosen| options.iter().any(|o| &o.id == chosen))
        .or_else(|| {
            let reject = options.iter().find(|o| o.kind == "reject_once");
            reject.map(|o| o.id.clone())
        })
}

fn short(text: &str) -> String {
    text.chars().take(MAX_TEXT_CHARS).collect()
}
