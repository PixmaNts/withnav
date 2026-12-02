use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use clap::{Parser, Subcommand};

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
    /// Start the session service, print where it keeps its data, and stop.
    Health,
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
    /// Run a pass now and then every interval, on the system clock, until interrupted.
    Serve {
        #[arg(long, default_value_t = 60)]
        interval_secs: u64,
        /// Stop after this many passes (by default, run until Ctrl-C).
        #[arg(long)]
        ticks: Option<u64>,
        #[command(flatten)]
        analysis: Analysis,
    },
    /// Print the work store: source health and cursors, mail by status, digests.
    Status,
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
    now: OffsetDateTime,
    analysis: &Analysis,
) -> anyhow::Result<TickReport> {
    Ok(routine::tick(
        assistant,
        store,
        settings,
        now,
        analysis.model.as_deref(),
        Duration::from_secs(analysis.timeout_secs),
    )
    .await?)
}

fn dirs(home: Option<PathBuf>) -> anyhow::Result<AssistantDirs> {
    let home = home.or_else(|| std::env::var_os("ASSISTANT_HOME").map(PathBuf::from));
    Ok(match home {
        Some(home) => AssistantDirs::under(&std::path::absolute(home)?)?,
        None => AssistantDirs::user()?,
    })
}

async fn run(cli: Cli) -> anyhow::Result<ExitCode> {
    let assistant = Assistant::start(dirs(cli.home)?)?;
    let code = match cli.command {
        Commands::Health => {
            println!("{}", serde_json::to_string_pretty(&assistant.health())?);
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
            let now = now.unwrap_or_else(OffsetDateTime::now_utc);
            let report = pass(&assistant, &mut store, &settings, now, &analysis).await;
            match report {
                Ok(report) => {
                    println!("{}", serde_json::to_string_pretty(&report)?);
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    eprintln!("error: {error}");
                    ExitCode::FAILURE
                }
            }
        }
        Commands::Serve {
            interval_secs,
            ticks,
            analysis,
        } => {
            let settings = Settings::load(assistant.dirs())?;
            let mut store = WorkStore::open(&assistant.dirs().work_db())?;
            let mut done = 0u64;
            loop {
                // A failed pass is reported and the next one tries again: every step resumes
                // from the work store.
                match pass(
                    &assistant,
                    &mut store,
                    &settings,
                    OffsetDateTime::now_utc(),
                    &analysis,
                )
                .await
                {
                    Ok(report) => println!("{}", serde_json::to_string(&report)?),
                    Err(error) => eprintln!("error: {error}"),
                }
                done += 1;
                if ticks.is_some_and(|ticks| done >= ticks) {
                    break;
                }
                tokio::select! {
                    () = tokio::time::sleep(Duration::from_secs(interval_secs)) => {}
                    _ = tokio::signal::ctrl_c() => break,
                }
            }
            ExitCode::SUCCESS
        }
        Commands::Status => {
            let store = WorkStore::open(&assistant.dirs().work_db())?;
            let mut report = store.report()?;
            report["work_db"] = serde_json::json!(assistant.dirs().work_db());
            println!("{}", serde_json::to_string_pretty(&report)?);
            ExitCode::SUCCESS
        }
    };
    assistant.close().await;
    Ok(code)
}

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("ASSISTANT_LOG")
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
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
