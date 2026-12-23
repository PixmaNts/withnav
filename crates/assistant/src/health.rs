//! Health facts for the owner and the CLI: engine counts, schema, quick check and Telegram
//! configuration, without starting a server or personas and without exposing titles or ids.

use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use assistant_engine::latest_schema_version;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use rusqlite::{Connection, OpenFlags, params};
use serde::Serialize;
use serde_json::{Value, json};
use time::format_description::well_known::Rfc3339;

use crate::dirs::AssistantDirs;
use crate::telegram;

/// Above this database size `PRAGMA quick_check` is skipped instead of reading the whole file.
pub const QUICK_CHECK_LIMIT_BYTES: u64 = 1024 * 1024 * 1024;
/// Mirrors the engine's stalled-claim grace: five minutes.
const STALLED_CLAIM_MS: i64 = 5 * 60 * 1000;
/// URI path encoding for the immutable read-only open.
const URI_PATH: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'/')
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');
/// Longest quick-check failure text kept in the report.
const QUICK_CHECK_ERROR_CHARS: usize = 200;

#[derive(Debug, Clone, Serialize)]
pub struct HealthDetail {
    pub version: &'static str,
    /// The release this binary was built for, or `dev` ([`crate::update::RELEASE`]).
    pub release: &'static str,
    pub engine_schema: i64,
    pub latest_schema: i64,
    pub quick_check: String,
    pub migration_marker: bool,
    pub pending_cards: u64,
    pub unresolved_incidents: u64,
    pub stalled_runs: u64,
    /// Workflows stopped after three failures (`invalid`), which need the owner.
    pub disabled_workflows: u64,
    /// Workflows the owner retired: a choice, not a problem.
    pub retired_workflows: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_cron_admission: Option<String>,
    /// When the last nightly backup succeeded, absent before the first one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_automatic_backup: Option<String>,
    /// Whether a browser can sign in with the owner's e-mail and password; nothing of either.
    pub password_sign_in: bool,
    /// Whether a browser can sign in at the owner's identity provider; nothing of either.
    pub oidc_sign_in: bool,
    /// Why it cannot although an identity is linked: `vault_locked`, `vault_error` or
    /// `secret_missing`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub oidc_problem: Option<&'static str>,
    /// `off` when whoever reaches the assistant controls it, because its file says so or because a
    /// host runs so now. The owner's choice, so it does not make the health bad.
    pub authentication: &'static str,
    pub telegram: TelegramHealth,
    pub vault: VaultHealth,
}

#[derive(Debug, Clone, Serialize)]
pub struct VaultHealth {
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TelegramHealth {
    pub configured: bool,
    pub chat_id_set: bool,
    /// The file exists, is accepted and does not say `"enabled": false`.
    pub enabled: bool,
    /// A host of this home runs the channel now.
    pub running: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_digest_day: Option<String>,
}

/// The file a host keeps locked while its Telegram channel runs. A lock ends with its process,
/// so a killed host never reads as running; backups skip `*.lock`.
const RUNNING_MARK: &str = "telegram-running.lock";
/// The same for a host that runs without authentication, which its command line alone may say.
const OPEN_MARK: &str = "authentication-off.lock";

/// A mark held by this process. Dropping it unlocks the file before closing it: a process forked
/// meanwhile shares the lock until it runs its program, and would keep the mark up after its end.
pub struct Mark(fs::File);

impl Drop for Mark {
    fn drop(&mut self) {
        if let Err(error) = self.0.unlock() {
            tracing::warn!(%error, "a mark of the running host was not released");
        }
    }
}

/// Marks the channel of this home as running until the returned mark is dropped.
pub fn mark_telegram_running(data_dir: &Path) -> std::io::Result<Mark> {
    hold(&data_dir.join(RUNNING_MARK))
}

/// Marks this home as served without authentication until the returned mark is dropped.
pub fn mark_authentication_off(data_dir: &Path) -> anyhow::Result<Mark> {
    let mark = data_dir.join(OPEN_MARK);
    hold(&mark).map_err(|error| {
        anyhow::anyhow!(
            "not started: authentication is off, and {}, which tells it to the other commands, \
             cannot be made: {error}",
            mark.display()
        )
    })
}

/// Whether whoever reaches the assistant controls it: its file says so, or a host runs so now.
pub fn authentication_off(config_dir: &Path, data_dir: &Path) -> bool {
    crate::settings::read_authentication_off(config_dir) || held(&data_dir.join(OPEN_MARK))
}

fn hold(mark: &Path) -> std::io::Result<Mark> {
    let mark = fs::File::create(mark)?;
    mark.lock()?;
    Ok(Mark(mark))
}

/// [`HealthDetail::authentication`] in words.
pub fn authentication(off: bool) -> &'static str {
    if off { "off" } else { "on" }
}

fn held(mark: &Path) -> bool {
    // A shared try: two health reads at once never read each other as a running host.
    fs::File::open(mark)
        .is_ok_and(|mark| matches!(mark.try_lock_shared(), Err(fs::TryLockError::WouldBlock)))
}

/// The facts shown by `GET /api/v1/health/detail` and `bosco health`.
pub fn detail(engine_db: &Path, config_dir: &Path, data_dir: &Path, now_ms: i64) -> HealthDetail {
    let latest_schema = latest_schema_version();
    let migration_marker = sidecar(engine_db, ".migration-in-progress")
        .try_exists()
        .unwrap_or(false);
    let telegram = telegram_health(config_dir, data_dir);
    let authentication = authentication(authentication_off(config_dir, data_dir));
    let last_automatic_backup = crate::auto_backup::last_success(data_dir);
    let browser_db = data_dir.join("browser.db");
    let password_sign_in =
        first(&browser_db, "SELECT 1 FROM password_account", |_| Ok(())).is_some();
    let secret = linked_provider(&browser_db)
        .map(|provider| crate::oidc::client_secret(Some(config_dir), &provider));
    let oidc_sign_in = matches!(secret, Some(Ok(_)));
    let oidc_problem = secret.and_then(Result::err).map(|problem| problem.as_str());
    match open_engine_read_only(engine_db) {
        Ok(connection) => {
            let _ = connection.busy_timeout(Duration::from_secs(5));
            let engine_schema = connection
                .pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
                .unwrap_or(0);
            let quick_check = if fs::metadata(engine_db)
                .map(|metadata| metadata.len() > QUICK_CHECK_LIMIT_BYTES)
                .unwrap_or(false)
            {
                "skipped".to_owned()
            } else {
                safe_quick_check(
                    connection
                        .query_row("PRAGMA quick_check", [], |row| row.get::<_, String>(0))
                        .unwrap_or_else(|error| error.to_string()),
                )
            };
            let pending_cards = count(
                &connection,
                "SELECT count(*) FROM card WHERE state='pending'",
                [],
            );
            let unresolved_incidents = count(
                &connection,
                "SELECT count(*) FROM task WHERE category='effect_recovery' AND state NOT IN ('done','cancelled')",
                [],
            );
            let stalled_before = now_ms.saturating_sub(STALLED_CLAIM_MS);
            let stalled_runs = count(
                &connection,
                "SELECT count(*) FROM run WHERE state='running' AND (claim_expiry IS NULL OR claim_expiry < ?1)",
                params![stalled_before],
            );
            let disabled_workflows = count(
                &connection,
                "SELECT count(*) FROM workflow WHERE state = 'invalid'",
                [],
            );
            let retired_workflows = count(
                &connection,
                "SELECT count(*) FROM workflow WHERE state = 'disabled'",
                [],
            );
            let last_cron_admission = connection
                .query_row(
                    "SELECT occurred FROM event WHERE source_id='cron' ORDER BY admission_id DESC LIMIT 1",
                    [],
                    |row| row.get::<_, String>(0),
                )
                .ok()
                .and_then(|occurred| valid_instant(&occurred));
            HealthDetail {
                version: env!("CARGO_PKG_VERSION"),
                release: crate::update::RELEASE,
                engine_schema,
                latest_schema,
                quick_check,
                migration_marker,
                pending_cards,
                unresolved_incidents,
                stalled_runs,
                disabled_workflows,
                retired_workflows,
                last_cron_admission,
                last_automatic_backup,
                password_sign_in,
                oidc_sign_in,
                oidc_problem,
                authentication,
                telegram,
                vault: vault_health(config_dir),
            }
        }
        Err(error) => HealthDetail {
            version: env!("CARGO_PKG_VERSION"),
            release: crate::update::RELEASE,
            engine_schema: 0,
            latest_schema,
            quick_check: safe_quick_check(error.to_string()),
            migration_marker,
            pending_cards: 0,
            unresolved_incidents: 0,
            stalled_runs: 0,
            disabled_workflows: 0,
            retired_workflows: 0,
            last_cron_admission: None,
            last_automatic_backup,
            password_sign_in,
            oidc_sign_in,
            oidc_problem,
            authentication,
            telegram,
            vault: vault_health(config_dir),
        },
    }
}

fn vault_health(config_dir: &Path) -> VaultHealth {
    match crate::vault::status(config_dir) {
        Ok(status) => VaultHealth {
            state: status.state.as_str().to_owned(),
            message: None,
        },
        Err(error) => VaultHealth {
            state: "error".to_owned(),
            message: Some(error.to_string()),
        },
    }
}

/// Whether the health facts are healthy enough for a zero exit.
pub fn healthy(detail: &HealthDetail) -> bool {
    !detail.migration_marker && matches!(detail.quick_check.as_str(), "ok" | "skipped")
}

/// The CLI report: today's version and directory lines plus the health facts.
pub fn report(dirs: &AssistantDirs, detail: &HealthDetail) -> Value {
    let host = crate::profile::composition();
    let config = dirs.session_config();
    let mut report = json!({
        "product": "bosco",
        "version": env!("CARGO_PKG_VERSION"),
        "status": if healthy(detail) { "ok" } else { "degraded" },
        "config_dir": config.config_dir,
        "data_dir": config.data_dir,
        "history_db": config.history_db,
        "workspace": dirs.workspace,
        "personas_dir": dirs.personas_dir,
        "persona_roots": dirs.persona_roots,
        "models": {
            "path": dirs.models_path(),
            "present": dirs.models_path().is_file(),
        },
        "agents": host.agents.iter().flat_map(|a| a.all()).map(|a| a.id.to_string()).collect::<Vec<_>>(),
        "tools": [],
        "local_instructions": host.local_instructions,
        "flows": {
            "triggers": host.flows.catalogue.triggers.iter().map(|t| t.name.clone()).collect::<Vec<_>>(),
            "builtins": (host.flows.builtins)().into_iter().map(|(d, _)| d.flow.name).collect::<Vec<_>>(),
        },
    });
    if let (Some(object), Ok(Value::Object(detail))) =
        (report.as_object_mut(), serde_json::to_value(detail))
    {
        for (key, value) in detail {
            object.insert(key, value);
        }
    }
    report
}

/// Unix milliseconds for the health read's stalled-run cutoff.
pub fn now_ms() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(duration) => i64::try_from(duration.as_millis()).unwrap_or(i64::MAX),
        Err(_) => 0,
    }
}

/// Finds `(config_dir, data_dir)` for a host state that carries only the browser database path:
/// the standard home layout keeps `browser.db`, `telegram-state.json` under `data/` and
/// `telegram.json` under `config/` beside it; test hosts also place them at the home root.
pub fn layout_from_browser_db(browser_db: &Path) -> (PathBuf, PathBuf) {
    let data = browser_db
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    let root = if data.file_name().and_then(|name| name.to_str()) == Some("data") {
        data.parent().map(Path::to_path_buf)
    } else {
        Some(data.clone())
    };
    let mut config_candidates = Vec::new();
    if let Some(root) = &root {
        config_candidates.push(root.join("config"));
    }
    if let Some(parent) = data.parent()
        && !config_candidates
            .iter()
            .any(|candidate| candidate == &parent.join("config"))
    {
        config_candidates.push(parent.join("config"));
    }
    let config_dir = config_candidates
        .iter()
        .find(|candidate| candidate.join(telegram::CONFIG_FILE).is_file())
        .cloned()
        .or_else(|| config_candidates.into_iter().next())
        .unwrap_or_else(|| data.join("config"));

    let mut state_candidates = vec![data.join("telegram-state.json")];
    if let Some(root) = &root {
        state_candidates.push(root.join("data/telegram-state.json"));
    }
    let data_dir = state_candidates
        .into_iter()
        .find(|candidate| candidate.is_file())
        .and_then(|candidate| candidate.parent().map(Path::to_path_buf))
        .unwrap_or(data);
    (config_dir, data_dir)
}

/// Opens the engine database without writing: `immutable=1` when its WAL sidecars are absent
/// and no engine writer holds the lock file, otherwise the ordinary read-only connection.
fn open_engine_read_only(engine_db: &Path) -> rusqlite::Result<Connection> {
    let immutable = sidecars_absent(engine_db) && !engine_lock_held(engine_db);
    open_read_only(engine_db, immutable)
}

/// The first row of `query` in `browser.db`. Read without writing, like the engine database; `None`
/// also for a file that is missing, unreadable or of a release without the table.
fn first<T>(
    browser_db: &Path,
    query: &str,
    read: impl FnOnce(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
) -> Option<T> {
    open_read_only(browser_db, sidecars_absent(browser_db))
        .and_then(|connection| {
            connection.busy_timeout(Duration::from_secs(5))?;
            connection.query_row(query, [], read)
        })
        .ok()
}

/// The provider an identity is linked at.
fn linked_provider(browser_db: &Path) -> Option<crate::pairing::Provider> {
    let query = "SELECT issuer, client_id, name, subject FROM oidc_provider
                 WHERE subject IS NOT NULL";
    first(browser_db, query, crate::pairing::Provider::read)
}

fn open_read_only(database: &Path, immutable: bool) -> rusqlite::Result<Connection> {
    if immutable && let Some(path) = database.to_str() {
        let encoded = utf8_percent_encode(path, URI_PATH);
        let uri = format!("file:{encoded}?mode=ro&immutable=1");
        return Connection::open_with_flags(
            &uri,
            OpenFlags::SQLITE_OPEN_READ_ONLY
                | OpenFlags::SQLITE_OPEN_NO_MUTEX
                | OpenFlags::SQLITE_OPEN_URI,
        );
    }
    Connection::open_with_flags(
        database,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
}

fn sidecars_absent(engine_db: &Path) -> bool {
    !sidecar(engine_db, "-wal").try_exists().unwrap_or(true)
        && !sidecar(engine_db, "-shm").try_exists().unwrap_or(true)
}

/// Whether another process (or a live engine handle) holds `engine.db.lock`. Never creates the
/// lock file.
fn engine_lock_held(engine_db: &Path) -> bool {
    let lock_path = sidecar(engine_db, ".lock");
    let file = match OpenOptions::new().read(true).write(true).open(&lock_path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return false,
        Err(_) => return true,
    };
    match file.try_lock() {
        Ok(()) => false,
        Err(std::fs::TryLockError::WouldBlock) => true,
        Err(_) => true,
    }
}

fn safe_quick_check(text: String) -> String {
    if matches!(text.as_str(), "ok" | "skipped") {
        return text;
    }
    let cleaned: String = text
        .chars()
        .filter(|c| !c.is_control() && *c != '<' && *c != '>')
        .take(QUICK_CHECK_ERROR_CHARS)
        .collect();
    if cleaned.trim().is_empty() {
        "unreadable".to_owned()
    } else {
        cleaned
    }
}

fn valid_instant(value: &str) -> Option<String> {
    let parsed = time::OffsetDateTime::parse(value, &Rfc3339).ok()?;
    parsed.to_offset(time::UtcOffset::UTC).format(&Rfc3339).ok()
}

fn valid_digest_day(value: &str) -> Option<String> {
    if value.len() != 10 {
        return None;
    }
    let bytes = value.as_bytes();
    if bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    if bytes
        .iter()
        .enumerate()
        .any(|(index, byte)| index != 4 && index != 7 && !byte.is_ascii_digit())
    {
        return None;
    }
    let year = value[0..4].parse::<i32>().ok()?;
    let month = value[5..7].parse::<u8>().ok()?;
    let day = value[8..10].parse::<u8>().ok()?;
    let month = time::Month::try_from(month).ok()?;
    time::Date::from_calendar_date(year, month, day).ok()?;
    Some(value.to_owned())
}

fn telegram_health(config_dir: &Path, data_dir: &Path) -> TelegramHealth {
    let (configured, chat_id_set, enabled) = match telegram::config(config_dir) {
        Ok(Some(config)) => (true, config.private_chat.is_some(), config.enabled),
        _ => (false, false, false),
    };
    let last_digest_day = fs::read(data_dir.join("telegram-state.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|state| {
            state
                .get("last_digest_day")
                .and_then(Value::as_str)
                .and_then(valid_digest_day)
        });
    TelegramHealth {
        configured,
        chat_id_set,
        enabled,
        running: held(&data_dir.join(RUNNING_MARK)),
        last_digest_day,
    }
}

fn count<P: rusqlite::Params>(connection: &Connection, sql: &str, params: P) -> u64 {
    connection
        .query_row(sql, params, |row| row.get::<_, i64>(0))
        .ok()
        .and_then(|value| u64::try_from(value).ok())
        .unwrap_or(0)
}

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}
