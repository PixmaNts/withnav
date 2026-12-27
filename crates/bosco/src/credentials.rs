//! Service credentials delivered by systemd as encrypted credentials.
//!
//! systemd sets `CREDENTIALS_DIRECTORY` to a private folder holding one file per
//! `LoadCredential=` or `LoadCredentialEncrypted=` entry the unit declares. A credential file must be
//! a regular file, not a symlink, that this user alone can read, in one of the two shapes systemd
//! makes: owned by the user in an owner-only mode (0400, 0600) in a user service; or, in a system
//! service that runs as another user than root, owned by root in mode 0440 with an access rule that
//! lets this user read and nobody else. One trailing newline is trimmed so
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

/// The access rules of `path` as the kernel stores them; empty without any, or when they cannot be
/// read.
#[cfg(target_os = "linux")]
fn access_rules(path: &Path) -> Vec<u8> {
    use std::ffi::{CString, c_char, c_void};
    use std::os::unix::ffi::OsStrExt;
    unsafe extern "C" {
        // From the C library the standard library is already linked with.
        fn lgetxattr(
            path: *const c_char,
            name: *const c_char,
            value: *mut c_void,
            size: usize,
        ) -> isize;
    }
    let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
        return Vec::new();
    };
    // Room for more rules than the one shape accepted holds: a longer list is refused either way.
    let mut rules = vec![0_u8; 256];
    // SAFETY: both strings end with a NUL, and at most `rules.len()` bytes are written to `rules`.
    let read = unsafe {
        lgetxattr(
            path.as_ptr(),
            c"system.posix_acl_access".as_ptr(),
            rules.as_mut_ptr().cast(),
            rules.len(),
        )
    };
    rules.truncate(usize::try_from(read).unwrap_or(0));
    rules
}

/// Whether a file of `owner` in `mode` with the access `rules` is what systemd gives a system service
/// that runs as `user`: root's, read-only, and open to that user and to nobody else. With such rules
/// the group digit of the mode is their mask, not the rights of a group, so the mode alone cannot tell.
#[cfg(target_os = "linux")]
fn opened_by_root(owner: u32, mode: u32, rules: &[u8], user: u32) -> bool {
    const VERSION: [u8; 4] = 2_u32.to_le_bytes();
    const READ: u16 = 4;
    let Some(entries) = rules.strip_prefix(&VERSION) else {
        return false;
    };
    let (entries, rest) = entries.as_chunks::<8>();
    // In the kernel's order: the owner, one named user, the owning group, the mask, everybody else.
    let entries: Vec<(u16, u16, u32)> = entries
        .iter()
        .map(|&[t0, t1, r0, r1, i0, i1, i2, i3]| {
            (
                u16::from_le_bytes([t0, t1]),
                u16::from_le_bytes([r0, r1]),
                u32::from_le_bytes([i0, i1, i2, i3]),
            )
        })
        .collect();
    owner == 0
        && mode == 0o440
        && rest.is_empty()
        && matches!(
            entries[..],
            [
                (0x01, READ, _),
                (0x02, READ, named),
                (0x04, 0, _),
                (0x10, READ, _),
                (0x20, 0, _),
            ] if named == user
        )
}

/// Reads one credential from `dir`, refusing anything but a regular file (never a symlink) that the
/// current user alone can read. `Ok(None)` when the credential file does not exist.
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
        let uid = crate::vault::current_uid();
        #[cfg(target_os = "linux")]
        let from_root =
            uid.is_some_and(|uid| opened_by_root(metadata.uid(), mode, &access_rules(&path), uid));
        #[cfg(not(target_os = "linux"))]
        let from_root = false;
        if !from_root {
            if mode & 0o077 != 0 {
                return Err(CredentialError::Permissions { path, mode });
            }
            if uid.is_some_and(|uid| metadata.uid() != uid) {
                return Err(CredentialError::Owner { path });
            }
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

    /// `system.posix_acl_access` as the kernel gives it: its version, then a tag, the rights and a
    /// user or group for each rule.
    #[cfg(target_os = "linux")]
    fn acl(rules: &[(u16, u16, u32)]) -> Vec<u8> {
        let mut bytes = 2_u32.to_le_bytes().to_vec();
        for (tag, rights, id) in rules {
            bytes.extend(tag.to_le_bytes());
            bytes.extend(rights.to_le_bytes());
            bytes.extend(id.to_le_bytes());
        }
        bytes
    }

    // Given a file of this user that an access rule opens to someone else
    // When it is read as a credential
    // Then it is refused as before: only root's files may carry a rule
    #[cfg(target_os = "linux")]
    #[test]
    fn an_ordinary_file_with_an_access_rule_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = credential(dir.path(), "shared", b"secret-value-xyz", 0o400);
        assert!(access_rules(&path).is_empty());
        let granted = std::process::Command::new("setfacl")
            .args(["-m", "u:65534:r"])
            .arg(&path)
            .status();
        if !granted.is_ok_and(|status| status.success()) {
            return; // No setfacl here, or a file system without access rules.
        }
        assert!(!access_rules(&path).is_empty());
        assert!(matches!(
            read_credential_from(dir.path(), "shared"),
            Err(CredentialError::Permissions { mode: 0o440, .. })
        ));
    }

    // Given the rules systemd puts on a credential of a system service that runs as user 990
    // When the file is judged for that user
    // Then it is accepted; it is not for another user, nor with any other owner, mode or reader
    #[cfg(target_os = "linux")]
    #[test]
    fn a_credential_root_opens_to_this_user_alone_is_private() {
        const NOBODY: u32 = u32::MAX;
        let systemd = [
            (0x01, 4, NOBODY),
            (0x02, 4, 990),
            (0x04, 0, NOBODY),
            (0x10, 4, NOBODY),
            (0x20, 0, NOBODY),
        ];
        assert!(opened_by_root(0, 0o440, &acl(&systemd), 990));

        assert!(!opened_by_root(0, 0o440, &acl(&systemd), 991));
        assert!(!opened_by_root(1000, 0o440, &acl(&systemd), 990));
        for mode in [0o444, 0o460, 0o640] {
            assert!(!opened_by_root(0, mode, &acl(&systemd), 990), "{mode:o}");
        }
        for (place, rule) in [
            (1, (0x02, 6, 990)),
            (2, (0x04, 4, NOBODY)),
            (4, (0x20, 4, NOBODY)),
        ] {
            let mut rules = systemd;
            rules[place] = rule;
            assert!(!opened_by_root(0, 0o440, &acl(&rules), 990), "{rule:?}");
        }
        for more in [(0x02, 4, 1000), (0x08, 4, 100)] {
            let mut rules = systemd.to_vec();
            rules.push(more);
            assert!(!opened_by_root(0, 0o440, &acl(&rules), 990), "{more:?}");
        }
        // Without a rule of its own, a readable group is a group that reads.
        assert!(!opened_by_root(0, 0o440, &[], 990));
        assert!(!opened_by_root(0, 0o440, &acl(&systemd)[..20], 990));
    }
}
