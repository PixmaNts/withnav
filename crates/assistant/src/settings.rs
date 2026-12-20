//! The owner's settings kept in `config/telegram.json` and `config/assistant.json`: read them for
//! the Administration screen and write them atomically, preserving the fields the screen does not
//! edit. Both files are plain JSON and stay hand-editable; the revision is the SHA-256 of their
//! bytes, so a hand edit or another save is seen as a stale form.

use std::path::Path;

use assistant_api::admin::{
    AdminAutoTaskSettings, AdminSettingsState, AdminSettingsWrite, AdminTelegramSettings,
};
use assistant_api::web::Diagnostic;
use sha2::{Digest, Sha256};

use crate::dirs::{AutoTaskSettings, SETTINGS_FILE, parse_auto_tasks};
use crate::telegram::{self, CONFIG_FILE};

/// The settings are read by the Telegram channel and the automatic-task loop at start: a save
/// applies at the next start.
pub const APPLIES_RESTART: &str = "restart";

/// What one settings write came to.
#[derive(Clone, Debug, PartialEq)]
pub enum SettingsWriteOutcome {
    Applied(AdminSettingsState),
    Stale { current: String },
    Refused(Vec<Diagnostic>),
}

/// The owner's settings as the files hold them now, with defaults when a file or key is absent.
pub fn read(config_dir: &Path) -> Result<AdminSettingsState, String> {
    let assistant_text = read_optional(&config_dir.join(SETTINGS_FILE))?;
    let telegram_text = read_optional(&config_dir.join(CONFIG_FILE))?;
    let auto_tasks = match &assistant_text {
        Some(text) => auto_tasks_of(text)?,
        None => AutoTaskSettings::default(),
    };
    let telegram = if telegram_text.is_some() {
        telegram::config(config_dir)?.map(|config| AdminTelegramSettings {
            quiet_start: config.quiet_start,
            quiet_end: config.quiet_end,
            notify_enabled: config.notify.enabled,
            max_per_hour: config.notify.max_per_hour,
            web_url: config.web_url,
            digest_at: config.digest_at,
        })
    } else {
        None
    };
    let revision = revision_of(
        assistant_text.as_deref().map(str::as_bytes),
        telegram_text.as_deref().map(str::as_bytes),
    );
    Ok(AdminSettingsState {
        revision,
        telegram,
        auto_tasks: wire_auto(auto_tasks),
        applies: APPLIES_RESTART.to_owned(),
    })
}

/// Validates and writes the settings named by `request` at the revision read. Both files are
/// written atomically; the fields the screen does not edit are kept.
pub fn write(
    config_dir: &Path,
    request: &AdminSettingsWrite,
) -> Result<SettingsWriteOutcome, String> {
    let mut errors = Vec::new();
    let auto_tasks = validate_auto_tasks(&request.auto_tasks, &mut errors);
    let telegram = match &request.telegram {
        Some(settings) => validate_telegram(settings, &mut errors),
        None => None,
    };
    if !errors.is_empty() {
        return Ok(SettingsWriteOutcome::Refused(errors));
    }
    let auto_tasks = auto_tasks.expect("validated automatic-task bounds");
    let telegram_path = config_dir.join(CONFIG_FILE);
    let assistant_path = config_dir.join(SETTINGS_FILE);
    let assistant_old = read_optional(&assistant_path)?;
    let telegram_old = read_optional(&telegram_path)?;
    match (&telegram_old, &request.telegram) {
        (Some(_), None) => {
            return Ok(SettingsWriteOutcome::Refused(vec![diagnostic(
                "/telegram",
                "telegram settings are required while config/telegram.json exists",
            )]));
        }
        (None, Some(_)) => {
            return Ok(SettingsWriteOutcome::Refused(vec![diagnostic(
                "/telegram",
                "config/telegram.json does not exist; create it to configure Telegram",
            )]));
        }
        _ => {}
    }
    let current = revision_of(
        assistant_old.as_deref().map(str::as_bytes),
        telegram_old.as_deref().map(str::as_bytes),
    );
    if request.revision != current {
        return Ok(SettingsWriteOutcome::Stale { current });
    }
    let assistant_bytes = assistant_bytes(assistant_old.as_deref(), auto_tasks)?;
    let telegram_bytes = match (&telegram_old, &telegram) {
        (Some(text), Some(settings)) => Some(telegram_bytes(text, settings)?),
        _ => None,
    };
    crate::dirs::create_private(config_dir).map_err(|error| error.to_string())?;
    crate::persona_editor::write_atomically(&assistant_path, &assistant_bytes)
        .map_err(|error| format!("{}: {error}", assistant_path.display()))?;
    if let (Some(bytes), true) = (&telegram_bytes, telegram_old.is_some()) {
        crate::persona_editor::write_atomically(&telegram_path, bytes)
            .map_err(|error| format!("{}: {error}", telegram_path.display()))?;
    }
    let revision = revision_of(Some(&assistant_bytes), telegram_bytes.as_deref());
    Ok(SettingsWriteOutcome::Applied(AdminSettingsState {
        revision,
        telegram,
        auto_tasks: wire_auto(auto_tasks),
        applies: APPLIES_RESTART.to_owned(),
    }))
}

fn validate_telegram(
    settings: &AdminTelegramSettings,
    errors: &mut Vec<Diagnostic>,
) -> Option<AdminTelegramSettings> {
    let before = errors.len();
    if let Err(message) = telegram::check_hh_mm("quiet_start", &settings.quiet_start) {
        errors.push(diagnostic("/telegram/quiet_start", message));
    }
    if let Err(message) = telegram::check_hh_mm("quiet_end", &settings.quiet_end) {
        errors.push(diagnostic("/telegram/quiet_end", message));
    }
    if errors.len() == before && settings.quiet_start == settings.quiet_end {
        errors.push(diagnostic(
            "/telegram/quiet_end",
            "quiet_end must differ from quiet_start",
        ));
    }
    if let Some(digest) = settings.digest_at.as_deref()
        && let Err(message) = telegram::check_hh_mm("digest_at", digest)
    {
        errors.push(diagnostic("/telegram/digest_at", message));
    }
    let limit = telegram::max_per_hour_limit();
    if !(1..=limit).contains(&settings.max_per_hour) {
        errors.push(diagnostic(
            "/telegram/max_per_hour",
            format!("notify.max_per_hour is between 1 and {limit}"),
        ));
    }
    let web_url = match settings.web_url.as_deref() {
        Some(url) => match telegram::web_app_url(url) {
            Ok(normalized) => Some(normalized),
            Err(message) => {
                errors.push(diagnostic("/telegram/web_url", message));
                None
            }
        },
        None => None,
    };
    if errors.len() != before {
        return None;
    }
    Some(AdminTelegramSettings {
        quiet_start: settings.quiet_start.clone(),
        quiet_end: settings.quiet_end.clone(),
        notify_enabled: settings.notify_enabled,
        max_per_hour: settings.max_per_hour,
        web_url,
        digest_at: settings.digest_at.clone(),
    })
}

fn validate_auto_tasks(
    settings: &AdminAutoTaskSettings,
    errors: &mut Vec<Diagnostic>,
) -> Option<AutoTaskSettings> {
    let bound = |field: &str, value: u64, errors: &mut Vec<Diagnostic>| -> Option<usize> {
        if (1..=100).contains(&value) {
            Some(usize::try_from(value).unwrap_or(100))
        } else {
            errors.push(diagnostic(
                &format!("/auto_tasks/{field}"),
                format!("auto_tasks.{field} must be an integer from 1 to 100"),
            ));
            None
        }
    };
    let per_persona = bound("per_persona", settings.per_persona, errors);
    let total = bound("total", settings.total, errors);
    let per_hour = bound("per_hour", settings.per_hour, errors);
    match (per_persona, total, per_hour) {
        (Some(per_persona), Some(total), Some(per_hour)) => Some(AutoTaskSettings {
            per_persona,
            total,
            per_hour,
        }),
        _ => None,
    }
}

fn assistant_bytes(
    existing: Option<&str>,
    auto_tasks: AutoTaskSettings,
) -> Result<Vec<u8>, String> {
    let mut document: serde_json::Value = match existing {
        Some(text) => serde_json::from_str(text)
            .map_err(|error| format!("{SETTINGS_FILE}: cannot parse: {error}"))?,
        None => serde_json::json!({}),
    };
    let Some(object) = document.as_object_mut() else {
        return Err(format!("{SETTINGS_FILE} is not a JSON object"));
    };
    object.insert(
        "auto_tasks".to_owned(),
        serde_json::json!({
            "per_persona": auto_tasks.per_persona,
            "total": auto_tasks.total,
            "per_hour": auto_tasks.per_hour,
        }),
    );
    serde_json::to_vec_pretty(&document)
        .map_err(|error| format!("{SETTINGS_FILE}: cannot encode: {error}"))
}

fn telegram_bytes(existing: &str, settings: &AdminTelegramSettings) -> Result<Vec<u8>, String> {
    let mut document: serde_json::Value = serde_json::from_str(existing)
        .map_err(|error| format!("{CONFIG_FILE}: cannot parse: {error}"))?;
    let Some(object) = document.as_object_mut() else {
        return Err(format!("{CONFIG_FILE} is not a JSON object"));
    };
    {
        let notify = object
            .entry("notify".to_owned())
            .or_insert_with(|| serde_json::json!({}));
        let Some(notify) = notify.as_object_mut() else {
            return Err(format!("{CONFIG_FILE}: notify is not an object"));
        };
        notify.insert(
            "enabled".to_owned(),
            serde_json::json!(settings.notify_enabled),
        );
        notify.insert(
            "max_per_hour".to_owned(),
            serde_json::json!(settings.max_per_hour),
        );
    }
    object.insert(
        "quiet_start".to_owned(),
        serde_json::json!(settings.quiet_start),
    );
    object.insert(
        "quiet_end".to_owned(),
        serde_json::json!(settings.quiet_end),
    );
    match &settings.digest_at {
        Some(at) => {
            object.insert("digest_at".to_owned(), serde_json::json!(at));
        }
        None => {
            object.insert("digest_at".to_owned(), serde_json::Value::Null);
        }
    }
    match &settings.web_url {
        Some(url) => {
            object.insert("web_url".to_owned(), serde_json::json!(url));
        }
        None => {
            object.remove("web_url");
        }
    }
    serde_json::to_vec_pretty(&document)
        .map_err(|error| format!("{CONFIG_FILE}: cannot encode: {error}"))
}

fn auto_tasks_of(text: &str) -> Result<AutoTaskSettings, String> {
    let document: serde_json::Value = serde_json::from_str(text)
        .map_err(|error| format!("{SETTINGS_FILE}: cannot parse: {error}"))?;
    let object = document
        .as_object()
        .ok_or_else(|| format!("{SETTINGS_FILE} is not a JSON object"))?;
    parse_auto_tasks(object.get("auto_tasks").cloned())
}

fn wire_auto(auto_tasks: AutoTaskSettings) -> AdminAutoTaskSettings {
    AdminAutoTaskSettings {
        per_persona: auto_tasks.per_persona as u64,
        total: auto_tasks.total as u64,
        per_hour: auto_tasks.per_hour as u64,
    }
}

fn revision_of(assistant: Option<&[u8]>, telegram: Option<&[u8]>) -> String {
    let mut hasher = Sha256::new();
    for bytes in [assistant, telegram] {
        match bytes {
            Some(bytes) => {
                hasher.update([1u8]);
                hasher.update((bytes.len() as u64).to_be_bytes());
                hasher.update(bytes);
            }
            None => hasher.update([0u8]),
        }
    }
    format!("sha256:{}", hex::encode(hasher.finalize()))
}

fn read_optional(path: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

fn diagnostic(path: &str, message: impl Into<String>) -> Diagnostic {
    Diagnostic {
        code: "invalid".to_owned(),
        path: path.to_owned(),
        step_id: None,
        message: message.into(),
    }
}
