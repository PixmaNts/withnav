//! The prototype's capabilities offered to the coordinator as MCP tools, served by the
//! prototype's own process over the [`App`] it already runs: the coordinator reads the very
//! state the page shows, never a copy opened beside it.
//!
//! Transport: rmcp's Streamable HTTP server under `/mcp` on the prototype's loopback listener.
//! A request passes only with the bridge token (a 0600 file in the coordinator's data
//! directory, read by both processes, never printed), a loopback Host naming the prototype's
//! port, and no `Origin` header at all, so that no page in a browser can reach it even from
//! the prototype's own origin. The coordinator reaches it through WithNav's MCP manager
//! ([`crate::Coordinator::start_with_bridge`]), and every call still goes through WithNav's
//! permission decision: without an owner rule the owner is asked, and a refusal is final.
//!
//! The tools are the prototype's own services ([`TOOLS`]); approving a proposed workflow is not
//! one of them and stays the owner's, in the page.
//!
//! The owner's Thunderbird MCP server, when the prototype's mail config names one, is declared
//! to the coordinator beside the bridge with only its read-only tools ([`THUNDERBIRD_TOOLS`]).

use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, bail};
use assistant_poc_app::{App, ProposeRequest, ReadRequest, Reply};
use axum::Router;
use axum::extract::Request;
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ListToolsResult,
    PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool, ToolAnnotations,
};
use rmcp::service::RequestContext;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{ErrorData, RoleServer, ServerHandler};
use serde_json::{Value, json};

use crate::CoordinatorDirs;

/// The MCP server id the coordinator declares; its tools reach the model as
/// `mcp__poc__<tool>`.
pub const SERVER: &str = "poc";
/// The path the prototype's listener serves the bridge under.
pub const PATH: &str = "/mcp";
/// The original MCP names the bridge offers. The harness asks the owner before each call
/// unless an owner rule decides it; `workflow_propose` only leaves a proposal pending.
pub const TOOLS: [&str; 10] = [
    "state",
    "mail_read",
    "mail_ask",
    "workflow_list",
    "workflow_propose",
    "task_done",
    "task_reopen",
    "workflow_enable",
    "workflow_disable",
    "workflow_replay",
];
/// The token file, in the coordinator's data directory.
const TOKEN_FILE: &str = "poc-mcp.token";
/// The shortest token accepted from the file: [`withnav::server::owner::generate_token`]
/// writes 64 hex characters.
const MIN_TOKEN: usize = 32;

/// The server id of the owner's Thunderbird MCP server, as declared to the coordinator.
pub const THUNDERBIRD: &str = "thunderbird";
/// The only Thunderbird tools admitted: the ones the prototype's own mail reading uses, none
/// that changes, moves, sends or deletes a message, or refreshes a folder.
pub const THUNDERBIRD_TOOLS: [&str; 4] = [
    "listAccounts",
    "listFolders",
    "searchMessages",
    "getMessage",
];

/// The wire names of [`TOOLS`] as the coordinator's model sees them.
pub fn wire_names() -> impl Iterator<Item = String> {
    TOOLS.iter().map(|tool| format!("mcp__{SERVER}__{tool}"))
}

/// The wire names of [`THUNDERBIRD_TOOLS`].
pub fn thunderbird_wire_names() -> impl Iterator<Item = String> {
    THUNDERBIRD_TOOLS
        .iter()
        .map(|tool| format!("mcp__{THUNDERBIRD}__{tool}"))
}

/// The path of the bridge token for the coordinator whose directories are `dirs`.
pub fn token_path(dirs: &CoordinatorDirs) -> PathBuf {
    dirs.data_dir.join(TOKEN_FILE)
}

/// Reads the bridge token, or creates it (with the data directory, 0700) when missing. Both
/// processes call this, in either order: the file is created exclusively, so one token wins.
/// A file another user can read, or a short one, is refused rather than used.
pub fn load_or_create_token(dirs: &CoordinatorDirs) -> anyhow::Result<String> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder
        .create(&dirs.data_dir)
        .with_context(|| format!("cannot create {}", dirs.data_dir.display()))?;
    let path = token_path(dirs);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    match options.open(&path) {
        Ok(mut file) => {
            let token = withnav::server::owner::generate_token()?;
            file.write_all(token.as_bytes())?;
            file.sync_all()?;
            Ok(token)
        }
        Err(error) if error.kind() == ErrorKind::AlreadyExists => read_token(&path),
        Err(error) => Err(error).with_context(|| format!("cannot create {}", path.display())),
    }
}

fn read_token(path: &Path) -> anyhow::Result<String> {
    let file =
        std::fs::File::open(path).with_context(|| format!("cannot read {}", path.display()))?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        bail!("{} is not a regular file", path.display());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            bail!(
                "{} must be readable by its owner only (0600)",
                path.display()
            );
        }
    }
    let mut token = String::new();
    file.take(1024).read_to_string(&mut token)?;
    let token = token.trim().to_owned();
    if token.len() < MIN_TOKEN || !token.bytes().all(|b| b.is_ascii_alphanumeric()) {
        bail!("{} does not hold a valid bridge token", path.display());
    }
    Ok(token)
}

/// How the coordinator reaches the bridge: the prototype's loopback URL and the token.
#[derive(Clone)]
pub struct BridgeLink {
    url: String,
    token: String,
    thunderbird: Option<Value>,
    /// Why Thunderbird is not declared, told to the coordinator's model; see
    /// [`Self::without_thunderbird`].
    thunderbird_absent: Option<crate::capabilities::Undeclared>,
    n1: Option<Vec<String>>,
}

impl std::fmt::Debug for BridgeLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BridgeLink")
            .field("url", &self.url)
            .finish_non_exhaustive()
    }
}

impl BridgeLink {
    /// The bridge of a prototype listening on `127.0.0.1:port`.
    pub fn new(port: u16, token: String) -> anyhow::Result<Self> {
        if token.len() < MIN_TOKEN {
            bail!("the bridge token is too short");
        }
        Ok(Self {
            url: format!("http://127.0.0.1:{port}{PATH}"),
            token,
            thunderbird: None,
            thunderbird_absent: None,
            n1: None,
        })
    }

    /// Also declares N1 ([`crate::n1`]), the stdio MCP server started as `command` (an argv,
    /// normally this executable with `n1-mcp`).
    pub fn with_n1(mut self, command: Vec<String>) -> Self {
        self.n1 = Some(command);
        self
    }

    /// Whether [`Self::with_n1`] declared N1.
    pub fn has_n1(&self) -> bool {
        self.n1.is_some()
    }

    /// Also declares the owner's Thunderbird MCP server, `declaration` being the harness MCP
    /// declaration of the prototype's mail config, with only [`THUNDERBIRD_TOOLS`] admitted.
    pub fn with_thunderbird(mut self, declaration: Value) -> Self {
        self.thunderbird = Some(declaration);
        self
    }

    /// Records why Thunderbird is not declared (no mail config, or an invalid one), so that
    /// the coordinator's model can name the reason instead of guessing one.
    pub fn without_thunderbird(mut self, why: crate::capabilities::Undeclared) -> Self {
        self.thunderbird_absent = Some(why);
        self
    }

    /// Whether [`Self::with_thunderbird`] declared Thunderbird.
    pub fn has_thunderbird(&self) -> bool {
        self.thunderbird.is_some()
    }

    /// What this link declares, for the capability section: the bridge, Thunderbird or why
    /// not, N1 or not.
    pub fn declared(
        &self,
        declared: crate::capabilities::Declared,
    ) -> crate::capabilities::Declared {
        use crate::capabilities::Undeclared;
        let thunderbird = match (&self.thunderbird, &self.thunderbird_absent) {
            (Some(_), _) => None,
            (None, Some(why)) => Some(why.clone()),
            (None, None) => Some(Undeclared::MailConfigUnset),
        };
        declared
            .bridge(None)
            .thunderbird(thunderbird)
            .n1((!self.has_n1()).then_some(Undeclared::NoN1))
    }

    /// WithNav's MCP declaration of the bridge: Streamable HTTP, the token in a header the
    /// harness redacts, and only [`TOOLS`] admitted.
    pub fn scope(&self) -> anyhow::Result<withnav::mcp::config::ToolScope> {
        let mut servers = json!({SERVER: {
            "type": "http",
            "url": self.url,
            "headers": {"Authorization": format!("Bearer {}", self.token)},
            "startup_timeout_ms": 10_000,
            // Reading mail and proposing a workflow wait on the prototype's model.
            "call_timeout_ms": 300_000,
        }});
        if let Some(declaration) = &self.thunderbird {
            servers[THUNDERBIRD] = declaration.clone();
        }
        if let Some(command) = &self.n1 {
            // The user manager's address reaches `systemd-run`; XDG_* already passes through.
            let mut env = serde_json::Map::new();
            if let Ok(bus) = std::env::var("DBUS_SESSION_BUS_ADDRESS") {
                env.insert("DBUS_SESSION_BUS_ADDRESS".into(), bus.into());
            }
            servers[crate::n1::SERVER] = json!({
                "type": "stdio",
                "command": command,
                "env": env,
                "startup_timeout_ms": 20_000,
                "call_timeout_ms": 30_000,
            });
        }
        withnav::mcp::config::ToolScope::parse(
            &servers,
            &[
                (SERVER, &TOOLS),
                (THUNDERBIRD, &THUNDERBIRD_TOOLS),
                (crate::n1::SERVER, &[crate::n1::TOOL]),
            ],
        )
        // The harness message names the server, never the declaration's values.
        .map_err(anyhow::Error::msg)
    }
}

/// The MCP handler over the prototype's [`App`].
#[derive(Clone)]
struct PocTools {
    app: App,
}

/// One bridge tool: its name, what the model is told, whether it changes nothing, and the
/// JSON Schema of its arguments.
struct Spec {
    name: &'static str,
    description: &'static str,
    read_only: bool,
    properties: fn() -> Value,
    required: &'static [&'static str],
}

fn no_args() -> Value {
    json!({})
}
fn read_args() -> Value {
    json!({"days": {"type": "integer", "minimum": 1, "maximum": 90},
        "limit": {"type": "integer", "minimum": 1, "maximum": 30}})
}
fn question_args() -> Value {
    json!({"question": {"type": "string"}})
}
fn propose_args() -> Value {
    json!({"message": {"type": "string"},
        "replaces": {"type": "integer", "minimum": 1,
            "description": "The proposal_id of the pending proposal this one corrects."}})
}
fn task_args() -> Value {
    json!({"task_id": {"type": "string"}})
}
fn workflow_args() -> Value {
    json!({"workflow_id": {"type": "string"}})
}

const SPECS: [Spec; 10] = [
    Spec {
        name: "state",
        description: "Reads the prototype's current state: workflows, tasks, notifications, processed mail and trace. Does not change state.",
        read_only: true,
        properties: no_args,
        required: &[],
    },
    Spec {
        name: "mail_read",
        description: "Reads recent Thunderbird mail (mailbox read only), calls the model to classify it, and writes the results to the prototype's local state.",
        read_only: false,
        properties: read_args,
        required: &["days", "limit"],
    },
    Spec {
        name: "mail_ask",
        description: "Calls the model to answer a question about mail already stored in the prototype's local state, citing the mail used. Does not write state.",
        read_only: true,
        properties: question_args,
        required: &["question"],
    },
    Spec {
        name: "workflow_list",
        description: "Reads approved workflows and whether each is enabled. Does not change state.",
        read_only: true,
        properties: no_args,
        required: &[],
    },
    Spec {
        name: "workflow_propose",
        description: "Calls the prototype's model to create a workflow proposal. It only creates a pending proposal; it does not activate or approve it. Only the owner can approve or refuse it in the page. The prototype validates the proposal and asks its model for one repair; a proposal still invalid comes back with status \"invalid\", its errors and next_step: it is not pending, the owner cannot approve it, and any pending proposal stays as it was. Fix every listed error in a new call. When you correct or refine a proposal you made, always pass its proposal_id as replaces: it stays pending until the correction is saved, then becomes superseded and only the new one can be approved. An error names the proposal to correct instead.",
        read_only: false,
        properties: propose_args,
        required: &["message"],
    },
    Spec {
        name: "task_done",
        description: "Marque une tâche comme faite.",
        read_only: false,
        properties: task_args,
        required: &["task_id"],
    },
    Spec {
        name: "task_reopen",
        description: "Rouvre une tâche faite.",
        read_only: false,
        properties: task_args,
        required: &["task_id"],
    },
    Spec {
        name: "workflow_enable",
        description: "Active un workflow approuvé.",
        read_only: false,
        properties: workflow_args,
        required: &["workflow_id"],
    },
    Spec {
        name: "workflow_disable",
        description: "Désactive un workflow approuvé.",
        read_only: false,
        properties: workflow_args,
        required: &["workflow_id"],
    },
    Spec {
        name: "workflow_replay",
        description: "Rejoue les workflows approuvés et activés sur les mails déjà lus, ou \
            seulement celui de workflow_id. Ne lit pas Thunderbird et n'appelle pas le modèle.",
        read_only: false,
        properties: workflow_args,
        required: &[],
    },
];

fn tool(spec: &Spec) -> Tool {
    let schema = json!({"type": "object", "properties": (spec.properties)(),
        "required": spec.required, "additionalProperties": false});
    let Value::Object(schema) = schema else {
        unreachable!("a JSON object literal")
    };
    Tool::new(spec.name, spec.description, Arc::new(schema))
        .with_annotations(ToolAnnotations::new().read_only(spec.read_only))
}

/// A service's reply as a tool result: the success body, or the failure's body marked as an
/// error with its kind, so that the model sees the prototype's own French message.
fn result(reply: Reply) -> CallToolResult {
    match reply {
        Ok(body) => CallToolResult::structured(body),
        Err(failure) => {
            let mut body = failure.body;
            body["kind"] = json!(format!("{:?}", failure.kind));
            CallToolResult::structured_error(body)
        }
    }
}

fn bad_arguments(expected: &str) -> CallToolResult {
    CallToolResult::structured_error(
        json!({"error": format!("Arguments invalides : {expected} attendu."), "kind": "BadRequest"}),
    )
}

fn string_arg(args: &Value, name: &str) -> Option<String> {
    args[name].as_str().map(str::to_owned)
}

impl PocTools {
    async fn call(&self, name: &str, args: Value) -> CallToolResult {
        let app = &self.app;
        match name {
            "state" => CallToolResult::structured(app.view()),
            "workflow_list" => {
                CallToolResult::structured(json!({"workflows": app.view()["workflows"]}))
            }
            "mail_read" => match serde_json::from_value::<ReadRequest>(args) {
                Ok(request) => result(app.read_mail(request).await),
                Err(_) => bad_arguments("{\"days\": 1-90, \"limit\": 1-30}"),
            },
            "mail_ask" => result(app.ask(args.to_string().as_bytes()).await),
            "workflow_propose" => match serde_json::from_value::<ProposeRequest>(args) {
                // The pending proposal waits for the owner's decision in the page; nothing here
                // approves it.
                Ok(request) => result(app.propose(request).await.map(|body| {
                    let mut out = json!({"proposal_id": body["proposal_id"],
                        "explanation": body["explanation"], "workflow": body["workflow"],
                        "errors": body["errors"], "status": body["status"]});
                    // Present only on a valid correction: the card of that id is superseded.
                    // `next_step` only on an invalid proposal: what the model must fix.
                    for extra in ["replaces", "next_step"] {
                        if let Some(value) = body.get(extra) {
                            out[extra] = value.clone();
                        }
                    }
                    out
                })),
                Err(_) => {
                    bad_arguments("{\"message\": \"…\", \"replaces\": proposal_id facultatif}")
                }
            },
            "task_done" | "task_reopen" => match string_arg(&args, "task_id") {
                Some(id) => result(app.set_task(&id, name == "task_done")),
                None => bad_arguments("{\"task_id\": \"…\"}"),
            },
            "workflow_enable" | "workflow_disable" => match string_arg(&args, "workflow_id") {
                Some(id) => result(app.set_workflow(&id, name == "workflow_enable")),
                None => bad_arguments("{\"workflow_id\": \"…\"}"),
            },
            "workflow_replay" => result(app.replay(args.to_string().as_bytes())),
            _ => CallToolResult::error(vec![ContentBlock::text("unknown tool")]),
        }
    }
}

impl ServerHandler for PocTools {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(
            SPECS.iter().map(tool).collect(),
        ))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let args = Value::Object(request.arguments.clone().unwrap_or_default());
        Ok(self.call(&request.name, args).await.into())
    }
}

/// The bridge's routes for a prototype listening on `127.0.0.1:port`, over `app` (the
/// prototype's own instance) and behind `token`.
pub fn router(app: App, token: String, port: u16) -> Router {
    let config = StreamableHttpServerConfig::default()
        .with_allowed_hosts([format!("127.0.0.1:{port}"), format!("localhost:{port}")])
        .enforce_origin_validation();
    let service: StreamableHttpService<PocTools, LocalSessionManager> = StreamableHttpService::new(
        move || Ok(PocTools { app: app.clone() }),
        Default::default(),
        config,
    );
    let expected = Arc::<str>::from(format!("Bearer {token}"));
    Router::new()
        .nest_service(PATH, service)
        .route_layer(middleware::from_fn(move |request: Request, next: Next| {
            let expected = Arc::clone(&expected);
            async move { authorize(request, next, &expected).await }
        }))
}

async fn authorize(request: Request, next: Next, expected: &str) -> Response {
    // A browser always names its page's origin on these requests; no page may reach the
    // bridge, whatever it holds.
    if request.headers().contains_key(header::ORIGIN) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let given = request
        .headers()
        .get(header::AUTHORIZATION)
        .map(|v| v.as_bytes())
        .unwrap_or_default();
    if !constant_time_eq(given, expected.as_bytes()) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    next.run(request).await
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::{SPECS, tool};

    #[test]
    fn permission_relevant_tool_descriptions_and_hints_are_truthful() {
        for (name, description, read_only) in [
            ("state", "Does not change state", true),
            (
                "mail_read",
                "calls the model to classify it, and writes the results",
                false,
            ),
            ("mail_ask", "Does not write state", true),
            ("workflow_list", "Does not change state", true),
            (
                "workflow_propose",
                "only creates a pending proposal; it does not activate or approve it",
                false,
            ),
        ] {
            let spec = SPECS.iter().find(|spec| spec.name == name).unwrap();
            assert!(
                spec.description.contains(description),
                "{name}: {}",
                spec.description
            );
            assert_eq!(spec.read_only, read_only, "{name}");
            let exposed = tool(spec);
            assert_eq!(
                exposed.annotations.unwrap().read_only_hint,
                Some(read_only),
                "{name}"
            );
        }
    }
}
