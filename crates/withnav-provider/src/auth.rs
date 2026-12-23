use std::collections::BTreeMap;
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::error::ProviderError;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows::check_perms_or_fail;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthEntry {
    pub api_key: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AuthStore {
    pub providers: BTreeMap<String, AuthEntry>,
}

pub fn default_config_dir() -> Option<PathBuf> {
    super::dirs::config_dir()
}

/// Replaces the DACL of `path` (file or directory) with a protected one granting full access to
/// the current user, SYSTEM and Administrators only: what `auth.json` carries, reused by other
/// private files.
#[cfg(windows)]
pub fn protect_private(path: &Path) -> Result<(), ProviderError> {
    windows::protect(path)
}

/// Fails unless every ACE on `path` grants access to the current user, SYSTEM or Administrators
/// only.
#[cfg(windows)]
pub fn check_private(path: &Path) -> Result<(), ProviderError> {
    windows::check_perms_or_fail(path)
}

/// Replaces the DACL of `path` with a protected one granting the current user alone.
#[cfg(windows)]
pub fn protect_owner_only(path: &Path) -> Result<(), ProviderError> {
    windows::protect_owner_only(path)
}

/// Fails unless every ACE on `path` grants the current user alone.
#[cfg(windows)]
pub fn check_owner_only(path: &Path) -> Result<(), ProviderError> {
    windows::check_owner_only(path)
}

fn auth_path(config_dir: &Path) -> PathBuf {
    config_dir.join("auth.json")
}

pub fn load_store(config_dir: &Path) -> Result<AuthStore, ProviderError> {
    let Some(text) = read_store(config_dir)? else {
        return Ok(AuthStore::default());
    };
    parse_store(&text)
}

/// Read one permission-checked snapshot for typed credentials and diagnostics.
pub fn load_store_with_document(
    config_dir: &Path,
) -> Result<(AuthStore, serde_json::Value), ProviderError> {
    let Some(text) = read_store(config_dir)? else {
        return Ok((AuthStore::default(), serde_json::json!({})));
    };
    let store = parse_store(&text)?;
    let document = serde_json::from_str(&text)
        .map_err(|e| ProviderError::Auth(format!("failed to parse auth.json: {e}")))?;
    Ok((store, document))
}

fn read_store(config_dir: &Path) -> Result<Option<String>, ProviderError> {
    let path = auth_path(config_dir);
    if !path.exists() {
        return Ok(None);
    }
    check_perms_or_fail(&path)?;
    let text = std::fs::read_to_string(&path)
        .map_err(|e| ProviderError::Auth(format!("failed to read auth.json: {e}")))?;
    Ok(Some(text))
}

fn parse_store(text: &str) -> Result<AuthStore, ProviderError> {
    serde_json::from_str(text)
        .map_err(|e| ProviderError::Auth(format!("failed to parse auth.json: {e}")))
}

#[cfg(unix)]
fn check_perms_or_fail(path: &Path) -> Result<(), ProviderError> {
    let meta = std::fs::metadata(path)
        .map_err(|e| ProviderError::Auth(format!("failed to stat auth.json: {e}")))?;
    let mode = meta.permissions().mode() & 0o777;
    if mode & 0o077 != 0 {
        return Err(ProviderError::Auth(format!(
            "auth.json at {} has insecure permissions {:o}; run: chmod 600 {}",
            path.display(),
            mode,
            path.display()
        )));
    }
    Ok(())
}

pub fn resolve_key(
    config_dir: &Path,
    provider_name: &str,
    api_key_env: Option<&str>,
) -> Result<String, ProviderError> {
    let store = load_store(config_dir)?;
    resolve_key_from_store(&store, provider_name, api_key_env)
}

/// The environment variable a provider's key can come from: the one it names, or the usual one of
/// OmniRoute for the provider `omniroute`. Another provider that names none reads none, so that a
/// key never goes to a server it is not for.
fn key_variable<'a>(provider_name: &str, api_key_env: Option<&'a str>) -> Option<&'a str> {
    api_key_env.or_else(|| (provider_name == "omniroute").then_some("OMNIROUTE_API_KEY"))
}

/// Resolve a provider's key from an already loaded store, falling back to its environment
/// variable. A provider with no variable and no stored key needs none (a local server): its key is
/// empty, and requests to it carry no `Authorization` header.
pub fn resolve_key_from_store(
    store: &AuthStore,
    provider_name: &str,
    api_key_env: Option<&str>,
) -> Result<String, ProviderError> {
    if let Some(entry) = store.providers.get(provider_name) {
        return Ok(entry.api_key.clone());
    }
    let Some(variable) = key_variable(provider_name, api_key_env) else {
        return Ok(String::new());
    };
    std::env::var(variable)
        .ok()
        .filter(|key| !key.is_empty())
        .ok_or(ProviderError::MissingApiKey)
}

/// Credential provenance only, following exactly the key resolver's precedence.
pub fn key_source(
    config_dir: &Path,
    provider_name: &str,
    api_key_env: Option<&str>,
) -> Result<&'static str, ProviderError> {
    if load_store(config_dir)?
        .providers
        .contains_key(provider_name)
    {
        return Ok("auth_store");
    }
    if key_variable(provider_name, api_key_env)
        .is_some_and(|variable| std::env::var(variable).is_ok_and(|v| !v.is_empty()))
    {
        return Ok("environment");
    }
    Ok("missing")
}

pub fn remove_key(config_dir: &Path, provider_name: &str) -> Result<(), ProviderError> {
    let mut store = load_store(config_dir)?;
    if let Some(_entry) = store.providers.remove_entry(provider_name) {
        return save_store(config_dir, store);
    }
    Err(ProviderError::MissingApiKey)
}

pub fn set_key(config_dir: &Path, provider_name: &str, api_key: &str) -> Result<(), ProviderError> {
    std::fs::create_dir_all(config_dir).map_err(io_api)?;
    let mut store = load_store(config_dir)?;
    store.providers.insert(
        provider_name.to_string(),
        AuthEntry {
            api_key: api_key.to_string(),
        },
    );
    save_store(config_dir, store)
}

/// Helper function to save a Store to disk.
/// Used for saving the store after adding a key or removing one
pub fn save_store(config_dir: &Path, store: AuthStore) -> Result<(), ProviderError> {
    let path = auth_path(config_dir);
    if path.exists() {
        check_perms_or_fail(&path)?;
    }

    let serialized = serde_json::to_string_pretty(&store)
        .map_err(|e| ProviderError::Auth(format!("failed to serialize auth.json: {e}")))?;
    write_private(config_dir, &path, &serialized)
}

#[cfg(windows)]
fn write_private(config_dir: &Path, path: &Path, serialized: &str) -> Result<(), ProviderError> {
    let mut tmp = tempfile::NamedTempFile::new_in(config_dir).map_err(io_api)?;
    windows::protect(tmp.path())?;
    tmp.write_all(serialized.as_bytes()).map_err(io_api)?;
    tmp.as_file().sync_all().map_err(io_api)?;
    tmp.persist(path).map_err(|e| io_api(e.error))?;
    Ok(())
}

#[cfg(unix)]
fn write_private(config_dir: &Path, _path: &Path, serialized: &str) -> Result<(), ProviderError> {
    let path = auth_path(config_dir);
    let tmp = path.with_extension("json.tmp");
    {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(io_api)?;
        f.write_all(serialized.as_bytes()).map_err(io_api)?;
        f.sync_all().map_err(io_api)?;
    }
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600)).map_err(io_api)?;
    std::fs::rename(&tmp, &path).map_err(io_api)?;
    Ok(())
}

pub fn list_providers(config_dir: &Path) -> Result<Vec<String>, ProviderError> {
    let store = load_store(config_dir)?;
    Ok(store.providers.keys().cloned().collect())
}

fn io_api(e: std::io::Error) -> ProviderError {
    ProviderError::Auth(format!("auth.json I/O error: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_key_writes_0600_atomically() {
        let tmp = tempfile::tempdir().unwrap();
        set_key(tmp.path(), "omniroute", "secret-abc").unwrap();
        let path = auth_path(tmp.path());
        #[cfg(unix)]
        {
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "auth.json must be created 0600");
        }
        check_perms_or_fail(&path).unwrap();
        let key = resolve_key(tmp.path(), "omniroute", None).unwrap();
        assert_eq!(key, "secret-abc");
        set_key(tmp.path(), "other", "second-key").unwrap();
        assert_eq!(resolve_key(tmp.path(), "omniroute", None).unwrap(), key);

        let corrupt = "{\"omniroute\":{\"api_key\":\"secret-abc\"},";
        std::fs::write(&path, corrupt).unwrap();
        assert!(matches!(
            set_key(tmp.path(), "other", "replacement"),
            Err(ProviderError::Auth(_))
        ));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), corrupt);
        assert!(!path.with_extension("json.tmp").exists());
    }

    #[test]
    fn file_key_wins_over_env() {
        let tmp = tempfile::tempdir().unwrap();
        set_key(tmp.path(), "omniroute", "from-file").unwrap();
        // SAFETY: not guaranteed: other unit tests run on other threads and may read the
        // environment meanwhile. No other test uses WITHNAV_TEST_KEY; the risk is accepted in a test.
        unsafe { std::env::set_var("WITHNAV_TEST_KEY", "from-env") };
        let key = resolve_key(tmp.path(), "omniroute", Some("WITHNAV_TEST_KEY")).unwrap();
        assert_eq!(key, "from-file");
        // SAFETY: as above.
        unsafe { std::env::remove_var("WITHNAV_TEST_KEY") };
    }

    #[test]
    fn env_fallback_when_no_file_entry() {
        let tmp = tempfile::tempdir().unwrap();
        // SAFETY: not guaranteed: other unit tests run on other threads and may read the
        // environment meanwhile. No other test uses WITHNAV_TEST_KEY2; the risk is accepted in a test.
        unsafe { std::env::set_var("WITHNAV_TEST_KEY2", "env-only") };
        let key = resolve_key(tmp.path(), "someprovider", Some("WITHNAV_TEST_KEY2")).unwrap();
        assert_eq!(key, "env-only");
        // SAFETY: as above.
        unsafe { std::env::remove_var("WITHNAV_TEST_KEY2") };
    }

    #[test]
    fn remove_key_test() {
        let tmp = tempfile::tempdir().unwrap();
        set_key(tmp.path(), "withnav-test-remove", "super-secret-value").unwrap();
        assert!(remove_key(tmp.path(), "withnav-test-remove").is_ok());
        assert!(matches!(
            resolve_key(
                tmp.path(),
                "withnav-test-remove",
                Some("WITHNAV_TEST_REMOVED_KEY")
            ),
            Err(ProviderError::MissingApiKey)
        ));
    }

    #[test]
    fn missing_everywhere_returns_missing_api_key() {
        let tmp = tempfile::tempdir().unwrap();
        let e = resolve_key(
            tmp.path(),
            "omniroute",
            Some("WITHNAV_DEFINITELY_UNSET_XYZ"),
        )
        .unwrap_err();
        assert!(matches!(e, ProviderError::MissingApiKey));
    }

    // Given a provider that names no key variable, while the variable of another one is set
    // When its key is resolved without one stored
    // Then it is empty: the key of OmniRoute goes to the provider `omniroute` alone
    #[test]
    fn a_provider_that_names_no_key_needs_none() {
        let tmp = tempfile::tempdir().unwrap();
        // SAFETY: not guaranteed: other unit tests run on other threads and may read the
        // environment meanwhile. No other test reads OMNIROUTE_API_KEY; the risk is accepted in a test.
        unsafe { std::env::set_var("OMNIROUTE_API_KEY", "of-omniroute") };
        let local = resolve_key(tmp.path(), "local", None).unwrap();
        let source = key_source(tmp.path(), "local", None).unwrap();
        let omniroute = resolve_key(tmp.path(), "omniroute", None).unwrap();
        // SAFETY: as above.
        unsafe { std::env::remove_var("OMNIROUTE_API_KEY") };
        assert_eq!((local.as_str(), source), ("", "missing"));
        assert_eq!(omniroute, "of-omniroute");
        assert!(matches!(
            resolve_key(tmp.path(), "omniroute", None),
            Err(ProviderError::MissingApiKey)
        ));
        set_key(tmp.path(), "local", "chosen").unwrap();
        assert_eq!(resolve_key(tmp.path(), "local", None).unwrap(), "chosen");
    }

    #[test]
    #[cfg(unix)]
    fn loose_perms_fail_closed() {
        let tmp = tempfile::tempdir().unwrap();
        let path = auth_path(tmp.path());
        std::fs::write(&path, "{\"omniroute\":{\"api_key\":\"x\"}}").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let e = load_store(tmp.path()).unwrap_err();
        let s = e.to_string();
        assert!(s.contains("insecure permissions"), "got: {s}");
        assert!(matches!(
            set_key(tmp.path(), "other", "new-key"),
            Err(ProviderError::Auth(_))
        ));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "{\"omniroute\":{\"api_key\":\"x\"}}"
        );
    }

    #[test]
    fn list_returns_provider_names_only() {
        let tmp = tempfile::tempdir().unwrap();
        set_key(tmp.path(), "omniroute", "super-secret-value").unwrap();
        let names = list_providers(tmp.path()).unwrap();
        assert_eq!(names, vec!["omniroute".to_string()]);
        assert!(!names.iter().any(|n| n.contains("super-secret-value")));
    }
}
