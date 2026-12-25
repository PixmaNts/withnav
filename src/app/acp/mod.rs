//! `nav acp`: the Agent Client Protocol (version 1) on stdin and stdout.
//!
//! An adapter only: every session lives in `nav serve`, which alone owns the database, so a cut
//! connection (a closed editor, a dropped SSH link) leaves the running turn going. stdout carries
//! protocol messages and nothing else; logs go to stderr.
//!
//! The JSON-RPC layer is written here: the published schema crate turns on
//! `serde_json/preserve_order`, which Cargo would apply to the whole workspace and so reorder the
//! JSON this program sends to model providers (checked 2026-12, schema 1.26.1).

mod session;
mod translate;

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWriteExt};
use tokio::sync::mpsc;
use withnav_client::client::Client;

use super::{AcpArgs, EXIT_DONE};
use session::{Msg, Open};

/// The only protocol version spoken here.
const PROTOCOL_VERSION: u64 = 1;
/// Longest message accepted: a few images at the attachment limit, base64 encoded.
const MAX_LINE_BYTES: usize = 24 * 1024 * 1024;
/// Messages held for stdout or for a session; past it, whoever produces them waits.
const QUEUE: usize = 64;

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const INTERNAL_ERROR: i64 = -32603;
const RESOURCE_NOT_FOUND: i64 = -32002;

/// A JSON-RPC error answer.
#[derive(Debug)]
struct Fault {
    code: i64,
    message: String,
}

impl Fault {
    fn invalid(message: impl Into<String>) -> Self {
        Self {
            code: INVALID_PARAMS,
            message: message.into(),
        }
    }

    fn internal(message: impl Into<String>) -> Self {
        Self {
            code: INTERNAL_ERROR,
            message: message.into(),
        }
    }

    /// A refusal of the server, with its HTTP status text kept as the reason.
    fn server(message: String) -> Self {
        let code = if message.starts_with("HTTP 404") {
            RESOURCE_NOT_FOUND
        } else {
            INTERNAL_ERROR
        };
        Self { code, message }
    }
}

/// The client at the other end of stdout.
struct Peer {
    out: mpsc::Sender<Value>,
    next_id: AtomicU64,
    /// Requests sent to the client and not answered, and the session that waits for each.
    waiting: Mutex<HashMap<u64, mpsc::Sender<Msg>>>,
    /// The client can show a form (`clientCapabilities.elicitation.form`).
    forms: AtomicBool,
}

impl Peer {
    /// Writes one message, waiting while the client does not read.
    async fn send(&self, mut message: Value) {
        message["jsonrpc"] = json!("2.0");
        // The writer is gone only when the process is about to end.
        let _ = self.out.send(message).await;
    }

    async fn answer(&self, id: &Value, result: Result<Value, Fault>) {
        let message = match result {
            Ok(result) => json!({"id": id, "result": result}),
            Err(fault) => {
                json!({"id": id, "error": {"code": fault.code, "message": fault.message}})
            }
        };
        self.send(message).await;
    }

    async fn refuse(&self, id: &Value, code: i64, message: impl Into<String>) {
        let message = message.into();
        self.answer(id, Err(Fault { code, message })).await;
    }

    /// A request to the client, to be sent; its answer reaches `to` as [`Msg::Reply`].
    fn request(&self, method: &str, params: Value, to: mpsc::Sender<Msg>) -> (u64, Value) {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        lock(&self.waiting).insert(id, to);
        (id, json!({"id": id, "method": method, "params": params}))
    }

    /// Withdraws a request: its answer, if one still comes, is dropped.
    fn withdraw(&self, id: u64) -> Option<Value> {
        lock(&self.waiting)
            .remove(&id)
            .map(|_| json!({"method": "$/cancel_request", "params": {"requestId": id}}))
    }
}

/// `session/update` of one session.
fn notification(session: &str, update: Value) -> Value {
    json!({"method": "session/update", "params": {"sessionId": session, "update": update}})
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// What the requests of one connection share.
struct Adapter {
    peer: Peer,
    args: AcpArgs,
    client: tokio::sync::Mutex<Option<Client>>,
    initialized: AtomicBool,
    sessions: Mutex<HashMap<String, mpsc::Sender<Msg>>>,
}

impl Adapter {
    /// The background server, joined or started on the first request that needs it, and
    /// again after [`Self::forget_client`].
    async fn client(&self) -> Result<Client, Fault> {
        let mut held = self.client.lock().await;
        if let Some(client) = &*held {
            return Ok(client.clone());
        }
        let joined = async {
            let wanted = super::connect::Wanted::from_env(self.args.models.as_deref())?;
            let owner = super::connect::ensure_server(&wanted).await?;
            // A command such as `/compact` answers only after its model call.
            Ok::<_, anyhow::Error>(
                Client::new(owner.url, Some(owner.token))
                    .with_request_timeout(Duration::from_secs(600)),
            )
        };
        let client = joined
            .await
            .map_err(|error| Fault::internal(format!("cannot reach nav serve: {error:#}")))?;
        Ok(held.insert(client).clone())
    }

    /// The server stopped answering: the next request looks for the owner again.
    async fn forget_client(&self) {
        self.client.lock().await.take();
    }

    fn session(&self, id: &str) -> Option<mpsc::Sender<Msg>> {
        lock(&self.sessions).get(id).cloned()
    }
}

pub async fn run(args: AcpArgs) -> anyhow::Result<i32> {
    let (out, mut outgoing) = mpsc::channel::<Value>(QUEUE);
    let writer = tokio::spawn(async move {
        let mut stdout = tokio::io::stdout();
        while let Some(message) = outgoing.recv().await {
            let mut line = message.to_string();
            line.push('\n');
            if stdout.write_all(line.as_bytes()).await.is_err() || stdout.flush().await.is_err() {
                // Nobody reads any more: the connection is over.
                std::process::exit(EXIT_DONE);
            }
        }
    });
    let adapter = Arc::new(Adapter {
        peer: Peer {
            out,
            next_id: AtomicU64::new(0),
            waiting: Mutex::default(),
            forms: AtomicBool::new(false),
        },
        args,
        client: tokio::sync::Mutex::default(),
        initialized: AtomicBool::new(false),
        sessions: Mutex::default(),
    });
    let mut input = tokio::io::BufReader::new(tokio::io::stdin());
    loop {
        match read_line(&mut input).await? {
            Line::End => break,
            Line::TooLong => {
                let why = format!("message longer than {MAX_LINE_BYTES} bytes");
                adapter.peer.refuse(&Value::Null, PARSE_ERROR, why).await
            }
            Line::Text(line) => receive(&adapter, &line).await,
        }
    }
    // End of input: stop at once. The server keeps the sessions and their turns; a question
    // still waiting stays unanswered there. Only what is already queued for stdout is flushed.
    drop(adapter);
    let _ = tokio::time::timeout(Duration::from_millis(200), writer).await;
    Ok(EXIT_DONE)
}

enum Line {
    Text(Vec<u8>),
    TooLong,
    End,
}

/// One line of input, never holding more than [`MAX_LINE_BYTES`] of it.
async fn read_line(input: &mut (impl AsyncBufRead + Unpin)) -> std::io::Result<Line> {
    let mut line = Vec::new();
    let mut too_long = false;
    loop {
        let buffer = input.fill_buf().await?;
        if buffer.is_empty() {
            return Ok(Line::End);
        }
        let end = buffer.iter().position(|byte| *byte == b'\n');
        let take = end.map_or(buffer.len(), |end| end + 1);
        if line.len() + take > MAX_LINE_BYTES {
            too_long = true;
            line = Vec::new();
        }
        if !too_long {
            line.extend_from_slice(&buffer[..take]);
        }
        input.consume(take);
        if end.is_some() {
            return Ok(if too_long {
                Line::TooLong
            } else {
                Line::Text(line)
            });
        }
    }
}

/// Routes one message. It waits only for room in a queue: each request runs in its own task
/// or its session's.
async fn receive(adapter: &Arc<Adapter>, line: &[u8]) {
    if line.iter().all(u8::is_ascii_whitespace) {
        return;
    }
    let peer = &adapter.peer;
    // Nothing new is taken on while the client reads nothing.
    let _ = peer.out.reserve().await;
    let Ok(message) = serde_json::from_slice::<Value>(line) else {
        return peer
            .refuse(&Value::Null, PARSE_ERROR, "not a JSON message")
            .await;
    };
    let id = message.get("id").cloned();
    let valid_id = id
        .as_ref()
        .is_none_or(|id| id.is_null() || id.is_string() || id.is_i64() || id.is_u64());
    let versioned = message["jsonrpc"] == "2.0";
    let method = message.get("method").and_then(Value::as_str);
    let (result, error) = (message.get("result"), message.get("error"));
    // The answer to a request of ours. Only a well-formed one carries a result: anything
    // else settles the request with nothing, and so allows nothing.
    if method.is_none()
        && (result.is_some() || error.is_some())
        && let Some(number) = id.as_ref().and_then(Value::as_u64)
    {
        let to = lock(&peer.waiting).remove(&number);
        if let Some(to) = to {
            let result = result.filter(|_| versioned && error.is_none());
            let _ = to.send(Msg::Reply(number, result.cloned())).await;
        }
        return;
    }
    let shown = id.clone().filter(|_| valid_id).unwrap_or_default();
    let Some(method) = method.filter(|_| versioned && valid_id) else {
        return peer
            .refuse(&shown, INVALID_REQUEST, "not a JSON-RPC 2.0 request")
            .await;
    };
    let method = method.to_string();
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let session = params["sessionId"].as_str().unwrap_or_default().to_string();
    let Some(id) = id else {
        if method == "session/cancel"
            && let Some(to) = adapter.session(&session)
        {
            let _ = to.send(Msg::Cancel).await;
        }
        return;
    };
    match method.as_str() {
        "initialize" => {
            if adapter.initialized.load(Ordering::Relaxed) {
                return peer
                    .refuse(&id, INVALID_REQUEST, "already initialized")
                    .await;
            }
            let result = initialize(adapter, &params);
            adapter.initialized.store(result.is_ok(), Ordering::Relaxed);
            peer.answer(&id, result).await
        }
        "session/new" | "session/load" | "session/resume" => {
            if let Err(fault) = open(adapter, &method, id.clone(), &params).await {
                peer.answer(&id, Err(fault)).await;
            }
        }
        "session/list" => {
            let adapter = Arc::clone(adapter);
            tokio::spawn(async move {
                let result = list(&adapter, &params).await;
                adapter.peer.answer(&id, result).await;
            });
        }
        "session/close" => {
            // Closing what is not open succeeds.
            let to = lock(&adapter.sessions).remove(&session);
            match to {
                Some(to) if to.send(Msg::Close(id.clone())).await.is_ok() => {}
                _ => peer.answer(&id, Ok(json!({}))).await,
            }
        }
        "session/prompt" | "session/set_config_option" => {
            let msg = if method == "session/prompt" {
                Msg::Prompt(id.clone(), params["prompt"].clone())
            } else {
                Msg::Configure(id.clone(), params.clone())
            };
            let delivered = match adapter.session(&session) {
                Some(to) => to.send(msg).await.is_ok(),
                None => false,
            };
            if !delivered {
                let why = format!("session not open: {session}");
                peer.refuse(&id, RESOURCE_NOT_FOUND, why).await;
            }
        }
        _ => {
            let why = format!("unknown method: {method}");
            peer.refuse(&id, METHOD_NOT_FOUND, why).await
        }
    }
}

fn initialize(adapter: &Adapter, params: &Value) -> Result<Value, Fault> {
    if params["protocolVersion"].as_u64().is_none() {
        return Err(Fault::invalid("protocolVersion must be an integer"));
    }
    adapter.peer.forms.store(
        params["clientCapabilities"]["elicitation"]["form"].is_object(),
        Ordering::Relaxed,
    );
    // The latest version spoken here is also the only one, so it answers every request.
    Ok(json!({
        "protocolVersion": PROTOCOL_VERSION,
        "agentCapabilities": {
            "loadSession": true,
            "promptCapabilities": {"image": true, "audio": false, "embeddedContext": true},
            "mcpCapabilities": {"http": false, "sse": false},
            "sessionCapabilities": {"list": {}, "resume": {}, "close": {}},
        },
        "agentInfo": {"name": "nav", "title": "WithNav", "version": env!("WITHNAV_VERSION")},
        "authMethods": [],
    }))
}

/// `session/new`, `session/load` and `session/resume`.
async fn open(
    adapter: &Arc<Adapter>,
    method: &str,
    id: Value,
    params: &Value,
) -> Result<(), Fault> {
    let cwd = params["cwd"].as_str().unwrap_or_default().to_string();
    if !Path::new(&cwd).is_absolute() {
        return Err(Fault::invalid("cwd must be an absolute path"));
    }
    // nav has its own MCP servers only; a client's are said to be left out, never dropped quietly.
    let ignored: Vec<String> = params["mcpServers"]
        .as_array()
        .map(|servers| {
            servers
                .iter()
                .map(|server| server["name"].as_str().unwrap_or("unnamed").to_string())
                .collect()
        })
        .unwrap_or_default();
    let open = match method {
        "session/new" => Open::New,
        _ => {
            let session = params["sessionId"]
                .as_str()
                .ok_or_else(|| Fault::invalid("sessionId is required"))?
                .to_string();
            if method == "session/load" {
                Open::Load(session)
            } else {
                Open::Resume(session)
            }
        }
    };
    let (to, inbox) = mpsc::channel(QUEUE);
    // A stored session is addressable from now on: what the client sends before the answer
    // waits in its inbox.
    if let Open::Load(session) | Open::Resume(session) = &open {
        // Opened again: the earlier reader stops, or every update would be sent twice.
        let earlier = lock(&adapter.sessions).insert(session.clone(), to.clone());
        if let Some(earlier) = earlier {
            let _ = earlier.send(Msg::Replaced).await;
        }
    }
    let adapter = Arc::clone(adapter);
    tokio::spawn(session::run(adapter, open, id, cwd, ignored, to, inbox));
    Ok(())
}

async fn list(adapter: &Adapter, params: &Value) -> Result<Value, Fault> {
    // Every session is answered at once, so no cursor was ever given out.
    if !params["cursor"].is_null() {
        return Err(Fault::invalid("unknown cursor"));
    }
    let client = adapter.client().await?;
    let workspaces = match params["cwd"].as_str() {
        Some(cwd) if Path::new(cwd).is_absolute() => vec![cwd.to_string()],
        Some(_) => return Err(Fault::invalid("cwd must be an absolute path")),
        None => client.workspaces().await.map_err(Fault::server)?,
    };
    let mut sessions = Vec::new();
    for workspace in workspaces {
        let body = client.sessions(&workspace).await.map_err(Fault::server)?;
        for entry in body.sessions {
            if entry.parent_session_id.is_none() {
                sessions.push(json!({
                    "sessionId": entry.id,
                    "cwd": workspace,
                    "title": entry.title,
                    "updatedAt": entry.updated_at,
                }));
            }
        }
    }
    Ok(json!({"sessions": sessions}))
}
