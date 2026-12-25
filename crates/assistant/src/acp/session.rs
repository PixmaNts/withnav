//! One conversation with the agent over an open [`Link`].

use std::time::Duration;

use serde_json::{Value, json};
use tokio::task::{AbortHandle, JoinSet};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use withnav_harness::mcp::{redact, redact_value};

use super::calls::Calls;
use super::link::Link;
use super::mode::{Choice, Modes, is_bypass};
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
            Self::Agent { message, .. } => format!("l’agent a répondu par une erreur : {message}"),
            Self::Link(why) => why,
        }
    }
}

/// What a message of the agent asks of the caller; the rest is handled on reading.
enum Incoming {
    Response(u64, Result<Value, Failure>),
    Permission(Value, Value),
    /// The agent withdraws a request of its own.
    Withdrawn(Value),
    Handled,
}

pub(super) struct Session {
    pub link: Link,
    next_id: u64,
    id: Option<String>,
    /// The prompt is sent: what the agent says from now on is its answer.
    prompted: bool,
    pub modes: Modes,
    /// The mode asked for, by name, and what selects it if the agent offers it.
    wanted: Option<(String, Option<Choice>)>,
    /// Why the switch to it failed.
    refused: Option<String>,
    calls: Calls,
    message_id: Option<String>,
    /// The answer itself was cut, here or by the agent's own limits.
    pub answer_cut: bool,
    pub agent_name: Option<String>,
    pub agent_version: Option<String>,
    pub answer: String,
    pub tools: Vec<ToolUse>,
    pub truncated: bool,
}

/// The questions being answered.
#[derive(Default)]
struct Asks {
    tasks: JoinSet<Option<String>>,
    open: Vec<Ask>,
}

struct Ask {
    task: AbortHandle,
    /// The agent's request id.
    id: Value,
    options: Vec<PermissionOption>,
    /// The call as it was shown, under its `toolCallId`.
    call: Value,
    changed: CancellationToken,
}

/// Whether `update` changes what `call` does: its input, content or places. A title or a
/// status does not.
fn changes(call: &Value, update: &Value) -> bool {
    ["rawInput", "content", "locations"].iter().any(|key| {
        let (shown, now) = (&call[*key], &update[*key]);
        let empty = now.as_array().is_some_and(Vec::is_empty)
            || now.as_object().is_some_and(serde_json::Map::is_empty);
        !now.is_null() && now != shown && !(shown.is_null() && empty)
    })
}

impl Session {
    pub fn new(link: Link) -> Self {
        Self {
            link,
            next_id: 0,
            id: None,
            prompted: false,
            modes: Modes::default(),
            wanted: None,
            refused: None,
            calls: Calls::default(),
            message_id: None,
            answer_cut: false,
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
                "l’agent ne parle pas la version 1 du protocole".into(),
            ));
        }
        self.agent_name = hello["agentInfo"]["name"].as_str().map(|s| self.clean(s));
        self.agent_version = hello["agentInfo"]["version"]
            .as_str()
            .map(|s| self.clean(s));
        let opened = self
            .call("session/new", json!({"cwd": cwd, "mcpServers": []}))
            .await?;
        let id = opened["sessionId"].as_str().ok_or_else(|| {
            Failure::Link("l’agent n’a pas donné d’identifiant de session".into())
        })?;
        self.id = Some(id.into());
        self.modes.read(&opened);
        Ok(())
    }

    /// Takes the wanted mode, if the agent offers it.
    pub async fn set_mode(&mut self, wanted: &Mode) -> Result<(), Failure> {
        let name = match wanted {
            Mode::Own => return Ok(()),
            Mode::Bypass => "bypass",
            Mode::Named(name) => name,
        };
        let choice = self.modes.choices().into_iter().find(|c| match wanted {
            Mode::Bypass => is_bypass(&c.id),
            _ => c.id == name,
        });
        let done = match &choice {
            Some(choice) if !self.modes.is(choice) => self.switch(choice).await,
            _ => Ok(()),
        };
        self.wanted = Some((name.into(), choice));
        match done {
            Err(Failure::Agent { message, .. }) => self.refused = Some(message),
            other => return other,
        }
        Ok(())
    }

    async fn switch(&mut self, choice: &Choice) -> Result<(), Failure> {
        let session = self.id.clone();
        match &choice.option {
            Some((config, value)) => {
                let params = json!({"sessionId": session, "configId": config, "value": value});
                let result = self.call("session/set_config_option", params).await?;
                self.modes.read(&result);
            }
            None => {
                let params = json!({"sessionId": session, "modeId": choice.id});
                let told = self.modes.updates;
                self.call("session/set_mode", params).await?;
                // An agent that said which mode it is in during the call is believed.
                if self.modes.updates == told {
                    self.modes.set_current(&json!(choice.id));
                }
            }
        }
        Ok(())
    }

    /// Why the mode in effect is not the wanted one.
    pub fn mode_note(&self) -> Option<String> {
        let (name, choice) = self.wanted.as_ref()?;
        let Some(choice) = choice else {
            return Some(format!(
                "cet agent n’offre pas le mode {name} et garde le sien"
            ));
        };
        if let Some(why) = &self.refused {
            return Some(format!(
                "le passage en mode {name} a échoué, l’agent garde le sien : {why}"
            ));
        }
        (!self.modes.is(choice)).then(|| {
            let current = self.modes.current().unwrap_or_else(|| "inconnu".into());
            format!("le mode {name} était demandé, mais l’agent est en {current}")
        })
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
            // An answered question may wait for the messages before it, but no longer stops the clock.
            let working = stopping.is_none() && asks.open.iter().all(|ask| ask.task.is_finished());
            let started = Instant::now();
            let until = stopping.map_or(started, |(_, until)| until);
            // In this order: a ready approval never passes a cancel, and a flood of messages
            // never hides a cancel or the deadline.
            let stop = tokio::select! {
                biased;
                _ = work.cancel.cancelled(), if stopping.is_none() => Some(false),
                // A new timer is never ready at once: time already spent is checked here.
                _ = std::future::ready(()), if stopping.is_some() && started >= until => {
                    return cut(stopping.is_some_and(|(timed_out, _)| timed_out), false);
                }
                _ = std::future::ready(()), if working && left.is_zero() => Some(true),
                _ = tokio::time::sleep_until(until), if stopping.is_some() => {
                    return cut(stopping.is_some_and(|(timed_out, _)| timed_out), false);
                }
                _ = tokio::time::sleep(left), if working => Some(true),
                // Not before what the agent already sent is read: it may change the call.
                Some(done) = asks.tasks.join_next_with_id(), if self.link.idle() => {
                    // A handler that panicked chose nothing; a withdrawn one is not listed.
                    let (task, chosen) = match done {
                        Ok((task, chosen)) => (task, chosen),
                        Err(error) => (error.id(), None),
                    };
                    if let Some(index) = asks.open.iter().position(|ask| ask.task.id() == task) {
                        let ask = asks.open.swap_remove(index);
                        let chosen = pick(&ask.options, chosen);
                        self.decide(ask.id, chosen.filter(|_| !work.cancel.is_cancelled()));
                    }
                    None
                }
                message = self.link.recv() => {
                    let message = match message {
                        Ok(message) => message,
                        Err(why) => match stopping {
                            Some((timed_out, _)) => return cut(timed_out, false),
                            None => return End::Unknown { why },
                        },
                    };
                    self.refuse_changed(&mut asks, &message);
                    match self.incoming(message) {
                        Incoming::Response(id, result) if id == sent => {
                            let replied = result.is_ok();
                            return match (stopping, self.ended(result)) {
                                (Some((timed_out, _)), End::Cancelled { .. }) => {
                                    cut(timed_out, true)
                                }
                                // An error after a cancel does not say the turn is over.
                                (Some((timed_out, _)), End::Unknown { .. }) if !replied => {
                                    cut(timed_out, false)
                                }
                                (_, end) => end,
                            };
                        }
                        Incoming::Permission(id, params) => {
                            if stopping.is_some() {
                                self.decide(id, None);
                            } else {
                                self.put(&mut asks, id, params, permission);
                            }
                        }
                        Incoming::Withdrawn(request) => {
                            if let Some(index) = asks.open.iter().position(|ask| ask.id == request) {
                                let ask = asks.open.swap_remove(index);
                                ask.task.abort();
                                self.decide(ask.id, None);
                            }
                        }
                        _ => {}
                    }
                    None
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
                for ask in asks.open.drain(..) {
                    self.decide(ask.id, None);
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
                self.answer_cut = true;
                self.truncated = true;
                End::Finished
            }
            Some("refusal") => End::Refused,
            Some("cancelled") => End::Cancelled { confirmed: true },
            _ => End::Unknown {
                why: "l’agent a fini son tour sans raison connue".into(),
            },
        }
    }

    /// Refuses the waiting questions whose call `message` changes, by an update or by a new
    /// question under the same call id: an agent that holds one call per id would run the new one
    /// on the old one's approval. The handler is told, not aborted: it records why.
    fn refuse_changed(&mut self, asks: &mut Asks, message: &Value) {
        let params = &message["params"];
        let update = match message["method"].as_str() {
            Some("session/update") => &params["update"],
            Some("session/request_permission") => &params["toolCall"],
            _ => return,
        };
        if params["sessionId"].as_str() != self.id.as_deref() {
            return;
        }
        let mut index = 0;
        while index < asks.open.len() {
            let ask = &asks.open[index];
            let same =
                update["toolCallId"].is_string() && ask.call["toolCallId"] == update["toolCallId"];
            if same && changes(&ask.call, update) {
                let ask = asks.open.remove(index);
                ask.changed.cancel();
                self.decide(ask.id, pick(&ask.options, None));
            } else {
                index += 1;
            }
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
        let (call, incomplete) = self.calls.whole(&params["toolCall"]);
        let shown = redact_value(&call, &self.link.secrets);
        let request = PermissionRequest {
            masked: shown != call,
            call: shown,
            options: options.clone(),
            incomplete,
            changed: CancellationToken::new(),
        };
        let changed = request.changed.clone();
        // A handler that panics, here or in its future, chose nothing.
        let answer = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| permission(request)));
        let Ok(answer) = answer else {
            return self.decide(id, pick(&options, None));
        };
        let task = asks.tasks.spawn(answer);
        asks.open.push(Ask {
            task,
            id,
            options,
            call,
            changed,
        });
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
            (Some("$/cancel_request"), None) => {
                return Incoming::Withdrawn(params["requestId"].clone());
            }
            // Before the session opens, nothing is ours.
            (Some("session/update"), None)
                if self
                    .id
                    .as_deref()
                    .is_some_and(|id| params["sessionId"] == id) =>
            {
                self.update(&params["update"]);
            }
            (None, Some(id)) => {
                if let Some(id) = id.as_u64() {
                    let error = &message["error"];
                    let result = if error.is_object() {
                        Err(Failure::Agent {
                            code: error["code"].as_i64().unwrap_or_default(),
                            message: self.clean(error["message"].as_str().unwrap_or_default()),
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
        self.modes.update(update);
        if !self.prompted {
            return;
        }
        match update["sessionUpdate"].as_str() {
            Some("agent_message_chunk") => self.say(update),
            Some("tool_call" | "tool_call_update") => {
                self.calls.update(update);
                self.tool(update);
            }
            _ => {}
        }
    }

    /// Adds a chunk to the answer, a blank line apart from another message.
    fn say(&mut self, chunk: &Value) {
        if self.answer_cut {
            return;
        }
        let mut text = chunk["content"]["text"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        if let Some(id) = chunk["messageId"].as_str() {
            if self.message_id.as_deref() != Some(id) && !self.answer.is_empty() {
                text.insert_str(0, "\n\n");
            }
            self.message_id = Some(id.into());
        }
        let mut end = text.len().min(MAX_ANSWER_BYTES - self.answer.len());
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        self.answer_cut = end < text.len();
        self.truncated |= self.answer_cut;
        self.answer.push_str(&text[..end]);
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
