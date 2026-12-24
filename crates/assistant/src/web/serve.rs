//! `bosco serve`: the engine host and the personas' conversations on one listener, until
//! SIGINT or SIGTERM.

use std::net::SocketAddr;

use assistant_engine::Engine;

use super::{Conversations, HostConfig, HostState, router};
use crate::AssistantDirs;
use crate::grants::Presence;
use crate::persona_host::PersonaHost;
use crate::public_access::{self, PublicAccess};

/// Open engine.db (creating or upgrading it), start one session service per conversational
/// persona, and serve the web app and API on `listen`. The read-only bearer token comes from the
/// systemd credential `host-token` or, when it is absent, `BOSCO_TOKEN`. On a signal, the
/// personas' sessions are closed first (each ends its event stream), then the listener drains.
/// `home` is the explicit `--home` (or `BOSCO_HOME`) the host runs on: only such a host, under
/// the systemd unit `install-service` wrote for it, may update itself. `flags` holds the public
/// address and the trusted proxies given on the command line: each wins over `bosco.json`.
pub async fn serve(
    dirs: AssistantDirs,
    home: Option<std::path::PathBuf>,
    listen: SocketAddr,
    flags: PublicAccess,
) -> anyhow::Result<bool> {
    let token = crate::credentials::credential_or_env(
        crate::credentials::HOST_TOKEN_CREDENTIAL,
        crate::service::BEARER_ENV,
    )?
    .ok_or_else(|| {
        anyhow::anyhow!("the host-token credential or BOSCO_TOKEN must be set before serving")
    })?;
    crate::auth::validate_token(&token).map_err(anyhow::Error::msg)?;
    dirs.check_apart_from_withnav()?;
    dirs.create()?;
    // Again once the directories exist: creating them follows whatever the missing part of a
    // path had become in between.
    dirs.check_apart_from_withnav()?;
    let (saved, _) =
        crate::settings::read_public_access(&dirs.config_dir).map_err(anyhow::Error::msg)?;
    let access = saved.with(&flags).map_err(anyhow::Error::msg)?;
    // The encrypted secrets vault: validate the key configuration, migrate a legacy plaintext
    // store when a key is available, and report a locked vault without stopping the host.
    let vault_start = crate::vault::startup(&dirs.config_dir)?;
    if vault_start.migrated > 0 {
        eprintln!(
            "secrets vault: migrated {} secret(s) from {}",
            vault_start.migrated,
            crate::vault::LEGACY_FILE
        );
    }
    if vault_start.status.state.is_locked() {
        eprintln!("secrets vault: {}", vault_start.status.state.as_str());
        if vault_start.status.state == crate::vault::VaultState::LockedKeyMissing
            && vault_start.status.legacy_present
        {
            eprintln!("secrets.json present; run bosco vault init");
        }
    }
    // Card deadlines read the quiet hours of the owner's Telegram configuration (22:00-08:00
    // without the file), parsed before the engine opens so every card it creates follows them.
    let quiet =
        crate::telegram::configured_quiet_hours(&dirs.config_dir).map_err(anyhow::Error::msg)?;
    // Before the engine opens: its file is what tells a used home from a new one.
    crate::persona_lifecycle::begin_new_home(&dirs).map_err(anyhow::Error::msg)?;
    let engine = Engine::open_with_quiet_hours(dirs.engine_db(), quiet)?;
    // bosco.json is what the owner chose; engine.db follows it before anything reads a day.
    let (zone, _) =
        crate::settings::read_time_zone(&dirs.config_dir).map_err(anyhow::Error::msg)?;
    engine.set_owner_zone(zone).await?;
    // Before anything that acts: a home just restored does nothing its source may have done since.
    crate::restored::settle(&dirs, &engine).await?;
    // engine.db is this process's alone, and a delegation lives only inside the tool call of
    // the host that ran it: one still running now was cut off when a previous server stopped.
    // It is failed with that reason, never run again. Before the personas start, so no
    // delegation of this server is running yet.
    match engine.fail_interrupted_delegations().await {
        Ok(0) => {}
        Ok(failed) => eprintln!("failed {failed} delegations a previous server left running"),
        Err(error) => {
            tracing::error!(%error, "failing interrupted delegations at start failed; serving anyway");
        }
    }
    // Each persona with its own conversation database, composition and granted MCP servers;
    // the model `config.json` assigns to its agent unless a conversation picks one. This host
    // serves the owner's own conversations.
    engine.recover_admin_files(&crate::admin::HostAdmin::new(
        dirs.config_dir.clone(),
        dirs.models_path(),
        dirs.personas_dir.clone(),
        crate::personas::Roster::builtin(),
        Default::default(),
    ))?;
    // The personas the owner deleted since the last start: their databases are open in no service
    // now, so what they hold is erased before any other persona is served.
    for line in crate::persona_lifecycle::finish_deletions(&dirs, &engine).await {
        eprintln!("personas: {line}");
    }
    let personas = PersonaHost::start(&dirs, None, &engine, Presence::Owner)?;
    // Administration: the host materialises the owner's catalogue and assignments into the two
    // files the personas' sessions already read, keeps their keys in the home's private store, and
    // reports the personas' own model choices. A home whose documents exist only as files adopts
    // them as the first revision, so nothing the owner customised is lost by opening the screen.
    engine.set_admin_environment(personas.admin_environment());
    match engine.import_admin_documents().await {
        Ok(assistant_engine::ImportOutcome::Imported(revision)) => {
            eprintln!(
                "administration: imported the existing model catalogue (revision {revision})"
            );
        }
        Ok(_) => {}
        Err(error) => {
            tracing::error!(%error, "importing the administration documents failed");
        }
    }
    // The owner's Telegram places, only when config/telegram.json opts in; the bot token comes
    // from the environment and is never printed. Checked now, polled only once the listener is
    // bound, so a host that fails to start never reads or answers a Telegram message.
    // The engine is given to it only to read failures from, when the file turns notifications on.
    // A channel that names a secret refuses only its own start (for example a locked vault);
    // the host keeps serving so the owner can diagnose it from the screen and health.
    let outer = crate::telegram::outer_token();
    let api = std::env::var_os(crate::telegram::API_ENV);
    let started = match &outer {
        Ok(token) => personas.telegram(token.as_ref().map(|(_, token)| token.clone()), api.clone()),
        Err(error) => Err(error.clone()),
    };
    let (telegram, start_problem) = match started {
        Ok(channel) => (
            channel.map(|channel| channel.with_engine(engine.clone())),
            None,
        ),
        Err(error) => {
            eprintln!("Telegram: not started: {error}");
            (None, Some(error))
        }
    };
    // What Administration shows and compares with to say whether a restart is needed.
    let telegram_runtime =
        crate::telegram::TelegramRuntime::new(&dirs.config_dir, outer, api, telegram.is_some())
            .with_start_problem(start_problem);
    // Earlier releases polled a mailbox described here. The file is left where it is, so an owner
    // who upgrades is told why that mail stopped arriving.
    if dirs.config_dir.join("mail-intake.json").exists() {
        eprintln!("config/mail-intake.json is ignored; mail now goes through workflows");
    }
    let conversations = Conversations::from_host(&personas);
    let listener = tokio::net::TcpListener::bind(listen).await?;
    // The bound address, so `--listen 127.0.0.1:0` derives the origin of the real port.
    let config = HostConfig {
        listen: listener.local_addr()?,
        public_origin: access.public_origin.clone(),
    };
    let updates = std::sync::Arc::new(crate::update::check::Updater::for_host(
        home.as_deref(),
        &dirs.data_dir,
        config.listen,
    ));
    // Held as long as this host lets everybody in, for `health` in another process.
    let _open_mark = if dirs.authentication_off {
        // Two copies on purpose: the block cannot be missed on a terminal, and `BOSCO_LOG`
        // cannot silence it; the log's own line has a level and a date.
        eprintln!(
            "{}",
            super::no_authentication::warning(Some(&config), &dirs.config_dir)
        );
        tracing::warn!(
            "authentication is off: whoever can reach {} controls Bosco, its tools, its \
             files and its secrets",
            super::no_authentication::address(&config)
        );
        // Without it, `health` could say that an open host asks for something.
        Some(crate::health::mark_authentication_off(&dirs.data_dir)?)
    } else {
        None
    };
    // An update this process finds in progress with no helper running was interrupted (the
    // machine rebooted, the helper was killed): recorded as failed so the screen offers it again.
    if updates.channel() == &crate::update::check::Channel::Enabled {
        updates.recover_interrupted();
    }
    let restarter = crate::restart::Restarter::of_this_process();
    let restart = restarter.clone();
    let mut state = HostState::new(engine.clone(), dirs.browser_db(), token, &config)
        .map_err(anyhow::Error::msg)?
        .with_conversations(conversations)
        .with_assistant_dirs(&dirs)
        .with_telegram(telegram_runtime)
        .with_restarter(restarter.clone())
        .with_updates(updates.clone())
        .with_trusted_proxies(access.trusted_proxies.clone(), flags.clone());
    if dirs.authentication_off {
        state = state
            .without_authentication(&config)
            .map_err(anyhow::Error::msg)?;
    }
    // A failed startup must not consume an update or start a billable persona turn.
    let timers = tokio::spawn(engine.clone().run_timers());
    // No scheduler: runs a previous server left queued, or whose claim it left to expire, are
    // run in the background once the listener is bound, so the web app is served meanwhile; a
    // tool step waits there, within its own time, for its persona's MCP server to be ready.
    // The same pass runs again once the claims a stopped server left have expired. A run is
    // claimed by one drain at a time, whichever starts it.
    let startup_drain = tokio::spawn({
        let engine = engine.clone();
        async move {
            match engine.drain_at_startup().await {
                Ok(0) => {}
                Ok(finished) => eprintln!("finished {finished} queued workflow runs"),
                Err(error) => {
                    tracing::error!(%error, "draining queued runs at start failed");
                    eprintln!("queued workflow runs could not be drained ({error})");
                }
            }
        }
    });
    let stop_drain = startup_drain.abort_handle();
    // Erases the detail of runs finished longer ago than the owner keeps it, once the runs a
    // previous server left were recovered, then once a day and when the setting is saved.
    let retention = tokio::spawn({
        let engine = engine.clone();
        async move {
            let _ = startup_drain.await;
            engine.run_retention().await;
        }
    });
    let stop_retention = retention.abort_handle();
    // The clock's workflows, each woken once at its approved instant, caught up from engine.db
    // after a stop; its own task, so a slow run never delays a reminder or a mission.
    let clock = tokio::spawn(engine.clone().run_clock());
    // The recurring workflows, woken at each occurrence of their schedule and caught up from
    // engine.db after a stop; its own task, so a slow run never delays an occurrence.
    let cron = tokio::spawn(engine.clone().run_cron());
    // The installed HTTP input sources: due occurrences claimed and fetched in their own tasks,
    // bounded so one slow fetch never blocks the others.
    let source_schedule = tokio::spawn(crate::source_schedule::run_source_schedule(engine.clone()));
    // The runs the owner's completion of a task started, stored by the task write itself:
    // driven after each such write commits and at start, in a task of their own, so a task write
    // never waits on a step.
    let owner_done = tokio::spawn(engine.clone().run_owner_done());
    // The runs the webhook source's events started, stored by their admission: driven after each
    // admission commits and at start, never inside the request that sent the event.
    let webhook = tokio::spawn(engine.clone().run_webhook());
    // The runs of notes, demonstration events and persona calls, and every run that waited,
    // whatever started it: resumed as soon as its question is answered or the workflow it called
    // ends. Overdue questions expire on the same tick.
    let events = tokio::spawn(engine.clone().run_event_runs());
    // A broken extension is suspended there, after the start: it never holds Bosco up.
    let extensions = std::sync::Arc::clone(&personas.core().extensions);
    let extensions = tokio::spawn(async move {
        std::sync::Arc::clone(&extensions).start().await;
        tokio::spawn(std::sync::Arc::clone(&extensions).take_up_meetings());
        extensions.watch_inbox().await;
    });
    let missions = tokio::spawn(personas.run_missions(engine));
    // What the owner's finished conversations teach about him; its own task, so a slow model
    // delays nothing else.
    let learning = tokio::spawn(personas.run_learning());
    // The automatic-task loop: starts the eligible tasks assigned to personas whose switch is on
    // under the host's bounds, after failing any task lock that expired past its margin.
    let auto_tasks = tokio::spawn(state.clone().run_auto_tasks());
    // The nightly backup, written off the runtime when one is due.
    let automatic_backups = state.automatic_backups();
    let backups = automatic_backups
        .clone()
        .map(|backups| tokio::spawn(backups.run()));
    // Once a day, only when this host may update itself; a failed check is logged, never fatal.
    let update_check = tokio::spawn(updates.run_daily());
    let telegram = telegram.map(|channel| {
        let channel = channel.with_backups(automatic_backups);
        eprintln!("Telegram: {}", channel.summary());
        // Held as long as the channel runs, for health in this or another process.
        let mark = crate::health::mark_telegram_running(&dirs.data_dir)
            .inspect_err(|error| tracing::warn!(%error, "the Telegram channel is not marked"))
            .ok();
        tokio::spawn(async move {
            let _mark = mark;
            channel.run().await;
        })
    });
    let stop_clock = clock.abort_handle();
    let stop_cron = cron.abort_handle();
    let stop_source_schedule = source_schedule.abort_handle();
    let stop_owner_done = owner_done.abort_handle();
    let stop_webhook = webhook.abort_handle();
    let stop_events = events.abort_handle();
    let stop_auto_tasks = auto_tasks.abort_handle();
    let stop_learning = learning.abort_handle();
    let shutdown_state = state.clone();
    let url = config
        .public_origin
        .clone()
        .unwrap_or_else(|| format!("http://{}", config.listen));
    eprintln!("Bosco listening on http://{}", config.listen);
    print_public_access(&access, &flags);
    if dirs.authentication_off {
        eprintln!("open {url}");
    } else {
        eprintln!("pair a browser: bosco pair --url {url}");
    }
    axum::serve(
        listener,
        router(state).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        tokio::select! {
            () = shutdown() => {}
            () = restart.requested() => eprintln!("restarting, as asked from the page"),
        }
        // Before the personas close: a drain still running would otherwise find their tools
        // gone. A call it leaves recorded as dispatching is recovered at the next start.
        stop_retention.abort();
        stop_drain.abort();
        stop_clock.abort();
        stop_cron.abort();
        stop_source_schedule.abort();
        stop_owner_done.abort();
        stop_webhook.abort();
        stop_events.abort();
        stop_auto_tasks.abort();
        stop_learning.abort();
        shutdown_state.stop_auto_tasks().await;
        // An open event stream ends only with its session: closing them first lets the
        // listener drain instead of waiting on the browsers.
        personas.close().await;
    })
    .await?;
    timers.abort();
    missions.abort();
    extensions.abort();
    update_check.abort();
    if let Some(backups) = backups {
        backups.abort();
    }
    if let Some(telegram) = telegram {
        telegram.abort();
    }
    Ok(restarter.was_requested())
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
