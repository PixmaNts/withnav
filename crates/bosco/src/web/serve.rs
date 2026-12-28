//! `bosco serve`: the engine host and the personas' conversations on one listener, until
//! SIGINT or SIGTERM.

use std::net::SocketAddr;
use std::sync::Arc;

use bosco_engine::{Engine, EngineError};
use tokio::task::JoinSet;

use super::{Conversations, HostConfig, HostState, no_authentication, router};
use crate::BoscoDirs;
use crate::persona_host::PersonaHost;
use crate::public_access::{self, PublicAccess};
use crate::restart::Restarter;
use crate::telegram::TelegramRuntime;
use crate::update::check::Updater;

/// Open engine.db (creating it in a new home), start one session service per conversational
/// persona, and serve the web app and API on `listen`. On a signal, the personas' sessions are
/// closed first (each ends its event stream), then the listener drains. `home` is the explicit
/// `--home` (or `BOSCO_HOME`) the host runs on: only such a host, under the systemd unit
/// `install-service` wrote for it, may update itself. `flags` holds the public address and the
/// trusted proxies given on the command line: each wins over `bosco.json`.
pub async fn serve(
    dirs: BoscoDirs,
    home: Option<std::path::PathBuf>,
    listen: SocketAddr,
    flags: PublicAccess,
) -> anyhow::Result<bool> {
    let token = bearer()?;
    dirs.create()?;
    let access = public_access(&dirs, &flags)?;
    let engine = open_home(&dirs).await?;
    // Each persona with its own conversation database, composition and granted MCP servers, and
    // the model `config.json` assigns to it unless a conversation picks one.
    let personas = PersonaHost::start(&dirs, None, &engine)?;
    // Administration: the host materialises the owner's catalogue and assignments into the two
    // files the personas' sessions already read, keeps their keys in the home's private store, and
    // reports the personas' own model choices.
    engine.set_admin_environment(personas.admin_environment());
    let telegram = telegram_runtime();
    let (listener, config) = bind(listen, &access).await?;
    let updates = Updater::for_host(home.as_deref(), &dirs.data_dir, config.listen);
    let updates = Arc::new(updates);
    // Held as long as this host lets everybody in, for `health` in another process.
    let _open_mark = warn_if_open(&dirs, &config)?;
    let restarter = Restarter::of_this_process();
    let conversations = Conversations::from_host(&personas);
    let mut state = HostState::new(engine.clone(), dirs.browser_db(), token, &config)
        .map_err(anyhow::Error::msg)?
        .with_conversations(conversations)
        .with_bosco_dirs(&dirs)
        .with_telegram(telegram.clone())
        .with_restarter(restarter.clone())
        .with_updates(updates.clone())
        .with_trusted_proxies(access.trusted_proxies.clone(), flags.clone());
    if dirs.authentication_off {
        state = state
            .without_authentication(&config)
            .map_err(anyhow::Error::msg)?;
    }
    // A failed startup must not consume an update or start a billable persona turn: nothing
    // runs before this point.
    let acting = start_acting(&engine, &state);
    let lingering = start_lingering(&engine, &state, &personas, telegram, updates);
    print_address(&config, &access, &flags, dirs.authentication_off);
    let restart = restarter.clone();
    listen_until_stopped(listener, state, restart, acting, personas).await?;
    drop(lingering);
    Ok(restarter.was_requested())
}

/// Serves until a signal or a restart asked from the page, then stops what runs.
async fn listen_until_stopped(
    listener: tokio::net::TcpListener,
    state: HostState,
    restart: Arc<Restarter>,
    acting: JoinSet<()>,
    personas: PersonaHost,
) -> anyhow::Result<()> {
    let stopping = state.clone();
    axum::serve(
        listener,
        router(state).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        tokio::select! {
            () = shutdown() => {}
            () = restart.requested() => eprintln!("restarting, as asked from the page"),
        }
        // What acts is stopped before the personas close, their tools going with them. A run cut
        // off here is taken up at the next start, and a call recorded as sent is not sent again.
        drop(acting);
        stopping.stop_auto_tasks().await;
        personas.stop_agent_works().await;
        // An open event stream ends only with its session: closing them first lets the
        // listener drain instead of waiting on the browsers.
        personas.close().await;
    })
    .await?;
    Ok(())
}

/// The listener, and the configuration of what browsers reach through it.
async fn bind(
    listen: SocketAddr,
    access: &PublicAccess,
) -> anyhow::Result<(tokio::net::TcpListener, HostConfig)> {
    let listener = tokio::net::TcpListener::bind(listen).await?;
    // The bound address, so `--listen 127.0.0.1:0` derives the origin of the real port.
    let config = HostConfig {
        listen: listener.local_addr()?,
        public_origin: access.public_origin.clone(),
    };
    Ok((listener, config))
}

/// How browsers reach this host: what `bosco.json` says, the command line winning.
fn public_access(dirs: &BoscoDirs, flags: &PublicAccess) -> anyhow::Result<PublicAccess> {
    let (saved, _) =
        crate::settings::read_public_access(&dirs.config_dir).map_err(anyhow::Error::msg)?;
    saved.with(flags).map_err(anyhow::Error::msg)
}

/// The read-only bearer token, from the systemd credential `host-token` or, when it is absent,
/// `BOSCO_TOKEN`.
fn bearer() -> anyhow::Result<String> {
    let token = crate::credentials::credential_or_env(
        crate::credentials::HOST_TOKEN_CREDENTIAL,
        crate::service::BEARER_ENV,
    )?
    .ok_or_else(|| {
        anyhow::anyhow!("the host-token credential or BOSCO_TOKEN must be set before serving")
    })?;
    crate::auth::validate_token(&token).map_err(anyhow::Error::msg)?;
    Ok(token)
}

/// engine.db, opened and brought in line with the home before anything serves or acts.
async fn open_home(dirs: &BoscoDirs) -> anyhow::Result<Engine> {
    // A vault whose key file is unfit stops the start; a locked one is only reported.
    let vault = crate::vault::status(&dirs.config_dir)?;
    if vault.state.is_locked() {
        eprintln!("secrets vault: {}", vault.state.as_str());
    }
    // Before the engine opens: its file is what tells a used home from a new one.
    crate::persona_lifecycle::begin_new_home(dirs).map_err(anyhow::Error::msg)?;
    let engine = Engine::open(dirs.engine_db()).map_err(|error| match error {
        EngineError::OtherVersion(why) => {
            anyhow::anyhow!("{why}, with {}", dirs.a_new_bosco())
        }
        other => other.into(),
    })?;
    // bosco.json is what the owner chose; engine.db follows it before anything reads a day.
    let (zone, _) =
        crate::settings::read_time_zone(&dirs.config_dir).map_err(anyhow::Error::msg)?;
    engine.set_owner_zone(zone).await?;
    // Before anything that acts: a home just restored does nothing its source may have done since.
    crate::restored::settle(dirs, &engine).await?;
    fail_cut_off_delegations(&engine).await;
    write_model_files(dirs, &engine);
    // The personas the owner deleted since the last start: their databases are open in no service
    // now, so what they hold is erased before any other persona is served.
    for line in crate::persona_lifecycle::finish_deletions(dirs, &engine).await {
        eprintln!("personas: {line}");
    }
    Ok(engine)
}

/// engine.db is this process's alone, and a delegation lives only inside the tool call of the
/// host that ran it: one still running now was cut off when a previous server stopped. It is
/// failed with that reason, never run again. Before the personas start, so no delegation of this
/// server is running yet.
async fn fail_cut_off_delegations(engine: &Engine) {
    match engine.fail_interrupted_delegations().await {
        Ok(0) => {}
        Ok(failed) => eprintln!("failed {failed} delegations a previous server left running"),
        Err(error) => {
            tracing::error!(%error, "failing interrupted delegations at start failed; serving anyway");
        }
    }
}

/// engine.db holds the model catalogue and the assignments: the files the sessions read are
/// written again from it, which completes a save cut off before them. A file that cannot be
/// written does not stop the start: the screen says it is out of date.
fn write_model_files(dirs: &BoscoDirs, engine: &Engine) {
    let files = crate::admin::HostAdmin::new(
        dirs.config_dir.clone(),
        dirs.models_path(),
        dirs.personas_dir.clone(),
        crate::personas::Roster::builtin(),
        Default::default(),
    );
    if let Err(error) = engine.write_admin_files(&files) {
        tracing::error!(%error, "writing the model files from the database failed");
    }
}

/// The bot token comes from the environment and is never printed. A channel that names a secret
/// refuses only its own start (for example a locked vault); the host keeps serving so the owner
/// can diagnose it from the screen and health.
fn telegram_runtime() -> Arc<TelegramRuntime> {
    let outer = crate::telegram::outer_token();
    let api = std::env::var_os(crate::telegram::API_ENV);
    Arc::new(TelegramRuntime::new(outer, api, false))
}

/// Says that everybody is let in, when authentication is off; the mark tells `health`.
fn warn_if_open(
    dirs: &BoscoDirs,
    config: &HostConfig,
) -> anyhow::Result<Option<impl Sized + use<>>> {
    if !dirs.authentication_off {
        return Ok(None);
    }
    // Two copies on purpose: the block cannot be missed on a terminal, and `BOSCO_LOG` cannot
    // silence it; the log's own line has a level and a date.
    eprintln!(
        "{}",
        no_authentication::warning(Some(config), &dirs.config_dir)
    );
    tracing::warn!(
        "authentication is off: whoever can reach {} controls Bosco, its tools, its files and \
         its secrets",
        no_authentication::address(config)
    );
    // Without it, `health` could say that an open host asks for something.
    Ok(Some(crate::health::mark_authentication_off(
        &dirs.data_dir,
    )?))
}

/// What acts for the owner, stopped before the personas close.
fn start_acting(engine: &Engine, state: &HostState) -> JoinSet<()> {
    // No scheduler: it starts once the listener is bound, so the web app is served while the runs
    // a previous server left are run; a tool step waits there, within its own time, for its
    // persona's MCP server to be ready.
    let mut acting = engine.run_workers();
    // The installed HTTP input sources: due occurrences claimed and fetched in their own tasks,
    // bounded so one slow fetch never blocks the others.
    acting.spawn(crate::source_schedule::run_source_schedule(engine.clone()));
    // The automatic-task loop: starts the eligible tasks assigned to personas whose switch is on
    // under the host's bounds, after failing any task lock that expired past its margin.
    acting.spawn(state.clone().run_auto_tasks());
    acting
}

/// What goes on until the listener has drained.
fn start_lingering(
    engine: &Engine,
    state: &HostState,
    personas: &PersonaHost,
    telegram: Arc<TelegramRuntime>,
    updates: Arc<Updater>,
) -> JoinSet<()> {
    let mut lingering = JoinSet::new();
    lingering.spawn(engine.clone().run_reminders());
    // A broken app is suspended there, after the start: it never holds Bosco up.
    let apps = Arc::clone(&personas.core().apps);
    lingering.spawn(async move {
        Arc::clone(&apps).start().await;
        apps.watch_inbox().await;
    });
    lingering.spawn(personas.run_scheduled_tasks(engine.clone()));
    // The nightly backup, written off the runtime when one is due.
    if let Some(backups) = state.automatic_backups() {
        lingering.spawn(backups.run());
    }
    // Once a day, only when this host may update itself; a failed check is logged, never fatal.
    lingering.spawn(updates.run_daily());
    // The owner's Telegram places, only when config/telegram.json opts in; the bot token is
    // never printed. Polled only once the listener is bound, so a host that fails to start never
    // reads or answers a Telegram message.
    lingering.spawn(telegram.supervise(personas, engine.clone()));
    lingering
}

fn print_address(config: &HostConfig, access: &PublicAccess, flags: &PublicAccess, open: bool) {
    let url = config.public_origin.clone();
    let url = url.unwrap_or_else(|| format!("http://{}", config.listen));
    eprintln!("Bosco listening on http://{}", config.listen);
    print_public_access(access, flags);
    if open {
        eprintln!("open {url}");
    } else {
        eprintln!("pair a browser: bosco pair --url {url}");
    }
}

/// The public address and the trusted proxies in use, and where each comes from; nothing for a
/// host reached at its own address.
fn print_public_access(access: &PublicAccess, flags: &PublicAccess) {
    let from = |given: bool, option: &'static str| {
        if given { option } else { "config/bosco.json" }
    };
    if let Some(origin) = &access.public_origin {
        let source = from(flags.public_origin.is_some(), "--public-origin");
        eprintln!("public address: {origin} ({source})");
        if access.trusted_proxies.is_empty() {
            eprintln!(
                "warning: a public address is set without a trusted proxy: all browsers count as \
                 one client, the proxy; give its address with --trusted-proxy or \
                 public_access.trusted_proxies in config/bosco.json"
            );
        }
    }
    if !access.trusted_proxies.is_empty() {
        let source = from(!flags.trusted_proxies.is_empty(), "--trusted-proxy");
        eprintln!(
            "trusted proxies: {} ({source})",
            public_access::listed(&access.trusted_proxies)
        );
    }
}

async fn shutdown() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = term.recv() => {}
                }
            }
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
