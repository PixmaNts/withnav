//! The owner's named secrets, kept outside the chat in `<config>/secrets.json` (mode 0600,
//! written atomically). A value is written once and read by name: for the Telegram bot token when
//! its environment variable is unset, and in `persona-mcp.json` as `{secret:NAME}`. No API answer,
//! log line or error carries a value.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use assistant_api::admin::AdminSecret;
use serde::{Deserialize, Serialize};

/// Serializes every read-modify-write of the store so two concurrent writes cannot lose one
/// another's change between the load and the atomic save.
static STORE_WRITES: Mutex<()> = Mutex::new(());

/// The store's file name, in the assistant's configuration directory.
pub const FILE: &str = "secrets.json";

/// The largest secret value accepted, in bytes.
pub const MAX_VALUE_BYTES: usize = 4096;

/// The store file's shape version.
const VERSION: u32 = 1;

/// Whether `name` can name a stored secret: `[a-z0-9_]{1,40}`.
pub fn valid_name(name: &str) -> bool {
    (1..=40).contains(&name.len())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

/// Whether `value` is a secret value: 1 to 4096 bytes.
pub fn valid_value(value: &str) -> bool {
    (1..=MAX_VALUE_BYTES).contains(&value.len())
}

#[derive(Debug, thiserror::Error)]
pub enum SecretError {
    #[error("a secret name must match [a-z0-9_]{{1,40}}")]
    InvalidName,
    #[error("a secret value must be 1 to 4096 bytes")]
    InvalidValue,
    #[error("{0}")]
    Store(String),
}

#[derive(Serialize, Deserialize)]
struct FileBody {
    version: u32,
    secrets: BTreeMap<String, Stored>,
}

#[derive(Serialize, Deserialize)]
struct Stored {
    value: String,
    set_at: String,
}

/// The store's path under `config_dir`.
pub fn path(config_dir: &Path) -> PathBuf {
    config_dir.join(FILE)
}

/// The stored names and the time each was set, in name order; never a value.
pub fn list(config_dir: &Path) -> Result<Vec<AdminSecret>, SecretError> {
    let store = load(&path(config_dir))?;
    Ok(store
        .into_iter()
        .map(|(name, stored)| AdminSecret {
            name,
            set_at: stored.set_at,
        })
        .collect())
}

/// One stored secret's value, or `None` when no secret has that name.
pub fn get(config_dir: &Path, name: &str) -> Result<Option<String>, SecretError> {
    if !valid_name(name) {
        return Err(SecretError::InvalidName);
    }
    Ok(load(&path(config_dir))?
        .remove(name)
        .map(|stored| stored.value))
}

/// Every stored secret, by name, for resolving references in a declaration file.
pub(crate) fn values(config_dir: &Path) -> Result<BTreeMap<String, String>, SecretError> {
    Ok(load(&path(config_dir))?
        .into_iter()
        .map(|(name, stored)| (name, stored.value))
        .collect())
}

/// Stores `value` under `name`, replacing any earlier value for that name.
pub fn set(config_dir: &Path, name: &str, value: &str) -> Result<(), SecretError> {
    if !valid_name(name) {
        return Err(SecretError::InvalidName);
    }
    if !valid_value(value) {
        return Err(SecretError::InvalidValue);
    }
    let _write = STORE_WRITES.lock().unwrap_or_else(|e| e.into_inner());
    let file = path(config_dir);
    let mut secrets = load(&file)?;
    secrets.insert(
        name.to_owned(),
        Stored {
            value: value.to_owned(),
            set_at: now_rfc3339(),
        },
    );
    save(config_dir, &file, secrets)
}

/// Removes `name`; returns whether it existed.
pub fn remove(config_dir: &Path, name: &str) -> Result<bool, SecretError> {
    if !valid_name(name) {
        return Err(SecretError::InvalidName);
    }
    let _write = STORE_WRITES.lock().unwrap_or_else(|e| e.into_inner());
    let file = path(config_dir);
    let mut secrets = load(&file)?;
    if secrets.remove(name).is_none() {
        return Ok(false);
    }
    save(config_dir, &file, secrets)?;
    Ok(true)
}

fn save(
    config_dir: &Path,
    file: &Path,
    secrets: BTreeMap<String, Stored>,
) -> Result<(), SecretError> {
    let bytes = serde_json::to_vec_pretty(&FileBody {
        version: VERSION,
        secrets,
    })
    .map_err(|error| SecretError::Store(format!("cannot encode {}: {error}", file.display())))?;
    crate::dirs::create_private(config_dir).map_err(|error| {
        SecretError::Store(format!("cannot create {}: {error}", config_dir.display()))
    })?;
    crate::persona_editor::write_atomically(file, &bytes)
        .map_err(|error| SecretError::Store(format!("cannot write {}: {error}", file.display())))
}

fn load(file: &Path) -> Result<BTreeMap<String, Stored>, SecretError> {
    let metadata = match std::fs::metadata(file) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(error) => {
            return Err(SecretError::Store(format!(
                "cannot read {}: {error}",
                file.display()
            )));
        }
    };
    if !metadata.is_file() {
        return Err(SecretError::Store(format!(
            "{} is not a regular file",
            file.display()
        )));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = metadata.permissions().mode() & 0o777;
        if mode & 0o077 != 0 {
            return Err(SecretError::Store(format!(
                "{} has insecure permissions {mode:o}; run: chmod 600 {}",
                file.display(),
                file.display()
            )));
        }
    }
    let text = std::fs::read_to_string(file)
        .map_err(|error| SecretError::Store(format!("cannot read {}: {error}", file.display())))?;
    // serde's own message can quote the value it rejected; report only where parsing failed and
    // what kind of failure it was, never the input.
    let body: FileBody = serde_json::from_str(&text).map_err(|error| {
        let category = match error.classify() {
            serde_json::error::Category::Io => "io",
            serde_json::error::Category::Syntax => "syntax",
            serde_json::error::Category::Data => "data",
            serde_json::error::Category::Eof => "eof",
        };
        SecretError::Store(format!(
            "{} is not a valid secret store: {category} at line {}, column {}",
            file.display(),
            error.line(),
            error.column()
        ))
    })?;
    if body.version != VERSION {
        return Err(SecretError::Store(format!(
            "{} has unsupported secret store version {}",
            file.display(),
            body.version
        )));
    }
    Ok(body.secrets)
}

fn now_rfc3339() -> String {
    let ms = time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000;
    let ms = i64::try_from(ms).unwrap_or(i64::MAX);
    time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000)
        .ok()
        .and_then(|instant| {
            instant
                .format(&time::format_description::well_known::Rfc3339)
                .ok()
        })
        .unwrap_or_default()
}
