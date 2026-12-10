//! PROTOTYPE: `assistant-poc-coordinator serve` runs the coordinator's session server on
//! loopback; `assistant-poc-coordinator pair` prints a one-time browser link to it. The
//! prototype's own server (`assistant-poc`, port 8790) is a separate process and is untouched.

use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::{Context, bail};
use assistant_poc_coordinator::bridge::{self, BridgeLink};
use assistant_poc_coordinator::capabilities::Undeclared;
use assistant_poc_coordinator::{
    COORDINATOR_MODEL_ENV, Coordinator, CoordinatorDirs, INSTINCT_URL_ENV, InstinctBridge,
    ModelBridge, instinct_unavailable,
};
use withnav::server::owner::{OwnerLock, OwnerPaths, PROTOCOL, Record, generate_token};

const PORT_ENV: &str = "ASSISTANT_POC_COORDINATOR_PORT";
const DEFAULT_PORT: u16 = 8791;
const POC_PORT_ENV: &str = "ASSISTANT_POC_PORT";
const DEFAULT_POC_PORT: u16 = 8790;
const MAIL_CONFIG_ENV: &str = "ASSISTANT_POC_MAIL_CONFIG";

#[tokio::main]
async fn main() {
    let command = std::env::args().nth(1).unwrap_or_else(|| "serve".into());
    let result = match command.as_str() {
        "serve" => serve().await,
        "pair" => pair().await,
        // The coordinator's MCP manager starts this as N1's stdio server.
        "n1-mcp" => {
            let prefix = match (std::env::args().nth(2).as_deref(), std::env::args().nth(3)) {
                (Some("--unit-prefix"), Some(prefix)) => prefix,
                _ => assistant_poc_coordinator::n1::UNIT_PREFIX.to_owned(),
            };
            assistant_poc_coordinator::n1::serve_stdio(&prefix).await
        }
        _ => Err(anyhow::anyhow!(
            "usage: assistant-poc-coordinator [serve|pair|n1-mcp]"
        )),
    };
    if let Err(error) = result {
        eprintln!("assistant-poc-coordinator: {error:#}");
        std::process::exit(1);
    }
}

fn owner_paths(dirs: &CoordinatorDirs) -> anyhow::Result<OwnerPaths> {
    OwnerPaths::resolve(&dirs.history_db())
}

async fn serve() -> anyhow::Result<()> {
    let dirs = CoordinatorDirs::user()?;
    dirs.check_apart_from_withnav()?;
    dirs.create()?;
    let bridge = ModelBridge::from_env()?;
    match &bridge {
        Some(bridge) => {
            bridge.write(&dirs)?;
            eprintln!(
                "assistant-poc-coordinator: model catalogue written to {} (key read from {})",
                dirs.models_path().display(),
                assistant_poc_model::KEY_ENV
            );
            eprintln!(
                "assistant-poc-coordinator: the coordinator runs on {}",
                bridge.coordinator_alias()
            );
        }
        None if !dirs.models_path().exists() => eprintln!(
            "assistant-poc-coordinator: no model configured; set {} and {} (key in {})",
            assistant_poc_model::URL_ENV,
            assistant_poc_model::NAME_ENV,
            assistant_poc_model::KEY_ENV
        ),
        None => {}
    }
    if bridge.is_none()
        && std::env::var(COORDINATOR_MODEL_ENV).is_ok_and(|model| !model.trim().is_empty())
    {
        eprintln!(
            "assistant-poc-coordinator: {COORDINATOR_MODEL_ENV} ignored: the coordinator model \
             joins the catalogue written from {}",
            assistant_poc_model::URL_ENV
        );
    }
    if bridge.is_none() && InstinctBridge::from_env()?.is_some() {
        eprintln!(
            "assistant-poc-coordinator: {INSTINCT_URL_ENV} ignored: the decision model joins the \
             catalogue written from {}",
            assistant_poc_model::URL_ENV
        );
    }
    if let Some(reason) = instinct_unavailable(&dirs) {
        eprintln!(
            "assistant-poc-coordinator: the permission flow has no decision model ({reason}); \
             every call no written rule covers asks the owner"
        );
    }

    let paths = owner_paths(&dirs)?;
    paths.ensure_dir()?;
    let Some(lock) = OwnerLock::try_acquire(&paths)? else {
        bail!(
            "a coordinator already owns {}; run `assistant-poc-coordinator pair`",
            paths.database.display()
        );
    };
    let _ = Record::remove(&paths);

    let port = match std::env::var(PORT_ENV) {
        Ok(raw) => raw
            .trim()
            .parse::<u16>()
            .with_context(|| format!("{PORT_ENV} must be a port number"))?,
        Err(_) => DEFAULT_PORT,
    };
    let bind = SocketAddr::from(([127, 0, 0, 1], port));
    let token = generate_token()?;
    let cache = Arc::new(withnav::provider::openai::ClientCache::new());
    let model = bridge.as_ref().map(ModelBridge::coordinator_alias);
    // The prototype's read-only tools, served by its own process (port ASSISTANT_POC_PORT,
    // 8790 by default) behind the bridge token both processes read from the 0600 file.
    let poc_port = match std::env::var(POC_PORT_ENV) {
        Ok(raw) => raw
            .trim()
            .parse::<u16>()
            .with_context(|| format!("{POC_PORT_ENV} must be a port number"))?,
        Err(_) => DEFAULT_POC_PORT,
    };
    let mut link = BridgeLink::new(poc_port, bridge::load_or_create_token(&dirs)?)?;
    // The owner's Thunderbird server, read-only tools only, from the prototype's mail config.
    if let Some(path) = std::env::var_os(MAIL_CONFIG_ENV) {
        match std::fs::read(&path)
            .map_err(|error| error.to_string())
            .and_then(|raw| {
                assistant_poc_mail::MailConfig::parse(&raw).map_err(|error| error.to_string())
            }) {
            Ok(config) => link = link.with_thunderbird(config.mcp_declaration().clone()),
            Err(error) => {
                eprintln!("assistant-poc-coordinator: Thunderbird tools disabled: {error}");
                link = link.without_thunderbird(Undeclared::MailConfigInvalid);
            }
        }
    }
    let exe = std::env::current_exe().context("cannot locate this executable for N1")?;
    link = link.with_n1(vec![exe.display().to_string(), "n1-mcp".into()]);
    let coordinator =
        Coordinator::start_with_bridge(&dirs, bind, token.clone(), model, cache, &link)?;
    let listener = tokio::net::TcpListener::bind(bind)
        .await
        .with_context(|| format!("cannot listen on {bind}"))?;
    let bound = listener.local_addr()?;
    let state = coordinator.state().clone();

    // The token reaches only this 0600 record, read back by `pair`; it is never printed.
    Record {
        protocol: PROTOCOL,
        build: env!("CARGO_PKG_VERSION").to_string(),
        instance: state.instance().to_string(),
        pid: std::process::id(),
        port: bound.port(),
        token,
        config_dir: dirs.config_dir.clone(),
        models_path: Some(dirs.models_path()),
        started_at: String::new(),
    }
    .write_to(&paths)?;
    eprintln!(
        "assistant-poc-coordinator: listening on http://{bound}, workspace {}; \
         run `assistant-poc-coordinator pair` for a browser link",
        coordinator.workspace().display()
    );

    let served = coordinator.serve(listener, shutdown_signal()).await;
    // Decision writes still on the blocking pool land before the lock is released, as in
    // `nav serve`: another owner must not open the database mid-write.
    let flows = state.flows().clone();
    let _ = tokio::task::spawn_blocking(move || flows.shutdown()).await;
    while !withnav::permission::store::wait_for_detached_writes(std::time::Duration::from_secs(10))
        .await
    {
        eprintln!("assistant-poc-coordinator: waiting for permission decisions to be written");
    }
    let _ = Record::remove(&paths);
    drop(lock);
    served
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}

/// Mints a single-use pairing code with the owner token from the 0600 record and prints the
/// browser link; the code expires after 60 s and the token itself is never shown.
async fn pair() -> anyhow::Result<()> {
    let dirs = CoordinatorDirs::user()?;
    let paths = owner_paths(&dirs)?;
    let record = Record::read_from(&paths).context("no running coordinator found")?;
    let base = format!("http://127.0.0.1:{}", record.port);
    let workspace = std::fs::canonicalize(&dirs.workspace)?;
    let response = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()?
        .post(format!("{base}/v1/pair"))
        .bearer_auth(&record.token)
        .json(&serde_json::json!({ "workspaces": [workspace] }))
        .send()
        .await
        .context("cannot reach the coordinator")?;
    if !response.status().is_success() {
        bail!("pairing refused (HTTP {})", response.status());
    }
    let body: serde_json::Value = response.json().await?;
    let code = body["code"].as_str().context("no pairing code")?;
    println!("{base}/#pair={code}");
    Ok(())
}
