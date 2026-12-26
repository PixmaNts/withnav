use assistant_core::time::instant;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use clap::{Parser, Subcommand};

use assistant::public_access::{Network, PublicAccess, parse_origin};
use assistant::web::no_authentication;
use assistant::{Assistant, AssistantDirs};
use time::OffsetDateTime;

/// Bosco, the personal assistant, on the WithNav session harness.
#[derive(Debug, Parser)]
#[command(name = "bosco", version = assistant::update::DISPLAY_VERSION)]
struct Cli {
    /// Keep configuration, data and the personas' working folders under this folder
    /// (`config/`, `data/`, `personas/`) instead of the user's directories. `BOSCO_HOME`
    /// sets it too; `config/bosco.json` can still move the persona folders.
    #[arg(long, global = true)]
    home: Option<PathBuf>,
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Serve the web app and the owner's API on engine.db, until interrupted. The read-only
    /// bearer token comes from the systemd credential `host-token` or `BOSCO_TOKEN`; browsers
    /// pair with `bosco pair`.
    Serve {
        /// Address to listen on. Use a private interface for remote access.
        #[arg(long, default_value = "127.0.0.1:8711")]
        listen: std::net::SocketAddr,
        #[command(flatten)]
        access: AccessArgs,
        /// DANGEROUS. Turn authentication off for this run: whoever can reach the address controls
        /// Bosco, its tools, its files and its secrets. Only sensible when something in
        /// front already asks for a login, or on a private network of one person.
        /// `"authentication": "off-anyone-can-take-control"` in `config/bosco.json` does the
        /// same for every run.
        #[arg(long)]
        dangerously_disable_authentication: bool,
    },
    /// Mint a single-use browser pairing code or sign out every browser.
    Pair {
        #[arg(long, default_value = "http://127.0.0.1:8711")]
        url: String,
        #[arg(long, conflicts_with = "url")]
        revoke_all: bool,
    },
    /// Write demonstration tasks, two workflows and the synthetic invoice kind into an explicit
    /// --home made for the demo, and run one demonstration event through both workflows. Refused for
    /// a home that already holds other data and is not marked as a demo home, and while `serve`
    /// runs on that home.
    SeedDemo,
    /// The home's webhook source. Offline only: refused while `serve` holds the home.
    Webhook {
        #[command(subcommand)]
        command: WebhookCommand,
    },
    /// The extensions you write in your own editor.
    Ext {
        #[command(subcommand)]
        command: ExtCommand,
    },
    /// Start the session service, check the persona definitions and roots, print where it keeps
    /// its data, and stop.
    Health,
    /// Write a consistent copy of the home into a new directory: every SQLite database with
    /// `VACUUM INTO`, the configuration, state files, workspace and persona roots, and a
    /// manifest of sizes and SHA-256 digests. Refused if the directory exists; safe while
    /// `serve` runs.
    Backup {
        /// The new directory to create; it must not exist.
        dir: PathBuf,
    },
    /// Restore a backup into a new home (`--home` is required): refuses a non-empty home, a
    /// manifest whose engine schema is newer than this binary or a file whose SHA-256 does not
    /// match, then copies everything back with private modes and prints the next steps.
    Restore {
        /// The backup directory holding `manifest.json`.
        dir: PathBuf,
    },
    /// Write a systemd user unit, a private credentials folder and a commented env template for
    /// running `serve` as a user service, wiring in any sealed `.cred` file already present and
    /// printing the sealing command for each missing credential. Never runs `systemctl`; refuses
    /// to replace an existing unit unless `--force`.
    InstallService {
        /// Listen address for the unit's `serve --listen`. Without it, the one of an existing unit
        /// is kept, else 127.0.0.1:8711.
        #[arg(long)]
        listen: Option<std::net::SocketAddr>,
        #[command(flatten)]
        access: AccessArgs,
        /// Write neither --public-origin nor --trusted-proxy in the unit, so that the settings of
        /// the page apply again. Without it, those of an existing unit are kept.
        #[arg(long, conflicts_with_all = ["public_origin", "trusted_proxies"])]
        from_settings: bool,
        /// Replace an existing unit file.
        #[arg(long)]
        force: bool,
    },
    /// The detached helper the web host starts to install one release (download, signature,
    /// install, restart, health, rollback); it reports to the home's update status file. Not
    /// meant to be run by hand.
    #[command(hide = true)]
    UpdateApply {
        #[arg(long)]
        version: String,
        /// The release running when the update started.
        #[arg(long)]
        from: String,
        #[arg(long)]
        archive_url: String,
        #[arg(long)]
        signature_url: String,
        /// The host's public health route, checked after the restart.
        #[arg(long)]
        health_url: String,
    },
    /// Create the encrypted secrets vault's key (never overwriting one) or report its state.
    Vault {
        #[command(subcommand)]
        command: VaultCommand,
    },
    /// Ask one question in a new session and print the answer.
    Ask {
        prompt: String,
        /// The model alias from Bosco's `models.json`; defaults to the one
        /// `config.json` assigns to the `assistant` agent.
        #[arg(long)]
        model: Option<String>,
        /// Give up after this many seconds.
        #[arg(long, default_value_t = 600)]
        timeout_secs: u64,
    },
}

/// How browsers reach the host through a proxy. Each option wins over the same setting of
/// `config/bosco.json`, which the page writes.
#[derive(Debug, Subcommand)]
enum ExtCommand {
    /// Check the extension in a folder: its manifest, its schema on empty data and on a copy of
    /// yours, its views and its tests. Reads nothing outside and changes nothing.
    Check {
        /// The folder holding `extension.toml` and `main.py`.
        folder: PathBuf,
    },
    /// Check it, then put it on a card in the Bosco that serves this home. Nothing is in service
    /// before you approve the card.
    Propose {
        folder: PathBuf,
        /// What it does, or what this version changes, in one sentence of the card.
        #[arg(long)]
        sentence: String,
    },
}

#[derive(Debug, clap::Args)]
struct AccessArgs {
    /// The address browsers open, behind an HTTPS proxy (`https://bosco.example`): the only
    /// one changes are accepted from. Without it, that is `http://<listen>` (and
    /// `http://localhost:<port>` on a loopback address).
    #[arg(long, value_parser = parse_origin)]
    public_origin: Option<String>,
    /// The address, or the CIDR range, a proxy connects from: its forwarded headers then tell the
    /// browser's own address and scheme. Repeat it for several; anyone else's are ignored.
    #[arg(long = "trusted-proxy", value_name = "ADDRESS OR CIDR")]
    trusted_proxies: Vec<Network>,
}

impl From<AccessArgs> for PublicAccess {
    fn from(args: AccessArgs) -> Self {
        Self {
            public_origin: args.public_origin,
            trusted_proxies: args.trusted_proxies,
        }
    }
}

#[derive(Debug, Subcommand)]
enum VaultCommand {
    /// Create a private 32-byte key file (at `BOSCO_VAULT_KEY_FILE` or the user's
    /// `~/.config/bosco/vault.key`) and an empty vault, migrating
    /// `config/secrets.json` if present. Refuses to overwrite an existing key or vault.
    Init,
    /// Print the vault state (`unlocked`, `locked:key_missing`, `locked:key_wrong`) and where
    /// its key is looked for; never a value.
    Status,
}

#[derive(Debug, Subcommand)]
enum WebhookCommand {
    /// Provision the home's one webhook source for a new workflow: a 256-bit token is written to
    /// a new private file, never printed; engine.db keeps only its SHA-256, the generation and
    /// the target. No event is admitted until the owner approves that workflow, subscribed to
    /// `webhook.wake@1` at this source and generation. Prints the source, never the token.
    Provision {
        /// The id of the new workflow the source wakes; it must not exist yet.
        #[arg(long)]
        workflow: String,
        /// The new file the token is written to, readable by the user alone; outside
        /// Bosco's own folders, the personas' roots and any Git checkout.
        #[arg(long)]
        token_file: PathBuf,
        /// Replace the provisioned source: a new generation and token; the old token and any
        /// approval of the old generation admit nothing more.
        #[arg(long)]
        replace: bool,
    },
}

/// The home named by `--home` or `BOSCO_HOME`, made absolute, if any.
fn explicit_home(home: Option<PathBuf>) -> anyhow::Result<Option<PathBuf>> {
    let home = home.or_else(|| {
        std::env::var_os("BOSCO_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    });
    Ok(match home {
        Some(home) => Some(std::path::absolute(home)?),
        None => None,
    })
}

fn dirs(home: Option<PathBuf>) -> anyhow::Result<AssistantDirs> {
    let home = home.or_else(|| std::env::var_os("BOSCO_HOME").map(PathBuf::from));
    let dirs = match home {
        Some(home) => AssistantDirs::under(&std::path::absolute(home)?)?,
        None => AssistantDirs::user()?,
    };
    Ok(dirs.configured()?)
}

/// One line per folder or link a backup does not hold.
fn print_not_included(left_out: &[assistant_api::admin::NotIncluded]) {
    for entry in left_out {
        println!("Non inclus : {}", entry.path);
    }
}

/// Set when `serve` ended because the page asked for a restart: [`main`] replaces the process
/// once the runtime is gone, its databases, locks and listener with it.
static RESTART: AtomicBool = AtomicBool::new(false);

async fn run(cli: Cli) -> anyhow::Result<ExitCode> {
    match cli.command {
        Commands::Serve {
            listen,
            access,
            dangerously_disable_authentication,
        } => {
            let home = explicit_home(cli.home.clone())?;
            let mut dirs = dirs(cli.home)?;
            dirs.authentication_off |= dangerously_disable_authentication;
            let data_dir = dirs.data_dir.clone();
            let restart = assistant::web::serve(dirs, home, listen, access.into())
                .await
                .map_err(|error| assistant::disk::name_in(&data_dir, error))?;
            RESTART.store(restart, Ordering::Release);
            Ok(ExitCode::SUCCESS)
        }
        Commands::UpdateApply {
            version,
            from,
            archive_url,
            signature_url,
            health_url,
        } => {
            let home = explicit_home(cli.home)?
                .ok_or_else(|| anyhow::anyhow!("update-apply requires an explicit --home"))?;
            let plan = assistant::update::apply::Plan {
                version,
                from,
                target: assistant::update::TARGET.to_owned(),
                archive_url,
                signature_url,
            };
            Ok(
                if assistant::update::apply::run(&home, plan, health_url).await? {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::FAILURE
                },
            )
        }
        Commands::Pair { url, revoke_all } => {
            let dirs = dirs(cli.home)?;
            anyhow::ensure!(
                dirs.engine_db().is_file(),
                "run serve first: nothing was ever started in {}; if Bosco has another home, name \
                 it with --home",
                dirs.data_dir.display()
            );
            let mut store = assistant::pairing::PairingStore::open(&dirs.browser_db())?;
            if revoke_all {
                let (sessions, _) = store.clear()?;
                println!("revoked {sessions} browser sessions");
            } else {
                // That start cancels every pending link.
                anyhow::ensure!(
                    !assistant::restored::unsettled(&dirs),
                    "this restored home has not finished its first start: start it, wait a few \
                     seconds and ask for the link again"
                );
                let Some(now) = instant::to_ms(OffsetDateTime::now_utc()) else {
                    anyhow::bail!("the clock is out of range");
                };
                let code = store.mint_code(now)?;
                println!("open {}/#pair={code}", url.trim_end_matches('/'));
                println!("code {code} (single use, expires in 5 minutes)");
                if assistant::health::authentication_off(&dirs.config_dir, &dirs.data_dir) {
                    eprintln!("authentication is off: this link is of no use until it is back on");
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Commands::SeedDemo => {
            let home = cli
                .home
                .ok_or_else(|| anyhow::anyhow!("seed-demo requires an explicit --home"))?;
            let report = assistant::demo_home::seed(dirs(Some(home))?).await?;
            println!("{}", serde_json::to_string(&report)?);
            Ok(ExitCode::SUCCESS)
        }
        Commands::Webhook {
            command:
                WebhookCommand::Provision {
                    workflow,
                    token_file,
                    replace,
                },
        } => {
            let report =
                assistant::webhook::provision(dirs(cli.home)?, &workflow, &token_file, replace)
                    .await?;
            println!("{}", serde_json::to_string(&report)?);
            Ok(ExitCode::SUCCESS)
        }
        Commands::Health => {
            let dirs = dirs(cli.home)?;
            dirs.check_apart_from_withnav()?;
            let detail = assistant::health::detail(
                &dirs.engine_db(),
                &dirs.config_dir,
                &dirs.data_dir,
                assistant::health::now_ms(),
            );
            let report = assistant::health::report(&dirs, &detail);
            println!("{}", serde_json::to_string_pretty(&report)?);
            if detail.authentication == "off" {
                eprintln!("{}", no_authentication::warning(None, &dirs.config_dir));
            }
            Ok(if assistant::health::healthy(&detail) {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            })
        }
        Commands::Ext { command } => {
            let dirs = dirs(cli.home)?;
            let told = |faults: Vec<String>| {
                eprintln!("{} fault(s) to correct:", faults.len());
                for fault in &faults {
                    eprintln!("- {fault}");
                }
                ExitCode::FAILURE
            };
            Ok(match command {
                ExtCommand::Check { folder } => {
                    match assistant::extensions::check_folder(&dirs, &folder) {
                        Ok(shows) => {
                            println!("{}", shows.join("\n"));
                            println!("checks and tests pass");
                            ExitCode::SUCCESS
                        }
                        Err(faults) => told(faults),
                    }
                }
                ExtCommand::Propose { folder, sentence } => {
                    let patience = Duration::from_secs(120);
                    let done =
                        assistant::extensions::propose_folder(&dirs, &folder, &sentence, patience);
                    match done {
                        Ok(Some(card)) => {
                            println!("proposed: the card {card} waits for you on Aujourd'hui");
                            ExitCode::SUCCESS
                        }
                        Ok(None) => {
                            println!(
                                "left for Bosco: no running Bosco took it yet; its card comes once `bosco serve` runs on this home"
                            );
                            ExitCode::SUCCESS
                        }
                        Err(faults) => told(faults),
                    }
                }
            })
        }
        Commands::Backup { dir } => {
            let dirs = dirs(cli.home)?;
            print_not_included(&assistant::backup::not_included(&dirs));
            let report = assistant::backup::backup(dirs, &dir)?;
            println!("backup: {}", report.directory.display());
            println!("databases: {}", report.databases);
            println!("files: {}", report.files);
            print_not_included(&report.not_included);
            Ok(ExitCode::SUCCESS)
        }
        Commands::Restore { dir } => {
            let home = cli
                .home
                .ok_or_else(|| anyhow::anyhow!("restore requires an explicit --home"))?;
            let home = std::path::absolute(home)?;
            let report = assistant::restore::restore(&dir, &home)?;
            println!(
                "restored {} files into {}",
                report.files,
                report.home.display()
            );
            println!(
                "rewrote {} project permission rule(s) for the new home",
                report.rewritten_rules
            );
            println!(
                "left {} project permission rule(s) outside the old home unchanged",
                report.unchanged_project_rules
            );
            println!(
                "permission rules and workflow rights withdrawn since this backup are back: check Administration > Droits"
            );
            print_not_included(&assistant::backup::recorded_not_included(&dir));
            // An invalid file is refused, and explained, by the first start.
            if let Ok(restored) =
                AssistantDirs::under(&report.home).and_then(|dirs| dirs.configured())
                && restored.authentication_off
            {
                eprintln!("{}", no_authentication::warning(None, &restored.config_dir));
            }
            println!("next:");
            println!("  export BOSCO_TOKEN=<bearer token, at least 32 visible ASCII characters>");
            println!(
                "  set the provider API key or keep config/auth.json restored from the backup"
            );
            println!(
                "  provide the secrets vault key (the same key file or systemd credential); a \
                 backup never carries it"
            );
            println!(
                "  export BOSCO_TELEGRAM_BOT_TOKEN=<bot token> if Telegram is configured, or \
                 store the telegram_bot_token secret"
            );
            println!(
                "  this home holds {} unfinished workflow run(s): the first start stops them and \
                 sends nothing again, skips the schedules and missions that came due since the \
                 backup, blocks the tasks a persona would start by itself, and lists all of it in \
                 one incident",
                report.unfinished_runs
            );
            println!("  bosco --home {} serve", report.home.display());
            println!(
                "  every browser is signed out and every pending link is cancelled: bosco \
                 --home {} pair",
                report.home.display()
            );
            Ok(ExitCode::SUCCESS)
        }
        Commands::InstallService {
            listen,
            access,
            from_settings,
            force,
        } => {
            let home = cli
                .home
                .or_else(|| {
                    std::env::var_os("BOSCO_HOME")
                        .filter(|value| !value.is_empty())
                        .map(PathBuf::from)
                })
                .ok_or_else(|| {
                    anyhow::anyhow!("install-service requires an explicit --home or BOSCO_HOME")
                })?;
            let home = std::path::absolute(home)?;
            let dirs = AssistantDirs::under(&home)?.configured()?;
            let report = assistant::service::install(
                &home,
                &dirs,
                listen,
                (!from_settings).then(|| access.into()),
                force,
            )?;
            println!("unit: {}", report.unit.display());
            println!(
                "env: {} ({})",
                report.env.display(),
                if report.env_created {
                    "created"
                } else {
                    "existing, untouched"
                }
            );
            println!("credentials: {}", report.credentials_dir.display());
            if let Some(origin) = &report.access.public_origin {
                println!("public address: {origin}");
            }
            if !report.access.trusted_proxies.is_empty() {
                println!(
                    "trusted proxies: {}",
                    assistant::public_access::listed(&report.access.trusted_proxies)
                );
            }
            for name in &report.uncommented_env_names {
                eprintln!(
                    "warning: {} holds an uncommented {name}= line; seal the value as a systemd \
                     credential and remove the line (its value is never printed)",
                    report.env.display()
                );
            }
            println!("next steps:");
            println!("  edit {}", report.env.display());
            if !report.seal_commands.is_empty() {
                println!("  seal the missing credentials (one systemd encrypted credential each):");
                for command in &report.seal_commands {
                    println!("  {command}");
                }
            }
            println!("  systemctl --user daemon-reload");
            println!("  systemctl --user enable --now bosco");
            println!("  loginctl enable-linger $USER  # keep the service after logout");
            println!("  journalctl --user -u bosco");
            Ok(ExitCode::SUCCESS)
        }
        Commands::Vault { command } => {
            let dirs = dirs(cli.home)?;
            match command {
                VaultCommand::Init => {
                    let report = assistant::vault::init(&dirs.config_dir)?;
                    println!(
                        "vault: {}",
                        assistant::vault::path(&dirs.config_dir).display()
                    );
                    println!(
                        "key: {} ({})",
                        report.key_path.display(),
                        report.key_source.as_str()
                    );
                    println!("state: {}", report.status.state.as_str());
                    if report.migrated > 0 {
                        println!(
                            "migrated: {} secret(s) from {}",
                            report.migrated,
                            assistant::vault::LEGACY_FILE
                        );
                    }
                }
                VaultCommand::Status => {
                    let status = assistant::vault::status(&dirs.config_dir)?;
                    println!("state: {}", status.state.as_str());
                    match (status.key_path, status.key_source) {
                        (Some(path), Some(source)) => {
                            println!("key: {} ({})", path.display(), source.as_str());
                        }
                        _ => println!("key: missing"),
                    }
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Commands::Ask {
            prompt,
            model,
            timeout_secs,
        } => {
            let assistant = Assistant::start(dirs(cli.home)?)?;
            let code = match assistant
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
            };
            assistant.close().await;
            Ok(code)
        }
    }
}

/// Puts each provider key delivered by a systemd credential into the process environment the
/// provider crate reads its keys from. A credential overrides any value the environment held.
/// Only `serve` loads them, at the start of `main` before any thread exists.
fn load_provider_credentials(home: Option<&std::path::Path>) -> anyhow::Result<()> {
    let dirs = dirs(home.map(std::path::Path::to_path_buf))?;
    for name in assistant::service::provider_env_names(&dirs.config_dir) {
        let Some(value) = assistant::credentials::read_credential(&name)? else {
            continue;
        };
        // SAFETY: called at the very start of `main`, after `Cli::parse` and before the Tokio
        // runtime or any other thread is created. The tracing subscriber installed above writes
        // to stderr synchronously and spawns no thread, so no other thread reads or writes the
        // process environment concurrently.
        unsafe { std::env::set_var(&name, value) };
    }
    Ok(())
}

fn main() -> ExitCode {
    // `fetch` starts this same program under a memory limit to convert a page: nothing else runs
    // first, not even logging.
    let args: Vec<String> = std::env::args().collect();
    if let Some(code) = withnav_harness::tools::fetch::conversion_child(&args) {
        return ExitCode::from(u8::try_from(code).unwrap_or(1));
    }
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("BOSCO_LOG")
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
        .with_writer(assistant::journal::Journal::stderr())
        // Colour codes are noise in the journal of a service or in a file.
        .with_ansi(
            std::io::IsTerminal::is_terminal(&std::io::stderr())
                && std::env::var_os("NO_COLOR").is_none_or(|value| value.is_empty()),
        )
        .init();
    let cli = Cli::parse();
    if matches!(&cli.command, Commands::Serve { .. })
        && let Err(error) = load_provider_credentials(cli.home.as_deref())
    {
        eprintln!("error: {error}");
        return ExitCode::FAILURE;
    }
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::FAILURE;
        }
    };
    let result = runtime.block_on(run(cli));
    if result.is_ok() && RESTART.load(Ordering::Acquire) {
        // Blocking work still running is given this long to leave the databases.
        runtime.shutdown_timeout(std::time::Duration::from_secs(10));
        let error = assistant::restart::replace_this_process();
        eprintln!("error: Bosco stopped and could not start again: {error}");
        return ExitCode::FAILURE;
    }
    match result {
        Ok(code) => code,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}
