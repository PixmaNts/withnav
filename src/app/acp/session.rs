//! One open session: the single task that reads its event stream and answers its requests, so
//! updates keep the order of the events.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use withnav_client::client::{Client, PermissionBinding};
use withnav_client::stream::{EventStream, StreamEvent, subscribe};
use withnav_client_api::command::ContentBlock;
use withnav_client_api::protocol::{ApiKind, CommandRequest, CreateSessionRequest, SubmitRequest};
use withnav_client_state::command::outcome_text;

mod events;
mod questions;

use super::translate::{self, Part, chunk};
use super::{Adapter, Fault, lock};

/// How long a stopped turn may take to close its stream.
const STOP_WAIT: Duration = Duration::from_secs(20);
/// Reconnections in a row after which a waiting prompt is given up (about a quarter minute).
const LOST_AFTER: u32 = 7;
/// Longest silence accepted while the stored history is still being replayed.
const REPLAY_QUIET: Duration = Duration::from_secs(3);
/// Commands that would act outside this ACP session, or lift the permission questions.
const HIDDEN_COMMANDS: [&str; 3] = ["new", "stop", "bypass"];

pub(super) enum Open {
    New,
    Load(String),
    Resume(String),
}

pub(super) enum Msg {
    Prompt(Value, Value),
    Configure(Value, Value),
    Cancel,
    Close(Value),
    /// The client opened this session again: a newer task serves it.
    Replaced,
    /// The client's answer to our request; `None` when it answered with an error.
    Reply(u64, Option<Value>),
}

/// A question of nav that waits, and the ACP request that carries it, if any.
enum Question {
    Permission {
        request_id: String,
        binding: Option<PermissionBinding>,
        always: Option<String>,
        call: Value,
    },
    Ask(Value),
}

/// The prompt request being answered.
struct Prompt {
    id: Value,
    command_id: String,
    /// The turn of this message has started (an earlier turn may still end first).
    received: bool,
    started: bool,
}

struct Session {
    adapter: Arc<Adapter>,
    client: Client,
    id: String,
    workspace: PathBuf,
    to: mpsc::UnboundedSender<Msg>,
    events: EventStream,
    cancel: CancellationToken,
    last_seq: Option<u64>,
    /// Updates are sent. Off while a resumed session reads its history.
    show: bool,
    /// The history is being replayed: show what was stored, ask nothing.
    replaying: bool,
    /// Text already sent for each model step: (answer, thought).
    streamed: HashMap<String, (String, String)>,
    /// Calls seen and not settled: their `tool_call` and whether the client has it.
    calls: HashMap<String, (Value, bool)>,
    questions: Vec<(Option<u64>, Question)>,
    /// Command ids of the messages this connection sent, so its own prompt is not echoed.
    own: HashSet<String>,
    prompt: Option<Prompt>,
    running: bool,
    stop_reason: &'static str,
    turn_error: Option<String>,
}

pub(super) async fn run(
    adapter: Arc<Adapter>,
    open: Open,
    request: Value,
    cwd: String,
    ignored: Vec<String>,
    to: mpsc::UnboundedSender<Msg>,
    mut inbox: mpsc::UnboundedReceiver<Msg>,
) {
    let loading = matches!(open, Open::Load(_));
    let stored = match &open {
        Open::New => None,
        Open::Load(id) | Open::Resume(id) => Some(id.clone()),
    };
    let mut session = match Session::open(Arc::clone(&adapter), stored.clone(), &cwd, to).await {
        Ok(session) => session,
        Err(fault) => {
            if let Some(id) = &stored {
                lock(&adapter.sessions).remove(id);
            }
            adapter.peer.answer(&request, Err(fault));
            // Whatever was sent ahead of the answer is refused with it.
            inbox.close();
            while let Some(msg) = inbox.recv().await {
                if let Msg::Prompt(id, _) | Msg::Configure(id, _) | Msg::Close(id) = msg {
                    adapter
                        .peer
                        .answer(&id, Err(Fault::internal("the session did not open")));
                }
            }
            return;
        }
    };
    if stored.is_some() {
        session.replay(loading).await;
    }
    let mut result = json!({});
    if stored.is_none() {
        result["sessionId"] = json!(session.id);
        lock(&adapter.sessions).insert(session.id.clone(), session.to.clone());
    }
    match session.config_options().await {
        Ok(options) => result["configOptions"] = options,
        Err(fault) => tracing::warn!(error = %fault.message, "no config options"),
    }
    adapter.peer.answer(&request, Ok(result));
    session.announce(&ignored).await;
    session.serve(inbox).await;
}

impl Session {
    async fn open(
        adapter: Arc<Adapter>,
        stored: Option<String>,
        cwd: &str,
        to: mpsc::UnboundedSender<Msg>,
    ) -> Result<Self, Fault> {
        let client = adapter.client().await?.clone();
        let id = match stored {
            None => {
                client
                    .create(CreateSessionRequest {
                        workspace: cwd.to_string(),
                        model: None,
                        resume: None,
                        agent: None,
                        variant: None,
                    })
                    .await
                    .map_err(Fault::server)?
                    .session_id
            }
            Some(id) => {
                let summary = client.summary(&id).await.map_err(Fault::server)?;
                let same = |path: &str| std::fs::canonicalize(path).unwrap_or(PathBuf::from(path));
                if same(&summary.workspace) != same(cwd) {
                    return Err(Fault::invalid(format!(
                        "this session works in {}, not in {cwd}",
                        summary.workspace
                    )));
                }
                client.resume(cwd, &id).await.map_err(Fault::server)?;
                id
            }
        };
        let cancel = CancellationToken::new();
        let events = subscribe(client.clone(), id.clone(), None, cancel.clone());
        Ok(Self {
            adapter,
            client,
            id,
            workspace: PathBuf::from(cwd),
            to,
            events,
            cancel,
            last_seq: None,
            show: true,
            replaying: false,
            streamed: HashMap::new(),
            calls: HashMap::new(),
            questions: Vec::new(),
            own: HashSet::new(),
            prompt: None,
            running: false,
            stop_reason: "end_turn",
            turn_error: None,
        })
    }

    fn update(&self, update: Value) {
        if self.show {
            self.adapter.peer.update(&self.id, update);
        }
    }

    fn say(&self, text: &str) {
        self.update(chunk("agent_message_chunk", text));
    }

    /// Reads the stored events, showing them only for `session/load`.
    async fn replay(&mut self, show: bool) {
        let head = match self.client.ledger(&self.id).await {
            Ok(ledger) => ledger.through_seq,
            Err(error) => {
                tracing::warn!(%error, "history not replayed");
                None
            }
        };
        let Some(head) = head else { return };
        (self.show, self.replaying) = (show, true);
        while self.last_seq.is_none_or(|seq| seq < head) {
            match tokio::time::timeout(REPLAY_QUIET, self.events.next()).await {
                Ok(Some(StreamEvent::Envelope(event))) => self.event(event),
                Ok(Some(StreamEvent::Connected)) => {}
                _ => break,
            }
        }
        (self.show, self.replaying) = (true, false);
    }

    /// What follows the answer that gave the client the session.
    async fn announce(&mut self, ignored: &[String]) {
        match self.client.commands().await {
            Ok(body) => {
                let commands: Vec<Value> = body
                    .commands
                    .into_iter()
                    // A server prompt starts a turn of its own, which no request would wait for.
                    .filter(|c| !c.name.contains(':') && !HIDDEN_COMMANDS.contains(&&*c.name))
                    .map(|c| {
                        let mut command = json!({"name": c.name, "description": c.description});
                        if !c.args_hint.is_empty() {
                            command["input"] = json!({"hint": c.args_hint});
                        }
                        command
                    })
                    .collect();
                self.update(json!({
                    "sessionUpdate": "available_commands_update",
                    "availableCommands": commands,
                }));
            }
            Err(error) => tracing::warn!(%error, "no commands"),
        }
        if let Ok(context) = self.client.context(&self.id).await {
            self.usage(context.estimate_total, context.window);
        }
        if !ignored.is_empty() {
            tracing::warn!(servers = ?ignored, "MCP servers of the client ignored");
            self.say(&format!(
                "nav did not connect the MCP server(s) given by this client ({}): it only uses \
                 the ones of its own configuration.\n",
                ignored.join(", ")
            ));
        }
        // A question left waiting is asked again.
        for index in (0..self.questions.len()).rev() {
            self.ask(index);
        }
    }

    fn usage(&self, used: u64, size: u64) {
        self.update(json!({"sessionUpdate": "usage_update", "used": used, "size": size}));
    }

    async fn serve(mut self, mut inbox: mpsc::UnboundedReceiver<Msg>) {
        let mut lost = 0;
        loop {
            tokio::select! {
                // Events first: a settled question is withdrawn before a late answer is read.
                biased;
                event = self.events.next() => match event {
                    Some(StreamEvent::Envelope(event)) => {
                        let changed = matches!(
                            event.kind.as_str(),
                            "model.changed" | "session.agent_changed" | "session.bypass"
                        );
                        self.event(event);
                        if changed && let Ok(options) = self.config_options().await {
                            self.update(json!({
                                "sessionUpdate": "config_option_update",
                                "configOptions": options,
                            }));
                        }
                    }
                    Some(StreamEvent::ProtocolError(error)) => tracing::warn!(%error, "event stream"),
                    Some(StreamEvent::Resync) => self.last_seq = None,
                    // Stopped from elsewhere, or the server is gone. The next request
                    // resumes the session.
                    Some(StreamEvent::Disconnected) | None => {
                        self.drop_questions();
                        self.finish("cancelled");
                        self.events = Box::pin(futures_util::stream::pending());
                        self.cancel.cancel();
                    }
                    Some(StreamEvent::Connected) => lost = 0,
                    Some(StreamEvent::Reconnecting) => {
                        lost += 1;
                        if lost == LOST_AFTER && self.prompt.is_some() {
                            self.turn_error = Some("the connection to nav serve is lost".into());
                            self.finish("end_turn");
                        }
                    }
                },
                msg = inbox.recv() => match msg {
                    Some(Msg::Prompt(id, blocks)) => {
                        if let Err(fault) = self.submit(&id, &blocks).await {
                            self.adapter.peer.answer(&id, Err(fault));
                        }
                    }
                    Some(Msg::Configure(id, params)) => {
                        let result = self.configure(&params).await;
                        self.adapter.peer.answer(&id, result);
                    }
                    Some(Msg::Cancel) => {
                        if self.busy() {
                            self.stop().await;
                            if let Err(fault) = self.reopen().await {
                                tracing::warn!(error = %fault.message, "not resumed after cancel");
                            }
                            self.finish("cancelled");
                        }
                    }
                    Some(Msg::Close(id)) => {
                        if self.busy() {
                            self.stop().await;
                            self.finish("cancelled");
                        }
                        self.adapter.peer.answer(&id, Ok(json!({})));
                        return;
                    }
                    Some(Msg::Reply(request, result)) => self.reply(request, result).await,
                    Some(Msg::Replaced) => {
                        self.drop_questions();
                        self.finish("cancelled");
                        return;
                    }
                    None => return,
                },
            }
        }
    }

    fn busy(&self) -> bool {
        self.prompt.is_some() || self.running || !self.questions.is_empty()
    }

    /// Stops the running turn and reads what it still says. The server ends the session's
    /// runtime with it; [`Self::reopen`] brings it back.
    async fn stop(&mut self) {
        self.drop_questions();
        if let Err(error) = self.client.stop(&self.id).await {
            tracing::warn!(%error, "stop");
            return;
        }
        let drain = async {
            while let Some(event) = self.events.next().await {
                match event {
                    StreamEvent::Envelope(event) => self.event(event),
                    StreamEvent::Disconnected => break,
                    _ => {}
                }
            }
        };
        if tokio::time::timeout(STOP_WAIT, drain).await.is_err() {
            tracing::warn!("the stopped turn did not close its stream");
        }
        self.cancel.cancel();
        self.events = Box::pin(futures_util::stream::pending());
        self.running = false;
        // A call cut short never reports its end.
        let cut: Vec<String> = self.calls.keys().cloned().collect();
        for id in cut {
            self.settle(&id, "interrupted", "");
        }
    }

    async fn reopen(&mut self) -> Result<(), Fault> {
        let workspace = self.workspace.to_string_lossy().into_owned();
        self.client
            .resume(&workspace, &self.id)
            .await
            .map_err(Fault::server)?;
        self.cancel = CancellationToken::new();
        self.events = subscribe(
            self.client.clone(),
            self.id.clone(),
            self.last_seq,
            self.cancel.clone(),
        );
        Ok(())
    }

    fn finish(&mut self, reason: &str) {
        let Some(prompt) = self.prompt.take() else {
            return;
        };
        let result = match self.turn_error.take() {
            Some(error) if reason != "cancelled" => Err(Fault::internal(error)),
            _ => Ok(json!({"stopReason": reason})),
        };
        self.adapter.peer.answer(&prompt.id, result);
    }

    async fn submit(&mut self, id: &Value, blocks: &Value) -> Result<(), Fault> {
        if self.prompt.is_some() {
            return Err(Fault::invalid(
                "a prompt is already running in this session",
            ));
        }
        let parts = translate::prompt_parts(blocks).map_err(Fault::invalid)?;
        if self.cancel.is_cancelled() {
            self.reopen().await?;
        }
        let end = |reason: &str| json!({"stopReason": reason});
        // A reply sent while a secret is asked for would reach the model and the history.
        let secret = self
            .questions
            .iter()
            .any(|(_, question)| matches!(question, Question::Ask(ask) if ask["kind"] == "secret"));
        if secret {
            self.say(
                "This message was not sent: nav is waiting for a secret, which never travels over \
                 this connection. Answer or decline it in nav first.\n",
            );
            self.adapter.peer.answer(id, Ok(end("end_turn")));
            return Ok(());
        }
        if let [Part::Text(text)] = parts.as_slice()
            && let Some(command) = text.strip_prefix('/')
        {
            let (name, arguments) = command
                .split_once(char::is_whitespace)
                .unwrap_or((command, ""));
            let known = self.client.commands().await.map_err(Fault::server)?;
            if !HIDDEN_COMMANDS.contains(&name)
                && known
                    .commands
                    .iter()
                    .any(|c| c.name == name && !name.contains(':'))
            {
                let done = self
                    .client
                    .run_command(
                        &self.id,
                        CommandRequest {
                            name: name.into(),
                            arguments: arguments.trim().into(),
                        },
                    )
                    .await
                    .map_err(Fault::server)?;
                self.say(&outcome_text(
                    name,
                    done.ok,
                    done.data.as_ref(),
                    done.error.as_deref(),
                ));
                self.adapter.peer.answer(id, Ok(end("end_turn")));
                return Ok(());
            }
        }
        let mut content = Vec::new();
        for part in parts {
            content.push(match part {
                Part::Text(text) => ContentBlock::Text { text },
                Part::Image { name, data } => {
                    self.check_images().await?;
                    let bytes = base64::engine::general_purpose::STANDARD
                        .decode(data)
                        .map_err(|_| Fault::invalid("image data is not base64"))?;
                    let image = self
                        .client
                        .upload_attachment(&self.id, &name, bytes)
                        .await
                        .map_err(Fault::invalid)?;
                    ContentBlock::Image(image)
                }
            });
        }
        self.stop_reason = "end_turn";
        self.turn_error = None;
        let accepted = self
            .client
            .send(
                &self.id,
                SubmitRequest {
                    answer: None,
                    target_actor_id: "agent:main".into(),
                    mode: "next-turn".into(),
                    content,
                },
            )
            .await
            .map_err(|error| Fault::server(error.to_string()))?;
        // A written answer replaces the form that asked for it.
        self.drop_asks();
        self.own.insert(accepted.command_id.clone());
        self.prompt = Some(Prompt {
            id: id.clone(),
            command_id: accepted.command_id,
            received: false,
            started: false,
        });
        Ok(())
    }

    async fn check_images(&mut self) -> Result<(), Fault> {
        let summary = self.client.summary(&self.id).await.map_err(Fault::server)?;
        let workspace = self.workspace.to_string_lossy();
        let models = self
            .client
            .models(&workspace)
            .await
            .map_err(Fault::server)?;
        if models
            .models
            .iter()
            .all(|m| m.name != summary.model || m.images != Some(true))
        {
            return Err(Fault::invalid(format!("{} takes no images", summary.model)));
        }
        Ok(())
    }

    async fn config_options(&mut self) -> Result<Value, Fault> {
        let workspace = self.workspace.to_string_lossy();
        let summary = self.client.summary(&self.id).await.map_err(Fault::server)?;
        let models = self
            .client
            .models(&workspace)
            .await
            .map_err(Fault::server)?;
        let agents = self
            .client
            .agents(&workspace, Some(&self.id))
            .await
            .map_err(Fault::server)?;
        let mut options = vec![translate::select(
            "model",
            "Model",
            "model",
            &summary.model,
            models
                .models
                .iter()
                .filter(|m| m.api == ApiKind::Chat && m.supports_tools && m.enabled != Some(false))
                .map(|m| m.name.clone()),
        )];
        if let Some(model) = models.models.iter().find(|m| m.name == summary.model)
            && !model.variants.is_empty()
        {
            options.push(translate::select(
                "thought_level",
                "Reasoning",
                "thought_level",
                summary.variant.as_deref().unwrap_or("off"),
                std::iter::once("off".to_string()).chain(model.variants.iter().cloned()),
            ));
        }
        options.push(translate::select(
            "agent",
            "Agent",
            "mode",
            summary.agent.as_deref().unwrap_or("build"),
            agents
                .agents
                .into_iter()
                .filter(|a| a.mode != "subagent")
                .map(|a| a.id),
        ));
        // Skips nav's questions for this session; written denies and the fixed floor still
        // apply. Resuming a stopped session (so also a cancel) switches it off.
        options.push(translate::select(
            "bypass",
            "Bypass permissions",
            "mode",
            if summary.bypass { "on" } else { "off" },
            ["off", "on"].map(String::from),
        ));
        Ok(Value::Array(options))
    }

    async fn configure(&mut self, params: &Value) -> Result<Value, Fault> {
        let command = match params["configId"].as_str() {
            Some("bypass") => "bypass",
            Some("model") => "model",
            Some("thought_level") => "variant",
            Some("agent") => "agent",
            _ => return Err(Fault::invalid("unknown configId")),
        };
        let value = params["value"]
            .as_str()
            .ok_or_else(|| Fault::invalid("value must be a string"))?;
        if self.cancel.is_cancelled() {
            self.reopen().await?;
        }
        if command == "bypass" {
            if !matches!(value, "on" | "off") {
                return Err(Fault::invalid("bypass is on or off"));
            }
            self.client
                .set_bypass(&self.id, value == "on")
                .await
                .map_err(Fault::server)?;
        } else {
            let done = self
                .client
                .run_command(
                    &self.id,
                    CommandRequest {
                        name: command.into(),
                        arguments: value.into(),
                    },
                )
                .await
                .map_err(Fault::server)?;
            if !done.ok {
                return Err(Fault::invalid(done.error.unwrap_or_default()));
            }
        }
        Ok(json!({"configOptions": self.config_options().await?}))
    }
}
