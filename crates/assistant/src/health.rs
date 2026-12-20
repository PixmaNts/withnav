//! Health facts for the owner and the CLI: engine counts, schema, quick check and Telegram
//! configuration, without starting a server or personas and without exposing titles or ids.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use assistant_engine::latest_schema_version;
use rusqlite::{Connection, OpenFlags, params};
use serde::Serialize;
use serde_json::{Value, json};

use crate::dirs::AssistantDirs;
use crate::telegram;

/// Above this database size `PRAGMA quick_check` is skipped instead of reading the whole file.
pub const QUICK_CHECK_LIMIT_BYTES: u64 = 1024 * 1024 * 1024;
/// Mirrors the engine's stalled-claim grace: five minutes.
const STALLED_CLAIM_MS: i64 = 5 * 60 * 1000;

#[derive(Debug, Clone, Serialize)]
pub struct HealthDetail {
    pub version: &'static str,
    pub engine_schema: i64,
    pub latest_schema: i64,
    pub quick_check: String,
    pub migration_marker: bool,
    pub pending_cards: u64,
    pub unresolved_incidents: u64,
    pub stalled_runs: u64,
    pub disabled_workflows: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_cron_admission: Option<String>,
    pub telegram: TelegramHealth,
}

#[derive(Debug, Clone, Serialize)]
pub struct TelegramHealth {
    pub configured: bool,
    pub chat_id_set: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_digest_day: Option<String>,
}

/// The facts shown by `GET /api/v1/health/detail` and `assistant health`.
pub fn detail(engine_db: &Path, config_dir: &Path, data_dir: &Path, now_ms: i64) -> HealthDetail {
    let latest_schema = latest_schema_version();
    let migration_marker = sidecar(engine_db, ".migration-in-progress")
        .try_exists()
        .unwrap_or(false);
    let telegram = telegram_health(config_dir, data_dir);
    match Connection::open_with_flags(
        engine_db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) {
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
                connection
                    .query_row("PRAGMA quick_check", [], |row| row.get::<_, String>(0))
                    .unwrap_or_else(|error| error.to_string())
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
                "SELECT count(*) FROM workflow WHERE state <> 'enabled'",
                [],
            );
            let last_cron_admission = connection
                .query_row(
                    "SELECT occurred FROM event WHERE source_id='cron' ORDER BY admission_id DESC LIMIT 1",
                    [],
                    |row| row.get::<_, String>(0),
                )
                .ok()
                .filter(|occurred| !occurred.is_empty());
            HealthDetail {
                version: env!("CARGO_PKG_VERSION"),
                engine_schema,
                latest_schema,
                quick_check,
                migration_marker,
                pending_cards,
                unresolved_incidents,
                stalled_runs,
                disabled_workflows,
                last_cron_admission,
                telegram,
            }
        }
        Err(error) => HealthDetail {
            version: env!("CARGO_PKG_VERSION"),
            engine_schema: 0,
            latest_schema,
            quick_check: error.to_string(),
            migration_marker,
            pending_cards: 0,
            unresolved_incidents: 0,
            stalled_runs: 0,
            disabled_workflows: 0,
            last_cron_admission: None,
            telegram,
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
        "product": "assistant",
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

fn telegram_health(config_dir: &Path, data_dir: &Path) -> TelegramHealth {
    let (configured, chat_id_set) = match telegram::config(config_dir) {
        Ok(Some(config)) => (true, config.private_chat.is_some()),
        _ => (false, false),
    };
    let last_digest_day = fs::read(data_dir.join("telegram-state.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|state| {
            state
                .get("last_digest_day")
                .and_then(Value::as_str)
                .filter(|day| !day.is_empty())
                .map(str::to_owned)
        });
    TelegramHealth {
        configured,
        chat_id_set,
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
