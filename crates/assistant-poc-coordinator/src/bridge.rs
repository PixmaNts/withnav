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
//! Only read-only tools are offered: `state` and `workflow_list`.

use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, bail};
use assistant_poc_app::App;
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
/// The original MCP names the bridge offers, all read-only.
pub const TOOLS: [&str; 2] = ["state", "workflow_list"];
/// The token file, in the coordinator's data directory.
const TOKEN_FILE: &str = "poc-mcp.token";
/// The shortest token accepted from the file: [`withnav::server::owner::generate_token`]
/// writes 64 hex characters.
const MIN_TOKEN: usize = 32;

/// The wire names of [`TOOLS`] as the coordinator's model sees them.
pub fn wire_names() -> impl Iterator<Item = String> {
    TOOLS.iter().map(|tool| format!("mcp__{SERVER}__{tool}"))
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
        })
    }

    /// WithNav's MCP declaration of the bridge: Streamable HTTP, the token in a header the
    /// harness redacts, and only [`TOOLS`] admitted.
    pub fn scope(&self) -> anyhow::Result<withnav::mcp::config::ToolScope> {
        withnav::mcp::config::ToolScope::parse(
            &json!({SERVER: {
                "type": "http",
                "url": self.url,
                "headers": {"Authorization": format!("Bearer {}", self.token)},
                "startup_timeout_ms": 10_000,
                "call_timeout_ms": 30_000,
            }}),
            &[(SERVER, &TOOLS)],
        )
        .map_err(anyhow::Error::msg)
    }
}

/// The MCP handler over the prototype's [`App`].
#[derive(Clone)]
struct PocTools {
    app: App,
}

fn tool(name: &'static str, description: &'static str) -> Tool {
    let schema = json!({"type": "object", "properties": {}, "additionalProperties": false});
    let Value::Object(schema) = schema else {
        unreachable!("a JSON object literal")
    };
    Tool::new(name, description, Arc::new(schema))
        .with_annotations(ToolAnnotations::new().read_only(true))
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
        Ok(ListToolsResult::with_all_items(vec![
            tool(
                "state",
                "L'état courant du prototype : workflows, tâches, notifications, mails lus, \
                 trace. Lecture seule.",
            ),
            tool(
                "workflow_list",
                "Les workflows approuvés, avec leur état activé ou non. Lecture seule.",
            ),
        ]))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let view = self.app.view();
        let body = match &*request.name {
            "state" => view,
            "workflow_list" => json!({"workflows": view["workflows"]}),
            _ => {
                return Ok(CallToolResult::error(vec![ContentBlock::text("unknown tool")]).into());
            }
        };
        Ok(CallToolResult::structured(body).into())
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
