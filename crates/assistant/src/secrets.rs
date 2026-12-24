//! The owner's named secrets, kept outside the chat in the encrypted vault
//! `<config>/secrets.vault` (see [`crate::vault`]). A value is written once and read by name:
//! for the Telegram bot token when its environment variable is unset, and in `persona-mcp.json`
//! as `{secret:NAME}`. No API answer, log line or error carries a value.
//!
//! The plaintext `secrets.json` of earlier homes is only read to migrate it into the vault at
//! start or by `bosco vault init`; after migration no code path reads values from it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use assistant_api::admin::AdminSecret;

/// The vault file that holds the secrets, in the assistant's configuration directory.
pub const FILE: &str = crate::vault::FILE;

/// The largest secret value accepted, in bytes.
pub const MAX_VALUE_BYTES: usize = 4096;

/// Whether `name` can name a stored secret: `[a-z0-9_]{1,40}`.
pub fn valid_name(name: &str) -> bool {
    (1..=40).contains(&name.len())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

/// Why `name` is not one of the owner's named secrets, though it is in the vault: it is written and
/// used by one screen, which asks for a proof the general one does not.
pub fn reserved(name: &str) -> Option<&'static str> {
    (name == crate::oidc::CLIENT_SECRET).then_some(
        "oidc_client_secret is the identity provider's, managed in Administration › Connexion only",
    )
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
    #[error("the secrets vault is locked: {}", .0.reason())]
    Locked(crate::vault::VaultState),
    #[error("{0}")]
    Store(String),
}

/// The vault's path under `config_dir`.
pub fn path(config_dir: &Path) -> PathBuf {
    crate::vault::path(config_dir)
}

/// The stored names and the time each was set, in name order; never a value. Available while
/// the vault is locked (names are not secret).
pub fn list(config_dir: &Path) -> Result<Vec<AdminSecret>, SecretError> {
    let names = crate::vault::list_names(config_dir).map_err(store)?;
    Ok(names
        .into_iter()
        .map(|(name, set_at)| AdminSecret { name, set_at })
        .collect())
}

/// One stored secret's value, or `None` when no secret has that name. Refused while locked.
pub fn get(config_dir: &Path, name: &str) -> Result<Option<String>, SecretError> {
    if !valid_name(name) {
        return Err(SecretError::InvalidName);
    }
    match crate::vault::read_secret(config_dir, name).map_err(store)? {
        Ok(value) => Ok(value),
        Err(state) => Err(SecretError::Locked(state)),
    }
}

/// Every stored secret, by name, for resolving references in a declaration file. Refused while
/// locked.
pub(crate) fn values(config_dir: &Path) -> Result<BTreeMap<String, String>, SecretError> {
    match crate::vault::read_values(config_dir).map_err(store)? {
        Ok(values) => Ok(values),
        Err(state) => Err(SecretError::Locked(state)),
    }
}

/// Stores `value` under `name`, replacing any earlier value for that name. Refused while locked.
pub fn set(config_dir: &Path, name: &str, value: &str) -> Result<(), SecretError> {
    if !valid_name(name) {
        return Err(SecretError::InvalidName);
    }
    if !valid_value(value) {
        return Err(SecretError::InvalidValue);
    }
    let set_at = now_rfc3339();
    match crate::vault::write_secret(config_dir, name, value, &set_at).map_err(store)? {
        Ok(()) => Ok(()),
        Err(state) => Err(SecretError::Locked(state)),
    }
}

/// [`set`] for a name no secret has: `false`, with nothing written, when one does. `set_at`
/// identifies this write for [`remove_set_at`].
pub(crate) fn create(
    config_dir: &Path,
    name: &str,
    value: &str,
    set_at: &str,
) -> Result<bool, SecretError> {
    if !valid_name(name) {
        return Err(SecretError::InvalidName);
    }
    if !valid_value(value) {
        return Err(SecretError::InvalidValue);
    }
    crate::vault::create_secret(config_dir, name, value, set_at)
        .map_err(store)?
        .map_err(SecretError::Locked)
}

/// Removes `name` unless it was written again since `set_at`.
pub(crate) fn remove_set_at(
    config_dir: &Path,
    name: &str,
    set_at: &str,
) -> Result<(), SecretError> {
    crate::vault::delete_secret_set_at(config_dir, name, set_at)
        .map_err(store)?
        .map_err(SecretError::Locked)
}

/// Removes `name`; returns whether it existed. Refused while locked.
pub fn remove(config_dir: &Path, name: &str) -> Result<bool, SecretError> {
    if !valid_name(name) {
        return Err(SecretError::InvalidName);
    }
    match crate::vault::delete_secret(config_dir, name).map_err(store)? {
        Ok(existed) => Ok(existed),
        Err(state) => Err(SecretError::Locked(state)),
    }
}

fn store(error: crate::vault::VaultError) -> SecretError {
    SecretError::Store(error.to_string())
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
