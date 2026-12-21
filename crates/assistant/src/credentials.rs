//! Service credentials delivered by systemd as encrypted credentials.
//!
//! systemd sets `CREDENTIALS_DIRECTORY` to a private folder holding one file per
//! `LoadCredentialEncrypted=` entry the unit declares. A credential file must be a regular file,
//! not a symlink, owned by the service's user and readable by its owner alone: systemd creates
//! them 0400, so any owner-only mode (0400, 0600) is accepted. One trailing newline is trimmed so
//! a sealed value written with `echo` or a here-document reads as the same token. Values are
//! never logged or placed in error messages; those name the path instead.

use std::path::{Path, PathBuf};

/// systemd sets this to the directory holding its credentials.
pub const CREDENTIALS_ENV: &str = "CREDENTIALS_DIRECTORY";
/// The credential holding the 32-byte secrets vault key.
pub const VAULT_KEY_CREDENTIAL: &str = "vault-key";
/// The credential holding the owner API's read-only bearer token.
pub const HOST_TOKEN_CREDENTIAL: &str = "host-token";
/// The credential holding the Telegram bot token.
pub const TELEGRAM_BOT_TOKEN_CREDENTIAL: &str = "telegram-bot-token";

#[derive(Debug, thiserror::Error)]
pub enum CredentialError {
    #[error("the credential {path} is not a regular file")]
    Shape { path: PathBuf },
    #[error(
        "the credential {path} has insecure permissions {mode:o}; it must be readable by its owner alone (0400)"
    )]
    Permissions { path: PathBuf, mode: u32 },
    #[error("the credential {path} is not owned by this user")]
    Owner { path: PathBuf },
    #[error("cannot read the credential {path}: {source}")]
    Unreadable {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("the credential {path} is not valid UTF-8")]
    NotUtf8 { path: PathBuf },
    #[error("invalid credential name {name:?}")]
    Name { name: String },
}

/// The credentials folder systemd points the process at, when it set one.
pub fn dir() -> Option<PathBuf> {
    std::env::var_os(CREDENTIALS_ENV)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && !name.contains(['/', '\\', '\0']) && name != "." && name != ".."
}

/// Reads one credential from `dir`, refusing anything but a regular file (never a symlink) of an
/// owner-only mode owned by the current user. `Ok(None)` when the credential file does not exist.
pub fn read_credential_from(dir: &Path, name: &str) -> Result<Option<String>, CredentialError> {
    if !valid_name(name) {
        return Err(CredentialError::Name {
            name: name.to_owned(),
        });
    }
    let path = dir.join(name);
    let metadata = match std::fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(CredentialError::Unreadable {
                path: path.clone(),
                source,
            });
        }
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(CredentialError::Shape { path });
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let mode = metadata.permissions().mode() & 0o777;
        if mode & 0o077 != 0 {
            return Err(CredentialError::Permissions { path, mode });
        }
        if let Some(uid) = crate::vault::current_uid()
            && metadata.uid() != uid
        {
            return Err(CredentialError::Owner { path });
        }
    }
    let bytes = std::fs::read(&path).map_err(|source| CredentialError::Unreadable {
        path: path.clone(),
        source,
    })?;
    let mut value =
        String::from_utf8(bytes).map_err(|_| CredentialError::NotUtf8 { path: path.clone() })?;
    if value.ends_with('\n') {
        value.pop();
        if value.ends_with('\r') {
            value.pop();
        }
    }
    Ok(Some(value))
}

/// Reads the named credential from `$CREDENTIALS_DIRECTORY`; `Ok(None)` when systemd set no
/// credentials folder or the credential does not exist.
pub fn read_credential(name: &str) -> Result<Option<String>, CredentialError> {
    let Some(dir) = dir() else {
        return Ok(None);
    };
    read_credential_from(&dir, name)
}

/// The credential's value when present, else the environment variable's value; the credential
/// always wins over the environment.
pub fn credential_or_env(credential: &str, env: &str) -> Result<Option<String>, CredentialError> {
    if let Some(value) = read_credential(credential)? {
        return Ok(Some(value));
    }
    Ok(std::env::var(env).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn credential(dir: &Path, name: &str, contents: &[u8], mode: u32) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, contents).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        }
        #[cfg(not(unix))]
        let _ = mode;
        path
    }

    #[test]
    fn reads_an_owner_only_credential_and_trims_one_newline() {
        let dir = tempfile::tempdir().unwrap();
        credential(dir.path(), "token", b"value-with-newline\n", 0o400);
        assert_eq!(
            read_credential_from(dir.path(), "token")
                .unwrap()
                .as_deref(),
            Some("value-with-newline")
        );
        credential(dir.path(), "plain", b"value", 0o600);
        assert_eq!(
            read_credential_from(dir.path(), "plain")
                .unwrap()
                .as_deref(),
            Some("value")
        );
        assert_eq!(read_credential_from(dir.path(), "missing").unwrap(), None);
    }

    #[test]
    fn refuses_insecure_symlinked_or_named_credentials_without_echoing_values() {
        let dir = tempfile::tempdir().unwrap();
        credential(dir.path(), "group", b"secret-value-xyz", 0o440);
        let error = read_credential_from(dir.path(), "group")
            .unwrap_err()
            .to_string();
        assert!(error.contains("group"), "{error}");
        assert!(!error.contains("secret-value-xyz"), "{error}");

        credential(dir.path(), "target", b"secret-value-xyz", 0o400);
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.path().join("target"), dir.path().join("link")).unwrap();
            let error = read_credential_from(dir.path(), "link")
                .unwrap_err()
                .to_string();
            assert!(error.contains("link"), "{error}");
            assert!(!error.contains("secret-value-xyz"), "{error}");
        }

        assert!(read_credential_from(dir.path(), "../escape").is_err());
        assert!(read_credential_from(dir.path(), "a/b").is_err());
        assert!(read_credential_from(dir.path(), "").is_err());
        let directory = dir.path().join("folder");
        std::fs::create_dir(&directory).unwrap();
        assert!(read_credential_from(dir.path(), "folder").is_err());
    }
}
