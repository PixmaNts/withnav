//! PROTOTYPE: the assistant-poc coordinator. A WithNav harness session service composed for the
//! assistant (a French persona, the registry tools under WithNav's permission rules, its own
//! workspace and data), served by WithNav's own `/v1` session routes on a loopback listener of
//! its own, with the owner token and browser pairing those routes already enforce.
//!
//! Nothing here runs a turn, streams an event or decides a permission: the harness does. This
//! crate only chooses the composition and the directories, and narrows the routes with an outer
//! layer that refuses a session outside the coordinator's workspace and the per-session
//! permission bypass.

pub mod bridge;
pub mod capabilities;
pub mod n1;
pub mod proxy;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, bail};
use axum::Router;
use axum::body::Body;
use axum::extract::Request;
use axum::http::{Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use withnav::agent::definitions::{
    AgentAccess, AgentDefinition, AgentId, AgentMode, AgentSource, Agents,
};
use withnav::agent::host::{HostComposition, ToolCeiling};
use withnav::agent::instructions::RulesRoots;
use withnav::flows::profile::FlowProfile;
use withnav::provider::openai::ClientCache;
use withnav::server::{AppState, HttpConfig, WebConfig};
use withnav::session::{Service, SessionConfig};

/// The one primary agent the coordinator's sessions run as.
pub const AGENT: &str = "coordinator";

/// The first system message of every request: the coordinator's persona, versioned with the
/// code so that a change to it is reviewed like one.
pub const CONTRACT: &str = include_str!("../persona/contrat.md");

/// The coordinator agent's role prompt.
pub const ROLE: &str = include_str!("../persona/coordinateur.md");

/// What the model writing a compaction summary is told it is doing.
pub const SUMMARY_PROMPT: &str = "Tu écris la mémoire d'une conversation entre le propriétaire et \
son assistant : ce qu'il a demandé, ce qui a été décidé, ce qui reste à faire et pour quand. \
Garde exacts les noms, montants et dates.";

/// The registry tools a coordinator session may hold. Each one still goes through WithNav's
/// permission decision: with no rule a write, an edit, a command, a fetch or any access outside
/// the workspace asks the owner. `task` (subagents) is left out until a coordinator subagent
/// roster exists. The prototype's read-only capabilities join as MCP tools when the coordinator
/// is started with a bridge ([`Coordinator::start_with_bridge`], [`bridge::wire_names`]), and
/// the owner's own MCP servers with every tool they offer ([`add_owner_servers`]).
pub const TOOLS: [&str; 9] = [
    "read", "write", "edit", "grep", "glob", "fetch", "bash", "ask", "skill",
];

/// The provider name of the bridged catalogue; its model alias is `assistant-poc/<model>`, the
/// only form the harness accepts for a catalogue key.
const PROVIDER: &str = "assistant-poc";
/// Context window given to the bridged model: the prototype's variables do not carry one.
const BRIDGED_CONTEXT_WINDOW: u64 = 128_000;
/// The prototype's model endpoint is a full chat-completions URL; the harness wants its base.
const CHAT_SUFFIX: &str = "/chat/completions";
/// The largest create-session body the workspace check reads; the real one is a few hundred
/// bytes.
const MAX_CREATE_BODY: usize = 64 * 1024;

/// The coordinator's composition: its persona, the [`TOOLS`] ceiling, a roster of one agent, no
/// workspace instruction file (the persona is the only standing instruction) and WithNav's flow
/// profile, whose editor flows never fire because no session here has an editor. `model` is
/// the alias the agent prefers (the bridged one); `None` leaves the choice to `config.json`.
pub fn composition(model: Option<String>) -> Arc<HostComposition> {
    Arc::new(HostComposition {
        contract: Arc::from(CONTRACT),
        tools: ToolCeiling::only(TOOLS),
        agents: Some(Arc::new(Agents::from_definitions([AgentDefinition {
            id: AgentId::parse(AGENT).expect("a valid agent id"),
            description: "Coordinateur de l'assistant personnel".into(),
            mode: AgentMode::Primary,
            prompt: ROLE.into(),
            model,
            tools: Default::default(),
            access: AgentAccess::Full,
            source: AgentSource::Builtin,
            extra: Default::default(),
        }]))),
        local_instructions: false,
        flows: FlowProfile::withnav(),
        summary_prompt: Arc::from(SUMMARY_PROMPT),
        // The throwaway prototype has no persona grants to enforce: its ceiling is its policy.
        gate: None,
        default_agent: None,
    })
}

/// Where the coordinator keeps its configuration and data, and the folder its sessions work in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoordinatorDirs {
    /// `models.json`, `config.json`; never an API key, which comes from the environment.
    pub config_dir: PathBuf,
    /// The conversation database, permission rules and decisions, secrets, the owner record.
    pub data_dir: PathBuf,
    /// The only workspace a coordinator session may have.
    pub workspace: PathBuf,
}

impl CoordinatorDirs {
    pub const APP_NAME: &'static str = "assistant-poc-coordinator";

    /// The current user's: `~/.config/assistant-poc-coordinator`,
    /// `~/.local/share/assistant-poc-coordinator` and the workspace `~/.assistant`.
    pub fn user() -> anyhow::Result<Self> {
        let project = directories::ProjectDirs::from("", "", Self::APP_NAME)
            .context("cannot resolve the user's directories")?;
        let home = directories::BaseDirs::new().context("cannot resolve the home directory")?;
        Ok(Self {
            config_dir: project.config_dir().to_path_buf(),
            data_dir: project.data_dir().to_path_buf(),
            workspace: home.home_dir().join(".assistant"),
        })
    }

    /// Refuses a directory that is, contains or lies inside one of WithNav's own (`others`):
    /// the coordinator must never share WithNav's permission rules, conversations or keys.
    /// A lexical check on absolute paths, not a sandbox.
    pub fn check_apart_from(&self, others: &[PathBuf]) -> anyhow::Result<()> {
        for ours in [&self.config_dir, &self.data_dir, &self.workspace] {
            if !ours.is_absolute() {
                bail!("{} must be an absolute path", ours.display());
            }
            for other in others {
                if ours.starts_with(other) || other.starts_with(ours) {
                    bail!(
                        "{} overlaps WithNav's directory {}",
                        ours.display(),
                        other.display()
                    );
                }
            }
        }
        Ok(())
    }

    /// [`Self::check_apart_from`] WithNav's configured directories on this machine.
    pub fn check_apart_from_withnav(&self) -> anyhow::Result<()> {
        let withnav: Vec<PathBuf> = [
            withnav::provider::dirs::config_dir(),
            withnav::provider::dirs::data_dir(),
        ]
        .into_iter()
        .flatten()
        .collect();
        self.check_apart_from(&withnav)
    }

    /// Creates the three directories when missing, private to the user (0700 on Unix). An
    /// existing directory is kept as it is.
    pub fn create(&self) -> anyhow::Result<()> {
        for path in [&self.config_dir, &self.data_dir, &self.workspace] {
            let mut builder = std::fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
            builder
                .create(path)
                .with_context(|| format!("cannot create {}", path.display()))?;
        }
        Ok(())
    }

    pub fn history_db(&self) -> PathBuf {
        self.data_dir.join("coordinator.db")
    }

    /// The model catalogue: always the coordinator's own, never one found in the workspace.
    pub fn models_path(&self) -> PathBuf {
        self.config_dir.join("models.json")
    }

    /// No home directory for rules and skills: the owner's global instruction files and skills
    /// are their coding agents', not the coordinator's.
    pub fn session_config(&self) -> SessionConfig {
        SessionConfig {
            models_path: Some(self.models_path()),
            config_dir: self.config_dir.clone(),
            history_db: self.history_db(),
            data_dir: self.data_dir.clone(),
            rules_roots: RulesRoots::default(),
        }
    }
}

/// The coordinator agent's own model name, at the same endpoint and with the same key as
/// `ASSISTANT_POC_MODEL`. Unset, the coordinator runs on `ASSISTANT_POC_MODEL`.
pub const COORDINATOR_MODEL_ENV: &str = "ASSISTANT_POC_COORDINATOR_MODEL";

/// The prototype's model variables (`ASSISTANT_POC_MODEL_URL`, `ASSISTANT_POC_MODEL`) turned
/// into a WithNav model catalogue. The key stays in `ASSISTANT_POC_API_KEY`: the catalogue only
/// names that variable, and the harness reads it when it sends a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelBridge {
    /// The provider base URL, the prototype's URL without its `/chat/completions`.
    pub base_url: String,
    /// The prototype's own model (`ASSISTANT_POC_MODEL`), the one that reads mail.
    pub model: String,
    /// The coordinator agent's model (`ASSISTANT_POC_COORDINATOR_MODEL`) on the same provider;
    /// `None` runs the coordinator on [`Self::model`].
    pub coordinator: Option<String>,
    /// The owner's System One decision model, see [`InstinctBridge`]; `None` leaves the
    /// catalogue without one.
    pub instinct: Option<InstinctBridge>,
}

/// The provider name of the owner's System One decision model in the bridged catalogue.
const INSTINCT_PROVIDER: &str = "assistant-poc-instinct";
/// The System One decisions endpoint is `{base}/systemone`.
const SYSTEMONE_SUFFIX: &str = "/systemone";
/// The full URL of the owner's System One decisions endpoint (ending in `/systemone`).
pub const INSTINCT_URL_ENV: &str = "ASSISTANT_POC_INSTINCT_URL";
/// The decision model's name at that endpoint.
pub const INSTINCT_MODEL_ENV: &str = "ASSISTANT_POC_INSTINCT_MODEL";
/// The variable the harness reads the decision endpoint's key from when it sends a request.
pub const INSTINCT_KEY_ENV: &str = "ASSISTANT_POC_INSTINCT_API_KEY";

/// The owner's opt-in System One decision model (`ASSISTANT_POC_INSTINCT_URL`,
/// `ASSISTANT_POC_INSTINCT_MODEL`), added to the bridged catalogue with the `systemone` API.
///
/// WithNav's permission flow judges a call with no written rule through the Instinct layer,
/// which speaks only the System One decisions API (ADR 0003). Without such a model the flow
/// runs, fails with a provider error and falls back to the rules, so every call no rule covers
/// asks the owner (observed 2026-12 on a read-only Thunderbird `listAccounts` and a bash `ls`).
/// The chat model is never used in its place: the layer is only enabled when the owner also
/// assigns it in `config.json` (`"layers": {"instinct": "<alias>"}`, see [`Self::alias`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstinctBridge {
    /// The provider base URL, the endpoint without its `/systemone`.
    pub base_url: String,
    pub model: String,
}

impl InstinctBridge {
    /// `None` when either variable is unset or blank; an error when the URL is not a System One
    /// endpoint, since guessing its base would send the key elsewhere.
    pub fn from_env() -> anyhow::Result<Option<Self>> {
        match (env_value(INSTINCT_URL_ENV), env_value(INSTINCT_MODEL_ENV)) {
            (Some(url), Some(model)) => Self::new(&url, &model).map(Some),
            _ => Ok(None),
        }
    }

    pub fn new(systemone_url: &str, model: &str) -> anyhow::Result<Self> {
        let trimmed = systemone_url.trim_end_matches('/');
        let Some(base) = trimmed.strip_suffix(SYSTEMONE_SUFFIX) else {
            bail!("{INSTINCT_URL_ENV} must end with {SYSTEMONE_SUFFIX}");
        };
        if base.is_empty() || model.trim().is_empty() {
            bail!("the decision model needs a URL and a model name");
        }
        Ok(Self {
            base_url: base.to_owned(),
            model: model.trim().to_owned(),
        })
    }

    /// The decision model's alias in [`ModelBridge::catalog`], the value `layers.instinct`
    /// names.
    pub fn alias(&self) -> String {
        format!("{INSTINCT_PROVIDER}/{}", self.model)
    }
}

fn env_value(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

/// Why the permission flow has no decision model in this configuration, or `None` when the
/// Instinct layer resolves. Without one, every call no written rule covers asks the owner.
pub fn instinct_unavailable(dirs: &CoordinatorDirs) -> Option<String> {
    let models = match withnav::provider::config::load_models(
        Some(&dirs.models_path()),
        &dirs.workspace,
        &dirs.config_dir,
    ) {
        Ok((models, _)) => models,
        Err(error) => return Some(error.to_string()),
    };
    withnav::provider::layers::assigned(
        &models,
        &dirs.config_dir,
        withnav::provider::assignments::Layer::Instinct,
    )
    .err()
    .map(|error| error.to_string())
}

impl ModelBridge {
    /// `None` when either variable is unset or blank; an error when the URL is not a
    /// chat-completions endpoint, since guessing its base would send the key elsewhere.
    /// The owner's decision model joins from [`InstinctBridge::from_env`].
    pub fn from_env() -> anyhow::Result<Option<Self>> {
        let bridge = match (
            env_value(assistant_poc_model::URL_ENV),
            env_value(assistant_poc_model::NAME_ENV),
        ) {
            (Some(url), Some(model)) => Self::new(&url, &model)?,
            _ => return Ok(None),
        };
        let bridge = match env_value(COORDINATOR_MODEL_ENV) {
            Some(model) => bridge.with_coordinator(&model)?,
            None => bridge,
        };
        Ok(Some(match InstinctBridge::from_env()? {
            Some(instinct) => bridge.with_instinct(instinct),
            None => bridge,
        }))
    }

    pub fn with_instinct(mut self, instinct: InstinctBridge) -> Self {
        self.instinct = Some(instinct);
        self
    }

    pub fn new(chat_url: &str, model: &str) -> anyhow::Result<Self> {
        let trimmed = chat_url.trim_end_matches('/');
        let Some(base) = trimmed.strip_suffix(CHAT_SUFFIX) else {
            bail!(
                "{} must end with {CHAT_SUFFIX} to be used by the coordinator",
                assistant_poc_model::URL_ENV
            );
        };
        if base.is_empty() || model.trim().is_empty() {
            bail!("the bridged model needs a URL and a model name");
        }
        Ok(Self {
            base_url: base.to_owned(),
            model: model.trim().to_owned(),
            coordinator: None,
            instinct: None,
        })
    }

    /// Runs the coordinator agent on `model`, served by the same endpoint and key as
    /// [`Self::model`]; a blank name is refused rather than read as "no coordinator model".
    pub fn with_coordinator(mut self, model: &str) -> anyhow::Result<Self> {
        if model.trim().is_empty() {
            bail!("{COORDINATOR_MODEL_ENV} names no model");
        }
        self.coordinator = Some(model.trim().to_owned());
        Ok(self)
    }

    /// The prototype model's alias in [`Self::catalog`].
    pub fn alias(&self) -> String {
        format!("{PROVIDER}/{}", self.model)
    }

    /// The alias the coordinator agent runs on: its own model when one is set, else
    /// [`Self::alias`].
    pub fn coordinator_alias(&self) -> String {
        match &self.coordinator {
            Some(model) => format!("{PROVIDER}/{model}"),
            None => self.alias(),
        }
    }

    /// The catalogue: one provider whose key is read from `ASSISTANT_POC_API_KEY`, its chat
    /// models (the prototype's, and the coordinator's when [`Self::coordinator`] is set), and
    /// the owner's decision model on its own provider when [`Self::instinct`] is set.
    pub fn catalog(&self) -> Value {
        let chat = |model: &str| {
            json!({
                "provider": PROVIDER,
                "model": model,
                "context_window": BRIDGED_CONTEXT_WINDOW,
                "supports_tools": true,
                "variants": {},
            })
        };
        let mut catalog = json!({
            "providers": {PROVIDER: {
                "base_url": self.base_url,
                "api_key_env": assistant_poc_model::KEY_ENV,
                "headers": {},
            }},
            "models": {self.alias(): chat(&self.model)},
        });
        if let Some(model) = &self.coordinator {
            catalog["models"][self.coordinator_alias()] = chat(model);
        }
        if let Some(instinct) = &self.instinct {
            catalog["providers"][INSTINCT_PROVIDER] = json!({
                "base_url": instinct.base_url,
                "api_key_env": INSTINCT_KEY_ENV,
                "headers": {},
            });
            catalog["models"][instinct.alias()] = json!({
                "provider": INSTINCT_PROVIDER,
                "model": instinct.model,
                "api": "systemone",
                "supports_tools": false,
            });
        }
        catalog
    }

    /// Writes [`Self::catalog`] as the coordinator's `models.json` (0600, atomic rename).
    pub fn write(&self, dirs: &CoordinatorDirs) -> anyhow::Result<()> {
        let text = serde_json::to_string_pretty(&self.catalog())?;
        write_private(&dirs.models_path(), text.as_bytes())
    }
}

/// Seeds `config.json` with the coordinator as default agent when it is missing, then refuses
/// a configuration that would run sessions without WithNav's permission checks (`yolo`) or as
/// another agent.
pub fn prepare_settings(dirs: &CoordinatorDirs) -> anyhow::Result<()> {
    let path = dirs.config_dir.join("config.json");
    if !path.exists() {
        write_private(
            &path,
            json!({"default_agent": AGENT}).to_string().as_bytes(),
        )?;
    }
    let settings = withnav::settings::load(&dirs.config_dir)
        .map_err(|e| anyhow::anyhow!("cannot read {}: {e}", path.display()))?;
    if settings.yolo().map_err(anyhow::Error::msg)? {
        bail!(
            "{} turns yolo on; the coordinator never runs without permission checks",
            path.display()
        );
    }
    let agent = settings.default_agent().map_err(anyhow::Error::msg)?;
    if agent != AGENT {
        bail!(
            "{} names default_agent {agent:?}; the coordinator's sessions run as {AGENT:?}",
            path.display()
        );
    }
    Ok(())
}

/// The MCP server ids the coordinator declares itself: an owner server may not take one, even
/// when that server is not configured on this machine, so that a name never means two servers.
pub const RESERVED_MCP_SERVERS: [&str; 3] = [bridge::SERVER, bridge::THUNDERBIRD, n1::SERVER];

/// The owner's own MCP servers: the `mcp` object of the coordinator's `config.json`, in
/// WithNav's own MCP format (the one `nav serve` reads from WithNav's `config.json`). `None`
/// when the key is absent.
pub fn owner_mcp_servers(dirs: &CoordinatorDirs) -> anyhow::Result<Option<Value>> {
    let path = dirs.config_dir.join("config.json");
    let settings = withnav::settings::load(&dirs.config_dir)
        .map_err(|e| anyhow::anyhow!("cannot read {}: {e}", path.display()))?;
    Ok(settings.as_object().get("mcp").cloned())
}

/// Adds the owner's servers (`servers`, see [`owner_mcp_servers`]) to `scope`: every tool each
/// one offers, except those its `tools` globs deny, still behind WithNav's permission decision
/// and tool-only (no resources, prompts or app calls). A reserved id, an id already in the
/// scope or an invalid declaration refuses the whole configuration; the message names the
/// server, never a value of its declaration. Returns the ids added.
pub fn add_owner_servers(
    scope: &mut withnav::mcp::config::ToolScope,
    servers: &Value,
) -> anyhow::Result<std::collections::BTreeSet<String>> {
    if let Some(reserved) = servers.as_object().and_then(|map| {
        map.keys()
            .find(|id| RESERVED_MCP_SERVERS.contains(&id.as_str()))
    }) {
        bail!("mcp: {reserved}: this MCP server id is reserved by the coordinator");
    }
    let added = scope
        .add_configured(servers)
        .map_err(|error| anyhow::anyhow!("mcp: {error}"))?;
    Ok(added.into_iter().collect())
}

fn write_private(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    use std::io::Write;
    let dir = path.parent().context("a file path has a parent")?;
    let staged = dir.join(format!(
        ".{}.new",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("file")
    ));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options
        .open(&staged)
        .with_context(|| format!("cannot write {}", staged.display()))?;
    file.write_all(bytes)?;
    file.sync_all()?;
    std::fs::rename(&staged, path).with_context(|| format!("cannot write {}", path.display()))?;
    Ok(())
}

/// The coordinator's running session service and the HTTP state over it.
#[derive(Clone)]
pub struct Coordinator {
    state: AppState,
    workspace: PathBuf,
}

impl Coordinator {
    /// Starts the session service over `dirs` (which must exist, see
    /// [`CoordinatorDirs::create`]) and prepares WithNav's routes for `bind` behind `token`.
    /// `model` is the alias the coordinator agent prefers, see [`composition`].
    /// `bind` must be a loopback address and `token` at least 32 characters: the routes are
    /// never served without the owner token. The owner's own MCP servers, declared under
    /// `mcp` in the coordinator's `config.json` ([`owner_mcp_servers`]), are started with or
    /// without a bridge, and a declaration that cannot be admitted stops the start.
    pub fn start(
        dirs: &CoordinatorDirs,
        bind: SocketAddr,
        token: String,
        model: Option<String>,
        cache: Arc<ClientCache>,
    ) -> anyhow::Result<Self> {
        Self::start_inner(dirs, bind, token, model, cache, None)
    }

    /// [`Self::start`] with the prototype's MCP bridge declared through WithNav's MCP manager:
    /// its tools join the ceiling and, like every other tool, run only after WithNav's
    /// permission decision (no rule means the owner is asked; a refusal is final).
    pub fn start_with_bridge(
        dirs: &CoordinatorDirs,
        bind: SocketAddr,
        token: String,
        model: Option<String>,
        cache: Arc<ClientCache>,
        bridge: &bridge::BridgeLink,
    ) -> anyhow::Result<Self> {
        Self::start_inner(dirs, bind, token, model, cache, Some(bridge))
    }

    fn start_inner(
        dirs: &CoordinatorDirs,
        bind: SocketAddr,
        token: String,
        model: Option<String>,
        cache: Arc<ClientCache>,
        bridge: Option<&bridge::BridgeLink>,
    ) -> anyhow::Result<Self> {
        if !bind.ip().is_loopback() {
            bail!("the coordinator only listens on loopback, not {bind}");
        }
        if token.len() < 32 {
            bail!("the owner token is too short");
        }
        prepare_settings(dirs)?;
        let owner = owner_mcp_servers(dirs)?;
        let workspace = std::fs::canonicalize(&dirs.workspace)
            .with_context(|| format!("cannot resolve {}", dirs.workspace.display()))?;
        let mut host = composition(model);
        let mut declared = capabilities::Declared::registry();
        declared = match bridge {
            Some(bridge) => bridge.declared(declared),
            None => {
                let none = Some(capabilities::Undeclared::NoBridge);
                declared
                    .bridge(none.clone())
                    .thunderbird(none.clone())
                    .n1(none)
            }
        };
        let service = if bridge.is_none() && owner.is_none() {
            let hooks = capabilities::CapabilityHooks::new(Arc::clone(&host), declared);
            Service::with_composition(dirs.session_config(), Arc::new(hooks), host, cache)?
        } else {
            let mut names: std::collections::BTreeSet<String> =
                TOOLS.iter().map(|name| (*name).to_owned()).collect();
            let mut scope = match bridge {
                None => withnav::mcp::config::ToolScope::default(),
                Some(bridge) => {
                    names.extend(bridge::wire_names());
                    if bridge.has_thunderbird() {
                        names.extend(bridge::thunderbird_wire_names());
                    }
                    if bridge.has_n1() {
                        names.insert(format!("mcp__{}__{}", n1::SERVER, n1::TOOL));
                    }
                    bridge.scope()?
                }
            };
            let mcp_servers = match &owner {
                None => Default::default(),
                Some(servers) => add_owner_servers(&mut scope, servers).with_context(|| {
                    format!("{}", dirs.config_dir.join("config.json").display())
                })?,
            };
            let declared = declared.owner_servers(&mcp_servers);
            Arc::make_mut(&mut host).tools = if mcp_servers.is_empty() {
                ToolCeiling::Only(names)
            } else {
                ToolCeiling::OnlyWithServers { names, mcp_servers }
            };
            let hooks = capabilities::CapabilityHooks::new(Arc::clone(&host), declared);
            Service::with_composition_and_mcp(
                dirs.session_config(),
                Arc::new(hooks),
                host,
                cache,
                scope,
            )?
        };
        let http = HttpConfig {
            bind,
            allow_non_loopback: false,
            bearer_token: Some(token),
            web: Some(WebConfig {
                launch_workspaces: vec![workspace.clone()],
            }),
        };
        Ok(Self {
            state: AppState::from_service(service, http),
            workspace,
        })
    }

    pub fn state(&self) -> &AppState {
        &self.state
    }

    /// The canonical workspace every session must name.
    pub fn workspace(&self) -> &Path {
        &self.workspace
    }

    /// Serves WithNav's routes on `listener` under [`guard`] until `shutdown` resolves, then
    /// ends every session.
    pub async fn serve(
        self,
        listener: tokio::net::TcpListener,
        shutdown: impl std::future::Future<Output = ()> + Send + 'static,
    ) -> anyhow::Result<()> {
        let workspace = self.workspace.clone();
        withnav::server::routes::serve_wrapped_until(
            self.state,
            listener,
            move |router| guard(router, workspace),
            shutdown,
        )
        .await?;
        Ok(())
    }
}

/// The coordinator's narrowing of WithNav's routes: a session is created or resumed only in
/// `workspace`, the per-session permission bypass (its route and its `/bypass` command) is
/// refused, so a write always reaches WithNav's rules and the owner's answer, and the direct
/// MCP routes (`/v1/mcp/{server}/...`) are refused, so an MCP tool runs only in a session.
pub fn guard(router: Router, workspace: PathBuf) -> Router {
    let workspace = Arc::new(workspace);
    router.layer(middleware::from_fn(move |request: Request, next: Next| {
        let workspace = Arc::clone(&workspace);
        async move { check(request, next, &workspace).await }
    }))
}

async fn check(request: Request, next: Next, workspace: &Path) -> Response {
    // A direct MCP call or resource read would reach the bridge without a session's
    // permission decision; only the status listing stays open.
    if request.uri().path().starts_with("/v1/mcp/") {
        return refuse("the coordinator's MCP tools run only inside a session");
    }
    if request.method() != Method::POST {
        return next.run(request).await;
    }
    let path = request.uri().path().to_owned();
    let session_route = path.strip_prefix("/v1/sessions/");
    if session_route.is_some_and(|rest| rest.ends_with("/bypass")) {
        return refuse("the coordinator does not allow the permission bypass");
    }
    let commands = session_route.is_some_and(|rest| rest.ends_with("/commands"));
    if path != "/v1/sessions" && !commands {
        return next.run(request).await;
    }
    let (parts, body) = request.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, MAX_CREATE_BODY).await else {
        return (StatusCode::PAYLOAD_TOO_LARGE, "body too large").into_response();
    };
    // An unparsable body goes on to the route, which answers it with WithNav's own error.
    if let Ok(value) = serde_json::from_slice::<Value>(&bytes) {
        if commands {
            let name = value["name"].as_str().unwrap_or_default();
            if name.trim_start_matches('/') == "bypass" {
                return refuse("the coordinator does not allow the permission bypass");
            }
        } else if value["workspace"]
            .as_str()
            .is_some_and(|ws| Path::new(ws) != workspace)
        {
            return refuse("the coordinator only works in its own workspace");
        }
    }
    next.run(Request::from_parts(parts, Body::from(bytes)))
        .await
}

fn refuse(why: &str) -> Response {
    (
        StatusCode::FORBIDDEN,
        axum::Json(json!({"error": "forbidden", "message": why})),
    )
        .into_response()
}
