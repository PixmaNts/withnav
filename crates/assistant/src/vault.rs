//! The encrypted vault of the owner's named secrets, `<config>/secrets.vault`.
//!
//! Every value is sealed with ChaCha20-Poly1305 (ring) under one random 32-byte key, with a
//! fresh random 96-bit nonce per encryption and associated data that binds the secret's name
//! (length-prefixed) and the key id, so a ciphertext cannot be moved to another name. A
//! key-check value (a fixed known plaintext sealed with the key) tells a missing key from a
//! wrong one. The key is delivered by `$CREDENTIALS_DIRECTORY/vault-key` (a systemd
//! credential), else the file `$BOSCO_VAULT_KEY_FILE` names, else the user's
//! `~/.config/bosco/vault.key`; it must be a regular 32-byte file in an owner-only
//! mode (0400 or 0600: systemd credentials are 0400), owned by the user and outside the
//! assistant home backups copy. A key file that cannot be read, has other permissions or lives
//! in the home is refused, naming the path and never the bytes.
//!
//! A missing or wrong key does not stop the host: [`status`] and [`startup`] report
//! `locked:key_missing` / `locked:key_wrong`, reads and writes of values refuse until it
//! unlocks, and names and set times stay readable (they are not secret). The old plaintext
//! `secrets.json` is migrated at start or by `bosco vault init`: every value is sealed
//! into the vault, the vault is re-read and every value decrypted and compared, and only then
//! is the plaintext file deleted. Any failure keeps the plaintext file and is reported.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};

use ring::aead::{Aad, CHACHA20_POLY1305, LessSafeKey, Nonce, UnboundKey};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

use crate::dirs::{APP_NAME, AssistantDirs};

/// The vault file name, in the assistant's configuration directory.
pub const FILE: &str = "secrets.vault";
/// The plaintext file migrated into the vault, then removed.
pub const LEGACY_FILE: &str = "secrets.json";
/// The environment variable naming a key file, after the service credential directory.
pub const KEY_FILE_ENV: &str = "BOSCO_VAULT_KEY_FILE";
/// systemd sets this to the directory holding its credentials.
pub const CREDENTIALS_ENV: &str = crate::credentials::CREDENTIALS_ENV;
/// The credential name looked up inside [`CREDENTIALS_ENV`].
pub const CREDENTIAL_NAME: &str = crate::credentials::VAULT_KEY_CREDENTIAL;
/// The key's file in the user's default folder.
pub(crate) const DEFAULT_KEY_FILE: &str = "vault.key";
/// The key's length in bytes.
pub const KEY_BYTES: usize = 32;

const VERSION: u32 = 1;
const NONCE_LEN: usize = 12;
const KEY_ID_LEN: usize = 16;
const CHECK_PLAINTEXT: &[u8] = b"withnav-assistant secrets vault key check v1";
const CHECK_DOMAIN: &[u8] = b"withnav.assistant.vault.key-check.v1";

/// Serialises every read-modify-write of the vault.
static STORE_LOCK: Mutex<()> = Mutex::new(());

/// Explicit key files by configuration directory (tests and embedders); absent means the
/// service's key delivery applies.
static KEY_OVERRIDES: OnceLock<Mutex<BTreeMap<PathBuf, PathBuf>>> = OnceLock::new();

/// The vault's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VaultState {
    /// The key is available and matches the vault (or there is no vault yet).
    Unlocked,
    /// No key was found.
    LockedKeyMissing,
    /// A key was found, but it does not decrypt this vault's key-check value.
    LockedKeyWrong,
}

impl VaultState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unlocked => "unlocked",
            Self::LockedKeyMissing => "locked:key_missing",
            Self::LockedKeyWrong => "locked:key_wrong",
        }
    }

    pub fn is_locked(self) -> bool {
        !matches!(self, Self::Unlocked)
    }

    pub(crate) fn reason(self) -> &'static str {
        match self {
            Self::Unlocked => "unlocked",
            Self::LockedKeyMissing => "key missing",
            Self::LockedKeyWrong => "key wrong",
        }
    }
}

impl std::fmt::Display for VaultState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Where the key was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeySource {
    /// `$CREDENTIALS_DIRECTORY/vault-key` (a systemd credential).
    Credential,
    /// The file named by `BOSCO_VAULT_KEY_FILE`.
    File,
    /// The user's default `~/.config/bosco/vault.key`.
    Default,
}

impl KeySource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Credential => "credential",
            Self::File => "file",
            Self::Default => "default",
        }
    }
}

impl std::fmt::Display for KeySource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The vault's state and where its key is looked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultStatus {
    pub state: VaultState,
    pub key_path: Option<PathBuf>,
    pub key_source: Option<KeySource>,
    /// A plaintext `secrets.json` is still present (migration pending or failed).
    pub legacy_present: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum VaultError {
    #[error(
        "the vault key file {path} has insecure permissions {mode:o}; it must be readable by its owner alone (0400 or 0600)"
    )]
    KeyPermissions { path: PathBuf, mode: u32 },
    #[error("the vault key file {path} is not owned by this user")]
    KeyOwner { path: PathBuf },
    #[error("the vault key file {path} is not a regular file holding 32 bytes")]
    KeyShape { path: PathBuf },
    #[error("the vault key file {path} must be outside the home that backups copy")]
    KeyInHome { path: PathBuf },
    #[error("cannot read the vault key file {path}: {source}")]
    KeyUnreadable {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("the vault key file {path} already exists; refusing to overwrite")]
    KeyExists { path: PathBuf },
    #[error(
        "a secrets vault already exists at {path}; provide its key instead of creating a new one"
    )]
    VaultExists { path: PathBuf },
    #[error("the vault key is supplied by {path}; vault init does not create one")]
    KeyFromCredential { path: PathBuf },
    #[error("cannot create the vault key directory {path}: {source}")]
    KeyDir {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("cannot write the vault key file {path}: {source}")]
    KeyWrite {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{0}")]
    Store(String),
}

/// What `startup` found and did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Startup {
    pub status: VaultStatus,
    /// How many legacy secrets were migrated into the vault.
    pub migrated: usize,
}

/// What `init` created.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InitReport {
    pub status: VaultStatus,
    pub key_path: PathBuf,
    pub key_source: KeySource,
    pub migrated: usize,
}

/// The vault file path under `config_dir`.
pub fn path(config_dir: &Path) -> PathBuf {
    config_dir.join(FILE)
}

fn legacy_path(config_dir: &Path) -> PathBuf {
    config_dir.join(LEGACY_FILE)
}

/// The key file path the service would use, if any; for `backup` to keep it out of a copy.
pub fn key_file_path(config_dir: &Path) -> Option<PathBuf> {
    key_location(config_dir).map(|location| location.path)
}

/// Registers (or clears) an explicit key file for one configuration directory, overriding
/// the environment lookup. Intended for tests and embedders; production resolves the service
/// credential, `BOSCO_VAULT_KEY_FILE` and the user's default path.
#[doc(hidden)]
pub fn set_key_file_for(config_dir: &Path, key_file: Option<&Path>) {
    let key = absolute(config_dir);
    let mut map = overrides().lock().unwrap_or_else(|e| e.into_inner());
    match key_file {
        Some(path) => {
            map.insert(key, absolute(path));
        }
        None => {
            map.remove(&key);
        }
    }
}

fn overrides() -> &'static Mutex<BTreeMap<PathBuf, PathBuf>> {
    KEY_OVERRIDES.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

#[derive(Debug, Clone)]
struct Location {
    path: PathBuf,
    source: KeySource,
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn key_location(config_dir: &Path) -> Option<Location> {
    let key = absolute(config_dir);
    if let Some(path) = overrides()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
        .cloned()
    {
        return Some(Location {
            path,
            source: KeySource::File,
        });
    }
    if let Some(dir) = env_path(CREDENTIALS_ENV) {
        let path = dir.join(CREDENTIAL_NAME);
        if std::fs::symlink_metadata(&path).is_ok() {
            return Some(Location {
                path,
                source: KeySource::Credential,
            });
        }
    }
    if let Some(path) = env_path(KEY_FILE_ENV) {
        return Some(Location {
            path,
            source: KeySource::File,
        });
    }
    directories::ProjectDirs::from("", "", APP_NAME).map(|dirs| Location {
        path: dirs.config_dir().join(DEFAULT_KEY_FILE),
        source: KeySource::Default,
    })
}

fn lock() -> MutexGuard<'static, ()> {
    STORE_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn length_prefixed(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + bytes.len());
    out.extend_from_slice(&(u32::try_from(bytes.len()).unwrap_or(u32::MAX)).to_be_bytes());
    out.extend_from_slice(bytes);
    out
}

fn secret_aad(name: &str, key_id: &[u8; KEY_ID_LEN]) -> Vec<u8> {
    let mut aad = length_prefixed(name.as_bytes());
    aad.extend_from_slice(key_id);
    aad
}

fn check_aad(key_id: &[u8; KEY_ID_LEN]) -> Vec<u8> {
    let mut aad = length_prefixed(CHECK_DOMAIN);
    aad.extend_from_slice(key_id);
    aad
}

struct VaultKey {
    bytes: Zeroizing<[u8; KEY_BYTES]>,
}

impl VaultKey {
    fn new(bytes: [u8; KEY_BYTES]) -> Self {
        Self {
            bytes: Zeroizing::new(bytes),
        }
    }

    fn key_id(&self) -> [u8; KEY_ID_LEN] {
        let digest = Sha256::digest(self.bytes.as_slice());
        let mut id = [0_u8; KEY_ID_LEN];
        id.copy_from_slice(&digest[..KEY_ID_LEN]);
        id
    }

    fn aead(&self) -> Result<LessSafeKey, VaultError> {
        let unbound = UnboundKey::new(&CHACHA20_POLY1305, self.bytes.as_slice())
            .map_err(|_| VaultError::Store("cannot initialize the vault cipher".into()))?;
        Ok(LessSafeKey::new(unbound))
    }

    fn seal(&self, aad: &[u8], plaintext: &[u8]) -> Result<Sealed, VaultError> {
        let aead = self.aead()?;
        let mut nonce = [0_u8; NONCE_LEN];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| VaultError::Store("cannot draw a random vault nonce".into()))?;
        let mut in_out = plaintext.to_vec();
        aead.seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(aad),
            &mut in_out,
        )
        .map_err(|_| VaultError::Store("cannot encrypt a vault entry".into()))?;
        Ok(Sealed {
            nonce: hex::encode(nonce),
            ciphertext: hex::encode(&in_out),
        })
    }

    fn open(&self, aad: &[u8], sealed: &Sealed) -> Result<Vec<u8>, VaultError> {
        let aead = self.aead()?;
        let nonce_bytes = hex::decode(&sealed.nonce).map_err(|_| decryption_refused())?;
        let nonce: [u8; NONCE_LEN] = nonce_bytes.try_into().map_err(|_| decryption_refused())?;
        let mut in_out = hex::decode(&sealed.ciphertext).map_err(|_| decryption_refused())?;
        let plaintext = aead
            .open_in_place(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(aad),
                &mut in_out,
            )
            .map_err(|_| decryption_refused())?;
        Ok(plaintext.to_vec())
    }
}

fn decryption_refused() -> VaultError {
    VaultError::Store(
        "the vault entry could not be decrypted with this key; its ciphertext or name is wrong"
            .into(),
    )
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    left.len() == right.len() && bool::from(left.ct_eq(right))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct VaultBody {
    version: u32,
    key_id: String,
    check: Sealed,
    #[serde(default)]
    secrets: BTreeMap<String, SealedSecret>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Sealed {
    nonce: String,
    ciphertext: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SealedSecret {
    nonce: String,
    ciphertext: String,
    set_at: String,
}

struct Vault {
    path: PathBuf,
    key: VaultKey,
    key_id: [u8; KEY_ID_LEN],
    body: VaultBody,
}

impl Vault {
    fn new(path: PathBuf, key: VaultKey) -> Result<Self, VaultError> {
        let key_id = key.key_id();
        let check = key.seal(&check_aad(&key_id), CHECK_PLAINTEXT)?;
        Ok(Self {
            path,
            key,
            key_id,
            body: VaultBody {
                version: VERSION,
                key_id: hex::encode(key_id),
                check,
                secrets: BTreeMap::new(),
            },
        })
    }

    fn decrypt(&self, name: &str) -> Result<Option<String>, VaultError> {
        let Some(sealed) = self.body.secrets.get(name) else {
            return Ok(None);
        };
        let aad = secret_aad(name, &self.key_id);
        let plaintext = self
            .key
            .open(&aad, &Sealed {
                nonce: sealed.nonce.clone(),
                ciphertext: sealed.ciphertext.clone(),
            })
            .map_err(|_| {
                VaultError::Store(format!(
                    "the secret {name} cannot be decrypted: its ciphertext or name does not match this vault"
                ))
            })?;
        String::from_utf8(plaintext)
            .map(Some)
            .map_err(|_| VaultError::Store(format!("the secret {name} is not valid UTF-8")))
    }

    fn insert(&mut self, name: &str, value: &str, set_at: String) -> Result<(), VaultError> {
        let aad = secret_aad(name, &self.key_id);
        let sealed = self.key.seal(&aad, value.as_bytes())?;
        self.body.secrets.insert(
            name.to_owned(),
            SealedSecret {
                nonce: sealed.nonce,
                ciphertext: sealed.ciphertext,
                set_at,
            },
        );
        Ok(())
    }

    fn remove(&mut self, name: &str) -> bool {
        self.body.secrets.remove(name).is_some()
    }

    fn save(&self) -> Result<(), VaultError> {
        let bytes = serde_json::to_vec_pretty(&self.body).map_err(|error| {
            VaultError::Store(format!("cannot encode {}: {error}", self.path.display()))
        })?;
        if let Some(parent) = self.path.parent() {
            crate::dirs::create_private(parent).map_err(|error| {
                VaultError::Store(format!("cannot create {}: {error}", parent.display()))
            })?;
        }
        crate::persona_editor::write_atomically(&self.path, &bytes).map_err(|error| {
            VaultError::Store(format!("cannot write {}: {error}", self.path.display()))
        })
    }
}

enum Opened {
    Unlocked(Vault),
    Locked(VaultState),
}

fn load_key(path: &Path, config_dir: &Path) -> Result<Option<[u8; KEY_BYTES]>, VaultError> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(VaultError::KeyUnreadable {
                path: path.to_path_buf(),
                source,
            });
        }
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(VaultError::KeyShape {
            path: path.to_path_buf(),
        });
    }
    if key_in_home(path, config_dir) {
        return Err(VaultError::KeyInHome {
            path: path.to_path_buf(),
        });
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let mode = metadata.permissions().mode() & 0o777;
        // Owner-only, not exactly 0600: a systemd credential is delivered 0400.
        if mode & 0o077 != 0 {
            return Err(VaultError::KeyPermissions {
                path: path.to_path_buf(),
                mode,
            });
        }
        if let Some(uid) = current_uid()
            && metadata.uid() != uid
        {
            return Err(VaultError::KeyOwner {
                path: path.to_path_buf(),
            });
        }
    }
    let bytes = std::fs::read(path).map_err(|source| VaultError::KeyUnreadable {
        path: path.to_path_buf(),
        source,
    })?;
    if bytes.len() != KEY_BYTES {
        return Err(VaultError::KeyShape {
            path: path.to_path_buf(),
        });
    }
    let mut key = [0_u8; KEY_BYTES];
    key.copy_from_slice(&bytes);
    Ok(Some(key))
}

#[cfg(target_os = "linux")]
pub(crate) fn current_uid() -> Option<u32> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata("/proc/self")
        .ok()
        .map(|metadata| metadata.uid())
}

#[cfg(all(unix, not(target_os = "linux")))]
pub(crate) fn current_uid() -> Option<u32> {
    None
}

fn key_in_home(path: &Path, config_dir: &Path) -> bool {
    let key = absolute(path);
    let key_resolved = resolved(&key);
    for root in protected_roots(config_dir) {
        let root = absolute(&root);
        let root_resolved = resolved(&root);
        let key_inside_root = key.starts_with(&root)
            || key_resolved.as_ref().is_some_and(|k| k.starts_with(&root))
            || root_resolved.as_ref().is_some_and(|r| {
                key.starts_with(r) || key_resolved.as_ref().is_some_and(|k| k.starts_with(r))
            });
        if key_inside_root {
            return true;
        }
    }
    false
}

fn protected_roots(config_dir: &Path) -> Vec<PathBuf> {
    let mut roots = vec![config_dir.to_path_buf()];
    let user = AssistantDirs::user().ok();
    if config_dir.file_name().is_some_and(|name| name == "config")
        && user
            .as_ref()
            .is_none_or(|user| user.config_dir != config_dir)
    {
        roots.extend(config_dir.parent().map(Path::to_path_buf));
    } else if let Some(user) = user {
        roots.extend([user.config_dir, user.data_dir, user.persona_roots]);
    }
    roots
}

/// `path` with its longest existing ancestor canonicalized and the missing components appended;
/// lexical `..` is resolved without consulting the file system.
fn resolved(path: &Path) -> Option<PathBuf> {
    let absolute = absolute(path);
    let mut existing = absolute.as_path();
    let mut missing = Vec::new();
    loop {
        match std::fs::symlink_metadata(existing) {
            Ok(_) => break,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let parent = existing.parent()?;
                let name = existing.file_name()?;
                missing.push(name.to_os_string());
                existing = parent;
            }
            Err(_) => return None,
        }
    }
    let mut resolved = std::fs::canonicalize(existing).ok()?;
    resolved.extend(missing.into_iter().rev());
    Some(resolved)
}

fn load_body(file: &Path) -> Result<Option<VaultBody>, VaultError> {
    let metadata = match std::fs::symlink_metadata(file) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(VaultError::Store(format!(
                "cannot read {}: {error}",
                file.display()
            )));
        }
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(VaultError::Store(format!(
            "{} is not a regular file",
            file.display()
        )));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = metadata.permissions().mode() & 0o777;
        if mode & 0o077 != 0 {
            return Err(VaultError::Store(format!(
                "{} has insecure permissions {mode:o}; run: chmod 600 {}",
                file.display(),
                file.display()
            )));
        }
    }
    let bytes = std::fs::read(file)
        .map_err(|error| VaultError::Store(format!("cannot read {}: {error}", file.display())))?;
    let body: VaultBody = serde_json::from_slice(&bytes).map_err(|error| {
        let category = match error.classify() {
            serde_json::error::Category::Io => "io",
            serde_json::error::Category::Syntax => "syntax",
            serde_json::error::Category::Data => "data",
            serde_json::error::Category::Eof => "eof",
        };
        VaultError::Store(format!(
            "{} is not a valid secret vault: {category} at line {}, column {}",
            file.display(),
            error.line(),
            error.column()
        ))
    })?;
    if body.version != VERSION {
        return Err(VaultError::Store(format!(
            "{} has unsupported secret vault version {}",
            file.display(),
            body.version
        )));
    }
    Ok(Some(body))
}

fn open_vault(config_dir: &Path) -> Result<Opened, VaultError> {
    let Some(location) = key_location(config_dir) else {
        return Ok(Opened::Locked(VaultState::LockedKeyMissing));
    };
    let Some(key_bytes) = load_key(&location.path, config_dir)? else {
        return Ok(Opened::Locked(VaultState::LockedKeyMissing));
    };
    let key = VaultKey::new(key_bytes);
    let key_id = key.key_id();
    let file = path(config_dir);
    let Some(body) = load_body(&file)? else {
        return Ok(Opened::Unlocked(Vault::new(file, key)?));
    };
    let stored_id = hex::decode(&body.key_id)
        .ok()
        .filter(|bytes| bytes.as_slice() == key_id.as_slice());
    if stored_id.is_none() {
        return Ok(Opened::Locked(VaultState::LockedKeyWrong));
    }
    let check = match key.open(&check_aad(&key_id), &body.check) {
        Ok(plaintext) => plaintext,
        Err(_) => return Ok(Opened::Locked(VaultState::LockedKeyWrong)),
    };
    if !constant_time_eq(&check, CHECK_PLAINTEXT) {
        return Ok(Opened::Locked(VaultState::LockedKeyWrong));
    }
    Ok(Opened::Unlocked(Vault {
        path: file,
        key,
        key_id,
        body,
    }))
}

fn legacy_present(config_dir: &Path) -> bool {
    std::fs::symlink_metadata(legacy_path(config_dir)).is_ok()
}

/// The vault's state, without creating or changing anything.
pub fn status(config_dir: &Path) -> Result<VaultStatus, VaultError> {
    let location = key_location(config_dir);
    let state = match open_vault(config_dir)? {
        Opened::Unlocked(_) => VaultState::Unlocked,
        Opened::Locked(state) => state,
    };
    Ok(VaultStatus {
        state,
        key_path: location.as_ref().map(|location| location.path.clone()),
        key_source: location.map(|location| location.source),
        legacy_present: legacy_present(config_dir),
    })
}

#[derive(Debug, Clone)]
struct LegacySecret {
    value: String,
    set_at: String,
}

#[derive(Deserialize)]
struct LegacyBody {
    version: u32,
    secrets: BTreeMap<String, LegacySecretEntry>,
}

#[derive(Deserialize)]
struct LegacySecretEntry {
    value: String,
    set_at: String,
}

/// Loads the old plaintext store, enforcing its private permissions and shape (error text names
/// the file and where parsing stopped, never a value).
fn load_legacy(config_dir: &Path) -> Result<BTreeMap<String, LegacySecret>, VaultError> {
    let file = legacy_path(config_dir);
    let metadata = match std::fs::symlink_metadata(&file) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(error) => {
            return Err(VaultError::Store(format!(
                "cannot read {}: {error}",
                file.display()
            )));
        }
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(VaultError::Store(format!(
            "{} is not a regular file",
            file.display()
        )));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = metadata.permissions().mode() & 0o777;
        if mode & 0o077 != 0 {
            return Err(VaultError::Store(format!(
                "{} has insecure permissions {mode:o}; run: chmod 600 {}",
                file.display(),
                file.display()
            )));
        }
    }
    let bytes = std::fs::read(&file)
        .map_err(|error| VaultError::Store(format!("cannot read {}: {error}", file.display())))?;
    let body: LegacyBody = serde_json::from_slice(&bytes).map_err(|error| {
        let category = match error.classify() {
            serde_json::error::Category::Io => "io",
            serde_json::error::Category::Syntax => "syntax",
            serde_json::error::Category::Data => "data",
            serde_json::error::Category::Eof => "eof",
        };
        VaultError::Store(format!(
            "{} is not a valid secret store: {category} at line {}, column {}",
            file.display(),
            error.line(),
            error.column()
        ))
    })?;
    if body.version != VERSION {
        return Err(VaultError::Store(format!(
            "{} has unsupported secret store version {}",
            file.display(),
            body.version
        )));
    }
    Ok(body
        .secrets
        .into_iter()
        .map(|(name, entry)| {
            (
                name,
                LegacySecret {
                    value: entry.value,
                    set_at: entry.set_at,
                },
            )
        })
        .collect())
}

/// Seals `entries` (when any) into the vault, writes it atomically, re-reads it with the key
/// and decrypt-compares every value; with entries, deletes the legacy file last.
fn seal_save_and_verify(
    config_dir: &Path,
    entries: Option<&BTreeMap<String, LegacySecret>>,
) -> Result<usize, VaultError> {
    let mut vault = match open_vault(config_dir)? {
        Opened::Unlocked(vault) => vault,
        Opened::Locked(state) => {
            return Err(VaultError::Store(format!(
                "the secrets vault is locked ({state}); cannot migrate {LEGACY_FILE}"
            )));
        }
    };
    let mut count = 0;
    if let Some(entries) = entries {
        for (name, entry) in entries {
            vault.insert(name, &entry.value, entry.set_at.clone())?;
            count += 1;
        }
    }
    vault.save()?;
    let reopened = match open_vault(config_dir)? {
        Opened::Unlocked(vault) => vault,
        Opened::Locked(state) => {
            return Err(VaultError::Store(format!(
                "the written vault did not unlock with its key ({state})"
            )));
        }
    };
    if let Some(entries) = entries {
        for (name, entry) in entries {
            let Some(decrypted) = reopened.decrypt(name)? else {
                return Err(VaultError::Store(format!(
                    "the migrated secret {name} is missing from the vault"
                )));
            };
            if !constant_time_eq(decrypted.as_bytes(), entry.value.as_bytes()) {
                return Err(VaultError::Store(format!(
                    "the migrated secret {name} did not match its plaintext"
                )));
            }
        }
        let file = legacy_path(config_dir);
        std::fs::remove_file(&file).map_err(|error| {
            VaultError::Store(format!(
                "cannot delete {} after migration: {error}",
                file.display()
            ))
        })?;
    }
    Ok(count)
}

fn migrate_locked(config_dir: &Path) -> Result<usize, VaultError> {
    let entries = load_legacy(config_dir)?;
    seal_save_and_verify(config_dir, Some(&entries))
}

/// Validates the key configuration and migrates `secrets.json` when a key is available.
pub fn startup(config_dir: &Path) -> Result<Startup, VaultError> {
    let _guard = lock();
    let legacy = legacy_present(config_dir);
    match open_vault(config_dir)? {
        Opened::Locked(_) => {
            let status = status(config_dir)?;
            Ok(Startup {
                status,
                migrated: 0,
            })
        }
        Opened::Unlocked(_) if !legacy => {
            let status = status(config_dir)?;
            Ok(Startup {
                status,
                migrated: 0,
            })
        }
        Opened::Unlocked(_) => {
            let migrated = migrate_locked(config_dir)?;
            let status = status(config_dir)?;
            Ok(Startup { status, migrated })
        }
    }
}

fn init_target(config_dir: &Path) -> Result<(PathBuf, KeySource), VaultError> {
    let key = absolute(config_dir);
    if let Some(path) = overrides()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
        .cloned()
    {
        return Ok((path, KeySource::File));
    }
    if let Some(path) = env_path(KEY_FILE_ENV) {
        return Ok((path, KeySource::File));
    }
    let dirs = directories::ProjectDirs::from("", "", APP_NAME).ok_or_else(|| {
        VaultError::Store(
            "cannot resolve the user's configuration directory; set BOSCO_VAULT_KEY_FILE".into(),
        )
    })?;
    Ok((dirs.config_dir().join(DEFAULT_KEY_FILE), KeySource::Default))
}

fn write_key_file(path: &Path, bytes: &[u8; KEY_BYTES]) -> Result<(), VaultError> {
    use std::io::Write;
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        crate::dirs::create_private(parent).map_err(|error| VaultError::KeyDir {
            path: parent.to_path_buf(),
            source: std::io::Error::other(error.to_string()),
        })?;
        crate::backup::set_dir_mode(parent, 0o700).map_err(|error| VaultError::KeyDir {
            path: parent.to_path_buf(),
            source: std::io::Error::other(error.to_string()),
        })?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(VaultError::KeyExists {
                path: path.to_path_buf(),
            });
        }
        Err(source) => {
            return Err(VaultError::KeyWrite {
                path: path.to_path_buf(),
                source,
            });
        }
    };
    file.write_all(bytes)
        .map_err(|source| VaultError::KeyWrite {
            path: path.to_path_buf(),
            source,
        })?;
    file.sync_all().map_err(|source| VaultError::KeyWrite {
        path: path.to_path_buf(),
        source,
    })?;
    crate::backup::set_file_mode(path, 0o600).map_err(|error| VaultError::KeyWrite {
        path: path.to_path_buf(),
        source: std::io::Error::other(error.to_string()),
    })?;
    Ok(())
}

/// `bosco vault init`: creates a key file (never overwriting) and an empty vault, or
/// migrates `secrets.json` into it.
pub fn init(config_dir: &Path) -> Result<InitReport, VaultError> {
    let _guard = lock();
    if let Some(dir) = env_path(CREDENTIALS_ENV) {
        let credential = dir.join(CREDENTIAL_NAME);
        if std::fs::symlink_metadata(&credential).is_ok() {
            return Err(VaultError::KeyFromCredential { path: credential });
        }
    }
    let (target, source) = init_target(config_dir)?;
    if key_in_home(&target, config_dir) {
        return Err(VaultError::KeyInHome { path: target });
    }
    let vault_file = path(config_dir);
    let key_exists = std::fs::symlink_metadata(&target).is_ok();
    if key_exists && std::fs::symlink_metadata(&vault_file).is_ok() {
        return Err(VaultError::KeyExists { path: target });
    }
    if std::fs::symlink_metadata(&vault_file).is_ok() {
        return Err(VaultError::VaultExists { path: vault_file });
    }
    let legacy_entries = if legacy_present(config_dir) {
        Some(load_legacy(config_dir)?)
    } else {
        None
    };
    if key_exists {
        // A key without a vault is what an interrupted first init leaves behind (for example the
        // config folder was not writable): the plaintext store is still there, so finishing the
        // migration with that same key is the documented retry. A new key is never drawn over an
        // existing file, and the existing one must pass the usual key-file checks.
        if load_key(&target, config_dir)?.is_none() {
            return Err(VaultError::KeyExists { path: target });
        }
    } else {
        let mut key_bytes = zeroize::Zeroizing::new([0_u8; KEY_BYTES]);
        SystemRandom::new()
            .fill(key_bytes.as_mut())
            .map_err(|_| VaultError::Store("cannot draw the vault key".into()))?;
        write_key_file(&target, &key_bytes)?;
    }
    let migrated = seal_save_and_verify(config_dir, legacy_entries.as_ref())?;
    let status = status(config_dir)?;
    Ok(InitReport {
        status,
        key_path: target,
        key_source: source,
        migrated,
    })
}

pub(crate) fn read_secret(
    config_dir: &Path,
    name: &str,
) -> Result<Result<Option<String>, VaultState>, VaultError> {
    Ok(match open_vault(config_dir)? {
        Opened::Locked(state) => Err(state),
        Opened::Unlocked(vault) => Ok(vault.decrypt(name)?),
    })
}

pub(crate) fn read_values(
    config_dir: &Path,
) -> Result<Result<BTreeMap<String, String>, VaultState>, VaultError> {
    Ok(match open_vault(config_dir)? {
        Opened::Locked(state) => Err(state),
        Opened::Unlocked(vault) => {
            let mut values = BTreeMap::new();
            for name in vault.body.secrets.keys() {
                if let Some(value) = vault.decrypt(name)? {
                    values.insert(name.clone(), value);
                }
            }
            Ok(values)
        }
    })
}

pub(crate) fn write_secret(
    config_dir: &Path,
    name: &str,
    value: &str,
    set_at: &str,
) -> Result<Result<(), VaultState>, VaultError> {
    let _guard = lock();
    let mut vault = match open_vault(config_dir)? {
        Opened::Locked(state) => return Ok(Err(state)),
        Opened::Unlocked(vault) => vault,
    };
    vault.insert(name, value, set_at.to_owned())?;
    vault.save()?;
    Ok(Ok(()))
}

/// Stores `value` under `name` only when no secret has it: `false`, with nothing written, when
/// one does. The check and the write are one.
pub(crate) fn create_secret(
    config_dir: &Path,
    name: &str,
    value: &str,
    set_at: &str,
) -> Result<Result<bool, VaultState>, VaultError> {
    let _guard = lock();
    if list_names(config_dir)?.iter().any(|(held, _)| held == name) {
        return Ok(Ok(false));
    }
    let mut vault = match open_vault(config_dir)? {
        Opened::Locked(state) => return Ok(Err(state)),
        Opened::Unlocked(vault) => vault,
    };
    vault.insert(name, value, set_at.to_owned())?;
    vault.save()?;
    Ok(Ok(true))
}

/// Removes `name` only while it is still the value stored at `set_at`.
pub(crate) fn delete_secret_set_at(
    config_dir: &Path,
    name: &str,
    set_at: &str,
) -> Result<Result<(), VaultState>, VaultError> {
    let _guard = lock();
    if !list_names(config_dir)?
        .iter()
        .any(|(held, at)| held == name && at == set_at)
    {
        return Ok(Ok(()));
    }
    let mut vault = match open_vault(config_dir)? {
        Opened::Locked(state) => return Ok(Err(state)),
        Opened::Unlocked(vault) => vault,
    };
    vault.remove(name);
    vault.save()?;
    Ok(Ok(()))
}

pub(crate) fn delete_secret(
    config_dir: &Path,
    name: &str,
) -> Result<Result<bool, VaultState>, VaultError> {
    let _guard = lock();
    let mut vault = match open_vault(config_dir)? {
        Opened::Locked(state) => return Ok(Err(state)),
        Opened::Unlocked(vault) => vault,
    };
    if !vault.remove(name) {
        return Ok(Ok(false));
    }
    vault.save()?;
    Ok(Ok(true))
}

pub(crate) fn list_names(config_dir: &Path) -> Result<Vec<(String, String)>, VaultError> {
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    if let Some(body) = load_body(&path(config_dir))? {
        for (name, secret) in body.secrets {
            names.insert(name, secret.set_at);
        }
    }
    if legacy_present(config_dir) {
        for (name, entry) in load_legacy(config_dir)? {
            names.entry(name).or_insert(entry.set_at);
        }
    }
    Ok(names.into_iter().collect())
}

/// A test helper: installs a random private key in a temporary folder outside the assistant
/// home and points `config_dir` at it. The returned guard must be kept alive for the test.
#[cfg(test)]
pub(crate) fn install_test_key(config_dir: &Path) -> tempfile::TempDir {
    let keys = tempfile::Builder::new()
        .prefix("bosco-vault-key-")
        .tempdir()
        .unwrap();
    let key = keys.path().join("vault.key");
    let mut bytes = [0_u8; KEY_BYTES];
    SystemRandom::new().fill(&mut bytes).unwrap();
    write_key_file(&key, &bytes).unwrap();
    set_key_file_for(config_dir, Some(&key));
    keys
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets;

    #[test]
    fn vault_encrypts_decrypts_and_locks_on_wrong_or_missing_key() {
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("home/config");
        let _guard = install_test_key(&config);
        secrets::set(&config, "token", "value-not-in-the-file").unwrap();
        let bytes = std::fs::read(path(&config)).unwrap();
        assert!(
            !bytes
                .windows(b"value-not-in-the-file".len())
                .any(|w| w == b"value-not-in-the-file")
        );
        assert_eq!(status(&config).unwrap().state, VaultState::Unlocked);
        assert_eq!(
            secrets::get(&config, "token").unwrap().as_deref(),
            Some("value-not-in-the-file")
        );
        let location = key_location(&config).unwrap();
        std::fs::write(&location.path, [0x99_u8; KEY_BYTES]).unwrap();
        assert_eq!(status(&config).unwrap().state, VaultState::LockedKeyWrong);
        assert!(secrets::get(&config, "token").is_err());
        std::fs::remove_file(&location.path).unwrap();
        assert_eq!(status(&config).unwrap().state, VaultState::LockedKeyMissing);
        assert!(secrets::set(&config, "other", "value").is_err());
    }

    #[test]
    fn vault_refuses_a_tampered_ciphertext_and_a_swapped_name() {
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("home/config");
        let _guard = install_test_key(&config);
        secrets::set(&config, "one", "one-value").unwrap();
        secrets::set(&config, "two", "two-value").unwrap();
        let file = path(&config);
        let original: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        let mut swapped = original.clone();
        swapped["secrets"]["one"] = original["secrets"]["two"].clone();
        swapped["secrets"]["two"] = original["secrets"]["one"].clone();
        std::fs::write(&file, serde_json::to_vec_pretty(&swapped).unwrap()).unwrap();
        assert!(secrets::get(&config, "one").is_err());
        assert!(secrets::get(&config, "two").is_err());
        let mut tampered = original;
        let ciphertext = tampered["secrets"]["one"]["ciphertext"]
            .as_str()
            .unwrap()
            .to_owned();
        let flipped = format!(
            "{}{}",
            &ciphertext[..ciphertext.len() - 1],
            if ciphertext.ends_with('0') { '1' } else { '0' }
        );
        tampered["secrets"]["one"]["ciphertext"] = serde_json::json!(flipped);
        std::fs::write(&file, serde_json::to_vec_pretty(&tampered).unwrap()).unwrap();
        assert!(secrets::get(&config, "one").is_err());
        assert_eq!(
            secrets::get(&config, "two").unwrap().as_deref(),
            Some("two-value")
        );
    }
}
