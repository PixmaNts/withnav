use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use clap::{Parser, Subcommand};

use assistant::ask::Dispatcher;
use assistant::gateway::telegram::{self, TelegramGateway, TelegramHealth};
use assistant::mail::{FixtureSource, MailError, MailSource, ThunderbirdSource};
use assistant::persona_host::PersonaHost;
use assistant::routine::{self, TickReport};
use assistant::settings::Settings;
use assistant::store::WorkStore;
use assistant::{Assistant, AssistantDirs};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// The personal assistant, on the WithNav session harness.
#[derive(Debug, Parser)]
#[command(name = "assistant", version)]
struct Cli {
    /// Keep configuration and data under this folder (`config/`, `data/`) instead of the user's
    /// directories. `ASSISTANT_HOME` sets it too.
    #[arg(long, global = true)]
    home: Option<PathBuf>,
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Mint a single-use browser pairing code or sign out every browser.
    Pair {
        #[arg(long, default_value = "http://127.0.0.1:8711")]
        url: String,
        #[arg(long, conflicts_with = "url")]
        revoke_all: bool,
    },
    #[command(hide = true)]
    Fixture {
        #[command(subcommand)]
        command: FixtureCommand,
    },
    /// Populate a fresh isolated --home with local demonstration data.
    Seed {
        #[arg(value_enum)]
        dataset: SeedDataset,
    },
    /// Start the session service, print where it keeps its data, and stop.
    Health,
    /// Discover Telegram bot, user, group and topic IDs from unacknowledged updates. Stop serving first.
    TelegramWhoami,
    /// Discover Thunderbird tools, accounts and folders without reading message bodies.
    ProbeMail,
    /// Ask one question in a new session and print the answer.
    Ask {
        prompt: String,
        /// The model alias from the assistant's `models.json`; defaults to the one
        /// `config.json` assigns to the `assistant` agent.
        #[arg(long)]
        model: Option<String>,
        /// Give up after this many seconds.
        #[arg(long, default_value_t = 600)]
        timeout_secs: u64,
    },
    /// Run one pass of the daily mail digest (read, analyse, compose when due, deliver) and
    /// print what it did.
    Tick {
        /// The time of the pass (RFC 3339), to replay or demonstrate a day; defaults to now.
        #[arg(long, value_parser = parse_now)]
        now: Option<OffsetDateTime>,
        #[command(flatten)]
        analysis: Analysis,
    },
    /// Serve the web app and the owner's API on engine.db, until interrupted. The read-only
    /// bearer token comes from `ASSISTANT_TOKEN`; browsers pair with `assistant pair`.
    Serve {
        /// Address to listen on. Use a private interface for remote access.
        #[arg(long, default_value = "127.0.0.1:8711")]
        listen: std::net::SocketAddr,
        /// The origin browsers use behind a trusted HTTPS proxy (`https://assistant.example`).
        /// Without it, the allowed origin is `http://<listen>` (and `http://localhost:<port>`
        /// on a loopback address), and session cookies are not marked `Secure`.
        #[arg(long)]
        public_origin: Option<String>,
    },
    /// Write demonstration tasks and one pending card into an explicit --home made for the
    /// demo. Refused for a home that already holds other data and is not marked as a demo home.
    /// Stop `serve` on that home first.
    SeedDemo,
    /// The proof-of-concept invoice runtime on work.db and its /v1 API, kept only until the
    /// engine replaces it: a pass now and then every interval, until interrupted.
    #[command(hide = true)]
    LegacyServe {
        #[arg(long, default_value_t = 60)]
        interval_secs: u64,
        /// Stop after this many passes (by default, run until Ctrl-C).
        #[arg(long)]
        ticks: Option<u64>,
        /// Address for the authenticated HTTP API. Use a private interface for remote access.
        #[arg(long, default_value = "127.0.0.1:8711")]
        listen: std::net::SocketAddr,
        #[command(flatten)]
        analysis: Analysis,
    },
    /// Print the work store: source health and cursors, mail by status, digests.
    Status,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum SeedDataset {
    Demo,
    WorstCase,
    Empty,
}

#[derive(Debug, Subcommand)]
enum FixtureCommand {
    LateReceipt { item_id: String },
}

/// How mail is analysed.
#[derive(Debug, clap::Args)]
struct Analysis {
    /// The model alias from the assistant's `models.json`; defaults to the one `config.json`
    /// assigns to the `assistant` agent. There is no fallback model.
    #[arg(long)]
    model: Option<String>,
    /// Give up on one mail's analysis after this many seconds.
    #[arg(long, default_value_t = 300)]
    timeout_secs: u64,
}

fn parse_now(text: &str) -> Result<OffsetDateTime, String> {
    OffsetDateTime::parse(text, &Rfc3339).map_err(|e| format!("not an RFC 3339 time: {e}"))
}

async fn pass(
    assistant: &Assistant,
    store: &mut WorkStore,
    settings: &Settings,
    mailbox: Result<&dyn MailSource, &MailError>,
    now: OffsetDateTime,
    analysis: &Analysis,
) -> anyhow::Result<TickReport> {
    let mut domain = assistant::domain::DomainStore::open(&assistant.dirs().work_db())?;
    let millis = now.unix_timestamp_nanos() / 1_000_000;
    domain.fire_due(i64::try_from(millis)?)?;
    Ok(routine::tick(
        assistant,
        store,
        settings,
        mailbox,
        now,
        analysis.model.as_deref(),
        Duration::from_secs(analysis.timeout_secs),
    )
    .await?)
}

fn mail_source(settings: &Settings) -> Result<Box<dyn MailSource>, MailError> {
    match &settings.thunderbird {
        Some(config) => Ok(Box::new(ThunderbirdSource::start(config.clone())?)),
        None => Ok(Box::new(FixtureSource::new(settings.mailbox_dir.clone()))),
    }
}

fn dirs(home: Option<PathBuf>) -> anyhow::Result<AssistantDirs> {
    let home = home.or_else(|| std::env::var_os("ASSISTANT_HOME").map(PathBuf::from));
    Ok(match home {
        Some(home) => AssistantDirs::under(&std::path::absolute(home)?)?,
        None => AssistantDirs::user()?,
    })
}

fn telegram_worker(
    dirs: &AssistantDirs,
    settings: &Settings,
) -> anyhow::Result<Option<TelegramGateway>> {
    let Some(config) = &settings.telegram else {
        return Ok(None);
    };
    let Some(token) = telegram::token_from_env()? else {
        return Ok(None);
    };
    Ok(Some(match &settings.telegram_api_base {
        Some(base) => TelegramGateway::open_at(
            &dirs.work_db(),
            config.clone(),
            Some(&token),
            base.trim_end_matches('/'),
        )?,
        None => TelegramGateway::open(&dirs.work_db(), config.clone(), Some(&token))?,
    }))
}

fn telegram_health(
    dirs: &AssistantDirs,
    settings: Option<&Settings>,
) -> anyhow::Result<TelegramHealth> {
    let enabled =
        settings.is_some_and(|s| s.telegram.is_some()) && telegram::token_from_env()?.is_some();
    TelegramHealth::read(&dirs.work_db(), enabled)
}

fn optional_settings(dirs: &AssistantDirs) -> anyhow::Result<Option<Settings>> {
    match Settings::load(dirs) {
        Ok(settings) => Ok(Some(settings)),
        Err(assistant::settings::SettingsError::Read { source, .. })
            if source.kind() == std::io::ErrorKind::NotFound =>
        {
            Ok(None)
        }
        Err(e) => Err(e.into()),
    }
}

async fn telegram_pass(
    worker: &mut TelegramGateway,
    settings: &Settings,
    now: OffsetDateTime,
    timeout: u64,
) -> anyhow::Result<()> {
    let (day, due) = routine::schedule(settings, now)?;
    worker.reconcile(due.then_some((routine::DAILY, day.as_str())))?;
    worker.step(now, timeout).await
}

/// Hands the gateway's authenticated owner instructions to their personas' queue.
fn admit_instructions(
    worker: &TelegramGateway,
    work_db: &std::path::Path,
    now: OffsetDateTime,
    wake: Option<&tokio::sync::Notify>,
) -> anyhow::Result<()> {
    let millis = i64::try_from(now.unix_timestamp_nanos() / 1_000_000).unwrap_or(i64::MAX);
    let admitted = assistant::ask::admit_telegram(worker, work_db, millis)?;
    if admitted > 0
        && let Some(wake) = wake
    {
        wake.notify_one();
    }
    Ok(())
}

/// Answers the queued owner messages once, if another process is not already dispatching.
async fn dispatch_once(assistant: &Assistant, analysis: &Analysis) -> anyhow::Result<()> {
    assistant::ask::run_one_pass(
        assistant.dirs(),
        analysis.model.clone(),
        Duration::from_secs(analysis.timeout_secs),
    )
    .await?;
    Ok(())
}

async fn poll_telegram(
    mut worker: TelegramGateway,
    settings: Settings,
    work_db: PathBuf,
    wake: std::sync::Arc<tokio::sync::Notify>,
) {
    loop {
        let now = OffsetDateTime::now_utc();
        let input = async {
            worker.poll_updates(now).await?;
            admit_instructions(&worker, &work_db, now, Some(&wake))
        }
        .await;
        if let Err(error) = input {
            tracing::warn!(%error, "Telegram input poll failed");
        } else if let Err(error) = telegram_pass(&mut worker, &settings, now, 25).await {
            tracing::warn!(%error, "Telegram pass failed");
        }
        if let Err(error) = admit_instructions(&worker, &work_db, now, Some(&wake)) {
            tracing::warn!(%error, "Telegram instruction admission failed");
        }
        let delay = worker.health().map_or(5, |health| {
            health
                .retry_at
                .saturating_sub(OffsetDateTime::now_utc().unix_timestamp())
                .clamp(1, 60)
        });
        tokio::time::sleep(Duration::from_secs(delay.unsigned_abs())).await;
    }
}

async fn run(cli: Cli) -> anyhow::Result<ExitCode> {
    if let Commands::Pair { url, revoke_all } = &cli.command {
        let dirs = dirs(cli.home)?;
        anyhow::ensure!(
            dirs.engine_db().is_file() || dirs.work_db().is_file(),
            "run serve first"
        );
        let mut store = assistant::pairing::PairingStore::open(&dirs.browser_db())?;
        if *revoke_all {
            let (sessions, _) = store.clear()?;
            println!("revoked {sessions} browser sessions");
        } else {
            let now = OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000;
            let code = store.mint_code(i64::try_from(now)?)?;
            println!("open {}/#pair={code}", url.trim_end_matches('/'));
            println!("code {code} (single use, expires in 5 minutes)");
        }
        return Ok(ExitCode::SUCCESS);
    }
    if let Commands::Fixture {
        command: FixtureCommand::LateReceipt { item_id },
    } = &cli.command
    {
        let home = cli
            .home
            .ok_or_else(|| anyhow::anyhow!("fixture requires an explicit --home"))?;
        let now = OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000;
        let id = assistant::seed::late_receipt(&dirs(Some(home))?, item_id, i64::try_from(now)?)?;
        println!("{}", serde_json::json!({"evidence_id":id}));
        return Ok(ExitCode::SUCCESS);
    }
    if matches!(cli.command, Commands::ProbeMail) {
        let settings = Settings::load(&dirs(cli.home)?)?;
        let config = settings
            .thunderbird
            .ok_or_else(|| anyhow::anyhow!("probe-mail requires mailbox.thunderbird"))?;
        let source = ThunderbirdSource::start(config)?;
        let probe = source.probe(OffsetDateTime::now_utc()).await;
        source.shutdown().await;
        println!("{}", serde_json::to_string_pretty(&probe?)?);
        return Ok(ExitCode::SUCCESS);
    }
    if matches!(cli.command, Commands::TelegramWhoami) {
        let token = telegram::token_from_env()?
            .ok_or_else(|| anyhow::anyhow!("{} must be set", telegram::TOKEN_ENV))?;
        println!(
            "{}",
            serde_json::to_string_pretty(&telegram::whoami(&token).await?)?
        );
        return Ok(ExitCode::SUCCESS);
    }
    if let Commands::Seed { dataset } = cli.command {
        let home = cli
            .home
            .ok_or_else(|| anyhow::anyhow!("seed requires an explicit --home"))?;
        let dirs = dirs(Some(home))?;
        let dataset = match dataset {
            SeedDataset::Demo => assistant::seed::Dataset::Demo,
            SeedDataset::WorstCase => assistant::seed::Dataset::WorstCase,
            SeedDataset::Empty => assistant::seed::Dataset::Empty,
        };
        let now = OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000;
        assistant::seed::seed(&dirs, dataset, i64::try_from(now)?)?;
        println!(
            "{}",
            serde_json::json!({"work_db":dirs.work_db(),"dataset":format!("{dataset:?}")})
        );
        return Ok(ExitCode::SUCCESS);
    }
    if let Commands::Serve {
        listen,
        public_origin,
    } = cli.command
    {
        assistant::web::serve(dirs(cli.home)?, listen, public_origin).await?;
        return Ok(ExitCode::SUCCESS);
    }
    if matches!(cli.command, Commands::SeedDemo) {
        let home = cli
            .home
            .ok_or_else(|| anyhow::anyhow!("seed-demo requires an explicit --home"))?;
        let report = assistant::demo_home::seed(dirs(Some(home))?).await?;
        println!("{}", serde_json::to_string(&report)?);
        return Ok(ExitCode::SUCCESS);
    }
    let assistant = Assistant::start(dirs(cli.home)?)?;
    let code = match cli.command {
        Commands::Health => {
            let settings = optional_settings(assistant.dirs())?;
            let mut health = assistant.health();
            health["telegram"] =
                serde_json::to_value(telegram_health(assistant.dirs(), settings.as_ref())?)?;
            println!("{}", serde_json::to_string_pretty(&health)?);
            ExitCode::SUCCESS
        }
        Commands::Ask {
            prompt,
            model,
            timeout_secs,
        } => {
            match assistant
                .ask(&prompt, model.as_deref(), Duration::from_secs(timeout_secs))
                .await
            {
                Ok(reply) => {
                    println!("{}", reply.text);
                    if reply.outcome == "done" {
                        ExitCode::SUCCESS
                    } else {
                        eprintln!("error: the turn ended with '{}'", reply.outcome);
                        ExitCode::FAILURE
                    }
                }
                Err(error) => {
                    eprintln!("error: {error}");
                    ExitCode::FAILURE
                }
            }
        }
        Commands::Tick { now, analysis } => {
            let settings = Settings::load(assistant.dirs())?;
            let mut store = WorkStore::open(&assistant.dirs().work_db())?;
            let mut telegram = telegram_worker(assistant.dirs(), &settings)?;
            let now = now.unwrap_or_else(OffsetDateTime::now_utc);
            let mailbox = mail_source(&settings);
            // Admit an already-waiting owner update before claiming a due reminder.
            if let Some(worker) = &mut telegram {
                worker.poll_updates(now).await?;
                admit_instructions(worker, &assistant.dirs().work_db(), now, None)?;
            }
            if let Err(error) = dispatch_once(&assistant, &analysis).await {
                eprintln!("error: persona dispatch: {error}");
            }
            let report = pass(
                &assistant,
                &mut store,
                &settings,
                mailbox.as_deref(),
                now,
                &analysis,
            )
            .await;
            if let Ok(source) = mailbox {
                source.shutdown().await;
            }
            if let Some(worker) = &mut telegram {
                worker.poll_updates(now).await?;
                admit_instructions(worker, &assistant.dirs().work_db(), now, None)?;
                telegram_pass(worker, &settings, now, 0).await?;
                admit_instructions(worker, &assistant.dirs().work_db(), now, None)?;
            }
            if let Err(error) = dispatch_once(&assistant, &analysis).await {
                eprintln!("error: persona dispatch: {error}");
            }
            match report {
                Ok(report) => {
                    let mut report = serde_json::to_value(report)?;
                    report["telegram"] =
                        serde_json::to_value(telegram_health(assistant.dirs(), Some(&settings))?)?;
                    println!("{}", serde_json::to_string_pretty(&report)?);
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    eprintln!("error: {error}");
                    ExitCode::FAILURE
                }
            }
        }
        Commands::LegacyServe {
            interval_secs,
            ticks,
            listen,
            analysis,
        } => {
            if interval_secs == 0 {
                anyhow::bail!("interval must be at least one second");
            }
            let token = std::env::var("ASSISTANT_TOKEN")
                .map_err(|_| anyhow::anyhow!("ASSISTANT_TOKEN must be set before serving"))?;
            let wake = std::sync::Arc::new(tokio::sync::Notify::new());
            let state = assistant::api::ApiState::new(assistant.dirs().work_db(), token)
                .map_err(anyhow::Error::msg)?
                .with_ask_wakeup(wake.clone());
            let personas = std::sync::Arc::new(PersonaHost::start(
                assistant.dirs(),
                analysis.model.clone(),
            )?);
            let dispatcher = Dispatcher::open(
                &assistant.dirs().work_db(),
                personas.clone(),
                Duration::from_secs(analysis.timeout_secs),
            )?;
            if dispatcher.is_none() {
                eprintln!("another assistant process answers queued messages for this home");
            }
            let dispatch_task =
                dispatcher.map(|dispatcher| tokio::spawn(dispatcher.run(wake.clone())));
            let settings = Settings::load(assistant.dirs())?;
            let mut store = WorkStore::open(&assistant.dirs().work_db())?;
            let mut telegram = telegram_worker(assistant.dirs(), &settings)?;
            let state = state.with_telegram(settings.telegram.clone(), telegram.is_some());
            // Process already queued owner updates before the first reminder claim or send.
            if let Some(worker) = &mut telegram {
                let now = OffsetDateTime::now_utc();
                worker.poll_updates(now).await?;
                admit_instructions(worker, &assistant.dirs().work_db(), now, Some(&wake))?;
            }
            let listener = tokio::net::TcpListener::bind(listen).await?;
            let addr = listener.local_addr()?;
            eprintln!("assistant HTTP listening on {addr}");
            eprintln!("pair a browser: assistant pair --url http://{addr}");
            let mailbox = mail_source(&settings);
            let mut api =
                tokio::spawn(
                    async move { axum::serve(listener, assistant::api::router(state)).await },
                );
            let mut done = 0u64;
            let telegram_task = if ticks.is_none() {
                telegram.take().map(|worker| {
                    tokio::spawn(poll_telegram(
                        worker,
                        settings.clone(),
                        assistant.dirs().work_db(),
                        wake.clone(),
                    ))
                })
            } else {
                None
            };
            let result: anyhow::Result<()> = async {
                loop {
                    // A failed pass is reported and the next one tries again: every step resumes
                    // from the work store.
                    let report = tokio::select! {
                        report = pass(
                        &assistant,
                        &mut store,
                        &settings,
                        mailbox.as_deref(),
                        OffsetDateTime::now_utc(),
                        &analysis,
                        ) => report,
                        result = &mut api => { result??; break; }
                        _ = tokio::signal::ctrl_c() => break,
                    };
                    match report {
                        Ok(report) => println!("{}", serde_json::to_string(&report)?),
                        Err(error) => eprintln!("error: {error}"),
                    }
                    if let Some(worker) = &mut telegram {
                        let now = OffsetDateTime::now_utc();
                        worker.poll_updates(now).await?;
                        admit_instructions(worker, &assistant.dirs().work_db(), now, Some(&wake))?;
                        telegram_pass(worker, &settings, now, 0).await?;
                        admit_instructions(worker, &assistant.dirs().work_db(), now, Some(&wake))?;
                    }
                    done += 1;
                    if ticks.is_some_and(|ticks| done >= ticks) {
                        break;
                    }
                    tokio::select! {
                        () = tokio::time::sleep(Duration::from_secs(interval_secs)) => {}
                        _ = tokio::signal::ctrl_c() => break,
                        result = &mut api => { result??; break; }
                    }
                }
                Ok(())
            }
            .await;
            api.abort();
            if let Ok(source) = mailbox {
                source.shutdown().await;
            }
            if let Some(task) = telegram_task {
                task.abort();
                let _ = task.await;
            }
            if let Some(task) = dispatch_task {
                task.abort();
                let _ = task.await;
            }
            personas.close().await;
            result?;
            ExitCode::SUCCESS
        }
        Commands::Status => {
            let store = WorkStore::open(&assistant.dirs().work_db())?;
            let mut report = store.report()?;
            report["work_db"] = serde_json::json!(assistant.dirs().work_db());
            let settings = optional_settings(assistant.dirs())?;
            report["telegram"] =
                serde_json::to_value(telegram_health(assistant.dirs(), settings.as_ref())?)?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            ExitCode::SUCCESS
        }
        Commands::Seed { .. }
        | Commands::Pair { .. }
        | Commands::Fixture { .. }
        | Commands::Serve { .. }
        | Commands::SeedDemo => {
            unreachable!("local commands are handled before the assistant starts")
        }
        Commands::TelegramWhoami => {
            unreachable!("ID discovery is handled before the assistant starts")
        }
        Commands::ProbeMail => {
            unreachable!("mail discovery is handled before the assistant starts")
        }
    };
    assistant.close().await;
    Ok(code)
}

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("ASSISTANT_LOG")
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn"))
                // MCP wire and diagnostic text can contain mailbox data. The assistant
                // reports typed source failures instead of logging the server's text.
                .add_directive(
                    "withnav_harness::mcp=off"
                        .parse()
                        .expect("static log directive"),
                )
                .add_directive("rmcp=off".parse().expect("static log directive")),
        )
        .with_writer(std::io::stderr)
        .init();
    let cli = Cli::parse();
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::FAILURE;
        }
    };
    match runtime.block_on(run(cli)) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}
