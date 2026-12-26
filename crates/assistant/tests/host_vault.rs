//! The encrypted secrets vault: key delivery and refusal, authenticated encryption, the
//! locked states, migration of the old plaintext store, the CLI, and the host starting locked.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use assistant::personas::McpGrant;
use assistant::vault::{KeySource, VaultState};
use assistant::{AssistantDirs, persona_mcp, secrets, vault};
use serde_json::{Value, json};

#[path = "support/vault.rs"]
mod vault_support;
use vault_support as vs;

const BIN: &str = env!("CARGO_BIN_EXE_bosco");
const TOKEN: &str = "0123456789abcdef0123456789abcdef";

#[cfg(unix)]
fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

fn legacy_store(config: &Path, entries: &[(&str, &str, &str)]) {
    std::fs::create_dir_all(config).unwrap();
    let mut map = serde_json::Map::new();
    for (name, value, set_at) in entries {
        map.insert(
            (*name).to_owned(),
            json!({"value": value, "set_at": set_at}),
        );
    }
    let path = config.join("secrets.json");
    std::fs::write(
        &path,
        json!({"version": 1, "secrets": Value::Object(map)}).to_string(),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
}

fn legacy_file(config: &Path) -> PathBuf {
    config.join("secrets.json")
}

fn grant(server: &str, tool: &str) -> McpGrant {
    McpGrant {
        server: server.into(),
        tool: tool.into(),
    }
}

fn cli(home: &Path, scratch: &Path) -> Command {
    let mut command = Command::new(BIN);
    command
        .arg("--home")
        .arg(home)
        .env_remove("BOSCO_HOME")
        .env_remove(assistant::vault::CREDENTIALS_ENV)
        .env("HOME", scratch.join("home"))
        .env("XDG_CONFIG_HOME", scratch.join("xdg-config"))
        .env("XDG_DATA_HOME", scratch.join("xdg-data"))
        .env("XDG_CACHE_HOME", scratch.join("xdg-cache"));
    command
}

// Given a private home and a key path outside it
// When the vault is initialized, a secret stored, and the key is replaced or removed
// Then the vault holds no plaintext, values round-trip, and wrong and missing keys are told
//   apart while the names stay listable
#[test]
fn secrets_round_trip_and_wrong_or_missing_keys_lock_the_vault() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("home/config");
    let key = root.path().join("keys/vault.key");
    vs::install_key(&config, &key, 0x11);

    #[cfg(unix)]
    {
        assert_eq!(mode(&key), 0o600);
        assert_eq!(mode(key.parent().unwrap()), 0o700);
    }

    secrets::set(&config, "alpha", "first-value").unwrap();
    secrets::set(&config, "beta", "second-value").unwrap();
    #[cfg(unix)]
    assert_eq!(mode(&config.join(vault::FILE)), 0o600);
    let bytes = std::fs::read(config.join(vault::FILE)).unwrap();
    assert!(!contains(&bytes, b"first-value"));
    assert!(!contains(&bytes, b"second-value"));
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["version"], json!(1));
    assert_eq!(body["key_id"].as_str().map(str::len), Some(32));
    assert_ne!(
        body["secrets"]["alpha"]["nonce"],
        body["secrets"]["beta"]["nonce"]
    );
    assert_eq!(
        secrets::get(&config, "alpha").unwrap().as_deref(),
        Some("first-value")
    );
    assert_eq!(
        secrets::get(&config, "beta").unwrap().as_deref(),
        Some("second-value")
    );
    assert_eq!(secrets::get(&config, "missing").unwrap(), None);
    let listed = secrets::list(&config).unwrap();
    assert_eq!(
        listed
            .iter()
            .map(|item| item.name.as_str())
            .collect::<Vec<_>>(),
        ["alpha", "beta"]
    );
    assert_eq!(vault::status(&config).unwrap().state, VaultState::Unlocked);

    vs::write_key(&key, 0x22);
    let wrong = vault::status(&config).unwrap();
    assert_eq!(wrong.state, VaultState::LockedKeyWrong);
    let error = secrets::get(&config, "alpha").err().unwrap().to_string();
    assert!(error.contains("locked"), "{error}");
    assert!(!error.contains("first-value"), "{error}");
    assert!(secrets::set(&config, "gamma", "third").is_err());
    assert_eq!(
        secrets::list(&config)
            .unwrap()
            .iter()
            .map(|item| item.name.as_str())
            .collect::<Vec<_>>(),
        ["alpha", "beta"]
    );

    std::fs::remove_file(&key).unwrap();
    let missing = vault::status(&config).unwrap();
    assert_eq!(missing.state, VaultState::LockedKeyMissing);
    assert_eq!(missing.key_path.as_deref(), Some(key.as_path()));
    assert_eq!(
        vault::status(&config).unwrap().state.as_str(),
        "locked:key_missing"
    );
    assert!(
        secrets::get(&config, "alpha")
            .unwrap_err()
            .to_string()
            .contains("locked")
    );

    vs::write_key(&key, 0x11);
    assert_eq!(vault::status(&config).unwrap().state, VaultState::Unlocked);
    assert_eq!(
        secrets::get(&config, "alpha").unwrap().as_deref(),
        Some("first-value")
    );
    secrets::remove(&config, "alpha").unwrap();
    assert_eq!(secrets::get(&config, "alpha").unwrap(), None);
    assert_eq!(
        secrets::get(&config, "beta").unwrap().as_deref(),
        Some("second-value")
    );
}

// Given a vault holding two secrets
// When one entry's ciphertext is altered, or the two entries are swapped between names
// Then reading the affected name is refused and the other value never appears
#[test]
fn tampered_ciphertext_and_swapped_names_are_refused() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("home/config");
    let key = root.path().join("keys/vault.key");
    vs::install_key(&config, &key, 0x41);
    secrets::set(&config, "alpha", "alpha-value").unwrap();
    secrets::set(&config, "beta", "beta-value").unwrap();
    let path = config.join(vault::FILE);
    let original: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();

    let mut tampered = original.clone();
    let ciphertext = tampered["secrets"]["alpha"]["ciphertext"]
        .as_str()
        .unwrap()
        .to_owned();
    let flipped = format!(
        "{}{}",
        &ciphertext[..ciphertext.len() - 1],
        if ciphertext.ends_with('0') { '1' } else { '0' }
    );
    tampered["secrets"]["alpha"]["ciphertext"] = json!(flipped);
    std::fs::write(&path, serde_json::to_vec_pretty(&tampered).unwrap()).unwrap();
    let error = secrets::get(&config, "alpha").err().unwrap().to_string();
    assert!(
        !error.contains("alpha-value") && !error.contains("beta-value"),
        "{error}"
    );
    assert_eq!(
        secrets::get(&config, "beta").unwrap().as_deref(),
        Some("beta-value")
    );

    let mut swapped = original.clone();
    let alpha = swapped["secrets"]["alpha"].clone();
    let beta = swapped["secrets"]["beta"].clone();
    swapped["secrets"]["alpha"]["nonce"] = beta["nonce"].clone();
    swapped["secrets"]["alpha"]["ciphertext"] = beta["ciphertext"].clone();
    swapped["secrets"]["beta"]["nonce"] = alpha["nonce"].clone();
    swapped["secrets"]["beta"]["ciphertext"] = alpha["ciphertext"].clone();
    std::fs::write(&path, serde_json::to_vec_pretty(&swapped).unwrap()).unwrap();
    let error = secrets::get(&config, "alpha").err().unwrap().to_string();
    assert!(
        !error.contains("alpha-value") && !error.contains("beta-value"),
        "{error}"
    );
    assert!(secrets::get(&config, "beta").is_err());

    std::fs::write(&path, serde_json::to_vec_pretty(&original).unwrap()).unwrap();
    assert_eq!(
        secrets::get(&config, "alpha").unwrap().as_deref(),
        Some("alpha-value")
    );
    assert_eq!(
        secrets::get(&config, "beta").unwrap().as_deref(),
        Some("beta-value")
    );
}

// Given a key file readable by a group or placed inside the assistant home
// When the vault is asked for its state
// Then the key path is refused, naming the file and never a value
#[test]
fn insecure_or_in_home_key_files_are_refused() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("home/config");
    let key = root.path().join("keys/vault.key");
    vs::install_key(&config, &key, 0x51);
    secrets::set(&config, "alpha", "alpha-value").unwrap();
    #[cfg(unix)]
    {
        vs::set_mode(&key, 0o644);
        let error = vault::status(&config).unwrap_err().to_string();
        assert!(error.contains(key.to_str().unwrap()), "{error}");
        assert!(
            error.contains("600") || error.contains("permission"),
            "{error}"
        );
        vs::set_mode(&key, 0o600);
    }

    let home = root.path().join("other-home");
    let inside_home = home.join("vault.key");
    vs::write_key(&inside_home, 0x52);
    vault::set_key_file_for(&home.join("config"), Some(&inside_home));
    let error = vault::status(&home.join("config")).unwrap_err().to_string();
    assert!(error.contains(inside_home.to_str().unwrap()), "{error}");
    assert!(
        error.contains("outside") || error.contains("home"),
        "{error}"
    );

    let inside_config = home.join("config/vault.key");
    vs::write_key(&inside_config, 0x53);
    vault::set_key_file_for(&home.join("config"), Some(&inside_config));
    let error = vault::status(&home.join("config")).unwrap_err().to_string();
    assert!(error.contains(inside_config.to_str().unwrap()), "{error}");
}

// Given a home with no key yet
// When the vault is initialized twice, and once more after the key went missing
// Then the first init creates a private key (0600 in a 0700 folder) and an empty vault, and
//   neither a second init nor a fresh key replaces anything
#[test]
fn vault_init_creates_a_private_key_and_vault_and_refuses_overwrite() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("home/config");
    let key = root.path().join("keys/vault.key");
    vault::set_key_file_for(&config, Some(&key));
    let created = vault::init(&config).unwrap();
    assert_eq!(created.status.state, VaultState::Unlocked);
    assert_eq!(created.key_path, key);
    assert_eq!(created.key_source, KeySource::File);
    assert_eq!(created.migrated, 0);
    assert_eq!(std::fs::read(&key).unwrap().len(), 32);
    #[cfg(unix)]
    {
        assert_eq!(mode(&key), 0o600);
        assert_eq!(mode(key.parent().unwrap()), 0o700);
        assert_eq!(mode(&config.join(vault::FILE)), 0o600);
    }
    let vault_bytes = std::fs::read(config.join(vault::FILE)).unwrap();
    let key_bytes = std::fs::read(&key).unwrap();
    assert!(!contains(&vault_bytes, &key_bytes));
    assert_eq!(vault::status(&config).unwrap().state, VaultState::Unlocked);
    assert_eq!(secrets::list(&config).unwrap().len(), 0);

    let error = vault::init(&config).unwrap_err().to_string();
    assert!(
        error.contains("exists") || error.contains("overwrite") || error.contains("refus"),
        "{error}"
    );
    assert_eq!(std::fs::read(&key).unwrap(), key_bytes);

    std::fs::remove_file(&key).unwrap();
    let error = vault::init(&config).unwrap_err().to_string();
    assert!(
        error.contains("vault") || error.contains("exists"),
        "{error}"
    );
    assert!(
        !key.exists(),
        "a new key is never generated for an existing vault"
    );
}

// Given a legacy plaintext store and a valid key
// When the host starts
// Then the values move into the vault, the plaintext copy is removed only after the encrypted
//   write verified, and a fresh vault created by `vault init` also migrates it
#[test]
fn migration_encrypts_verifies_and_deletes_the_plaintext_store() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("home/config");
    let key = root.path().join("keys/vault.key");
    legacy_store(
        &config,
        &[
            ("legacy_a", "legacy-value-a", "2026-12-19T10:00:00Z"),
            ("legacy_b", "legacy-value-b", "2026-12-19T11:00:00Z"),
        ],
    );
    vs::install_key(&config, &key, 0x61);
    let started = vault::startup(&config).unwrap();
    assert_eq!(started.migrated, 2);
    assert_eq!(started.status.state, VaultState::Unlocked);
    assert!(!started.status.legacy_present);
    assert!(!legacy_file(&config).exists());
    let bytes = std::fs::read(config.join(vault::FILE)).unwrap();
    assert!(!contains(&bytes, b"legacy-value-a"));
    assert!(!contains(&bytes, b"legacy-value-b"));
    assert_eq!(
        secrets::get(&config, "legacy_a").unwrap().as_deref(),
        Some("legacy-value-a")
    );
    assert_eq!(
        secrets::get(&config, "legacy_b").unwrap().as_deref(),
        Some("legacy-value-b")
    );
    let listed = secrets::list(&config).unwrap();
    assert_eq!(
        listed
            .iter()
            .map(|item| (item.name.as_str(), item.set_at.as_str()))
            .collect::<Vec<_>>(),
        [
            ("legacy_a", "2026-12-19T10:00:00Z"),
            ("legacy_b", "2026-12-19T11:00:00Z")
        ]
    );

    // `vault init` migrates too: a key path that does not exist yet is created privately.
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("home/config");
    let key = root.path().join("keys/vault.key");
    legacy_store(&config, &[("only", "only-value", "2026-12-19T12:00:00Z")]);
    vault::set_key_file_for(&config, Some(&key));
    let created = vault::init(&config).unwrap();
    assert_eq!(created.migrated, 1);
    assert_eq!(created.status.state, VaultState::Unlocked);
    assert!(key.is_file());
    assert!(!legacy_file(&config).exists());
    assert_eq!(
        secrets::get(&config, "only").unwrap().as_deref(),
        Some("only-value")
    );
}

// Given a legacy plaintext store and a key, but the configuration directory cannot be written
// When the host starts
// Then the migration reports the failure and the plaintext store stays as it was
#[test]
fn migration_keeps_the_plaintext_store_when_the_vault_write_fails() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("home/config");
    let key = root.path().join("keys/vault.key");
    legacy_store(
        &config,
        &[("legacy_a", "legacy-value-a", "2026-12-19T10:00:00Z")],
    );
    let before = std::fs::read(legacy_file(&config)).unwrap();
    vs::install_key(&config, &key, 0x62);
    #[cfg(unix)]
    vs::set_mode(&config, 0o500);
    let result = vault::startup(&config);
    #[cfg(unix)]
    vs::set_mode(&config, 0o700);
    assert!(result.is_err());
    assert_eq!(std::fs::read(legacy_file(&config)).unwrap(), before);
    assert!(!config.join(vault::FILE).exists());
}

// Given a legacy plaintext store and no key
// When the host starts
// Then it starts locked, says the migration is pending, keeps the plaintext store and lists
//   its names
#[test]
fn startup_without_a_key_starts_locked_and_keeps_the_legacy_store() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("home/config");
    let key = root.path().join("keys/vault.key");
    legacy_store(
        &config,
        &[("legacy_a", "legacy-value-a", "2026-12-19T10:00:00Z")],
    );
    vault::set_key_file_for(&config, Some(&key));
    let started = vault::startup(&config).unwrap();
    assert_eq!(started.status.state, VaultState::LockedKeyMissing);
    assert!(started.status.legacy_present);
    assert_eq!(started.migrated, 0);
    assert!(legacy_file(&config).is_file());
    assert_eq!(
        secrets::list(&config)
            .unwrap()
            .iter()
            .map(|item| item.name.as_str())
            .collect::<Vec<_>>(),
        ["legacy_a"]
    );
    assert!(
        secrets::get(&config, "legacy_a")
            .unwrap_err()
            .to_string()
            .contains("locked")
    );
}

// Given a vault locked by a wrong key and another locked by a missing key
// When an MCP declaration names a secret, another names none, and health is read
// Then the reference is refused naming the secret and the locked vault, a declaration with no
//   reference is accepted (the host still starts), and health reports each state
#[test]
fn a_locked_vault_refuses_references_and_health_reports_the_state() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("home/config");
    let key = root.path().join("keys/vault.key");
    vs::install_key(&config, &key, 0x71);
    secrets::set(&config, "mcp_token", "mcp-secret-value").unwrap();
    std::fs::write(
        config.join("persona-mcp.json"),
        json!({
            "cf": {"withnav": {
                "type": "http", "url": "https://h/mcp",
                "headers": {"Authorization": "Bearer {secret:mcp_token}"}
            }}
        })
        .to_string(),
    )
    .unwrap();
    let data = root.path().join("home/data");
    let engine = root.path().join("data/engine.db");

    vs::write_key(&key, 0x72);
    let locked = persona_mcp::scope(&config, &[grant("cf", "browse")], &[]).unwrap();
    assert!(
        locked.ids().is_empty(),
        "a locked reference leaves its server out"
    );
    assert_eq!(
        assistant::health::detail(&engine, &config, &data, 0)
            .vault
            .state,
        "locked:key_wrong"
    );

    std::fs::remove_file(&key).unwrap();
    let locked = persona_mcp::scope(&config, &[grant("cf", "browse")], &[]).unwrap();
    assert!(
        locked.ids().is_empty(),
        "a locked reference leaves its server out"
    );
    assert_eq!(
        assistant::health::detail(&engine, &config, &data, 0)
            .vault
            .state,
        "locked:key_missing"
    );

    // A declaration that names no secret is accepted while the vault is locked.
    std::fs::write(
        config.join("persona-mcp.json"),
        json!({"searxng": {"type": "http", "url": "http://127.0.0.1:9/mcp"}}).to_string(),
    )
    .unwrap();
    assert!(persona_mcp::scope(&config, &[grant("searxng", "searxng_web_search")], &[]).is_ok());

    vs::write_key(&key, 0x71);
    assert_eq!(
        assistant::health::detail(&engine, &config, &data, 0)
            .vault
            .state,
        "unlocked"
    );
}

// Given a home with a legacy plaintext store and an explicit key file path
// When `bosco vault init` runs, then `vault status` before and after the key is removed,
//   and a wrong key is written
// Then init creates the private key and vault and migrates, refuses to overwrite, and status
//   prints the state and key path; a group-readable key is refused
#[test]
fn vault_cli_initializes_status_and_migrates() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let config = home.join("config");
    let key = root.path().join("keys/vault.key");
    let scratch = root.path().join("scratch");
    legacy_store(
        &config,
        &[("telegram_bot_token", "token-value", "2026-12-19T10:00:00Z")],
    );

    let init = cli(&home, &scratch)
        .arg("vault")
        .arg("init")
        .env(assistant::vault::KEY_FILE_ENV, &key)
        .output()
        .unwrap();
    assert!(
        init.status.success(),
        "{}",
        String::from_utf8_lossy(&init.stderr)
    );
    let stdout = String::from_utf8_lossy(&init.stdout);
    assert!(stdout.contains("state: unlocked"), "{stdout}");
    assert!(stdout.contains(key.to_str().unwrap()), "{stdout}");
    assert!(key.is_file() && config.join(vault::FILE).is_file());
    assert!(!legacy_file(&config).exists());

    let again = cli(&home, &scratch)
        .arg("vault")
        .arg("init")
        .env(assistant::vault::KEY_FILE_ENV, &key)
        .output()
        .unwrap();
    assert!(!again.status.success());
    let stderr = String::from_utf8_lossy(&again.stderr);
    assert!(
        stderr.contains("exists") || stderr.contains("overwrite") || stderr.contains("refus"),
        "{stderr}"
    );

    let status = cli(&home, &scratch)
        .arg("vault")
        .arg("status")
        .env(assistant::vault::KEY_FILE_ENV, &key)
        .output()
        .unwrap();
    assert!(
        status.status.success(),
        "{}",
        String::from_utf8_lossy(&status.stderr)
    );
    let stdout = String::from_utf8_lossy(&status.stdout);
    assert!(stdout.contains("state: unlocked"), "{stdout}");
    assert!(stdout.contains(key.to_str().unwrap()), "{stdout}");
    assert!(!stdout.contains("token-value"), "{stdout}");

    std::fs::remove_file(&key).unwrap();
    let status = cli(&home, &scratch)
        .arg("vault")
        .arg("status")
        .env(assistant::vault::KEY_FILE_ENV, &key)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&status.stdout);
    assert!(stdout.contains("state: locked:key_missing"), "{stdout}");

    vs::write_key(&key, 0x99);
    let status = cli(&home, &scratch)
        .arg("vault")
        .arg("status")
        .env(assistant::vault::KEY_FILE_ENV, &key)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&status.stdout);
    assert!(stdout.contains("state: locked:key_wrong"), "{stdout}");

    #[cfg(unix)]
    {
        vs::set_mode(&key, 0o644);
        let status = cli(&home, &scratch)
            .arg("vault")
            .arg("status")
            .env(assistant::vault::KEY_FILE_ENV, &key)
            .output()
            .unwrap();
        assert!(!status.status.success());
        let stderr = String::from_utf8_lossy(&status.stderr);
        assert!(stderr.contains(key.to_str().unwrap()), "{stderr}");
    }
}

// Given a home holding a legacy plaintext store and no key anywhere
// When `bosco serve` starts on it
// Then the host listens (it always starts), reports the locked vault and says how to migrate
#[test]
fn serve_starts_locked_with_the_migration_hint() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let config = home.join("config");
    let scratch = root.path().join("scratch");
    legacy_store(
        &config,
        &[("telegram_bot_token", "token-value", "2026-12-19T10:00:00Z")],
    );
    let config = AssistantDirs::under(&home).unwrap().config_dir;
    assert!(config.join("secrets.json").is_file());

    let mut child = cli(&home, &scratch)
        .arg("serve")
        .arg("--listen")
        .arg("127.0.0.1:0")
        .env("BOSCO_TOKEN", TOKEN)
        .stderr(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let stderr = child.stderr.take().unwrap();
    let (sender, received) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    let mut lines = Vec::new();
    let mut listening = false;
    while let Ok(line) = received.recv_timeout(Duration::from_secs(30)) {
        if line.starts_with("Bosco listening on") {
            listening = true;
            break;
        }
        lines.push(line);
    }
    let alive = child.try_wait().unwrap().is_none();
    let _ = child.kill();
    let _ = child.wait();
    assert!(alive && listening, "serve did not start; stderr: {lines:?}");
    assert!(
        lines
            .iter()
            .any(|line| line.contains("secrets.json present; run bosco vault init")),
        "{lines:?}"
    );
    assert!(
        lines.iter().all(|line| !line.contains("token-value")),
        "{lines:?}"
    );
    assert!(config.join("secrets.json").is_file());
    assert!(!config.join(vault::FILE).exists());
}
#[test]
fn failed_init_can_be_retried_without_deleting_the_new_key_by_hand() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let config = home.join("config");
    let key = root.path().join("keys/vault.key");
    let scratch = root.path().join("scratch");
    legacy_store(
        &config,
        &[("retry_token", "retry-value", "2026-12-19T10:00:00Z")],
    );
    let before = std::fs::read(legacy_file(&config)).unwrap();

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o500)).unwrap();
    }
    let failed = cli(&home, &scratch)
        .arg("vault")
        .arg("init")
        .env(assistant::vault::KEY_FILE_ENV, &key)
        .output()
        .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    assert!(!failed.status.success());
    assert_eq!(std::fs::read(legacy_file(&config)).unwrap(), before);
    assert!(!config.join(vault::FILE).exists());

    let retried = cli(&home, &scratch)
        .arg("vault")
        .arg("init")
        .env(assistant::vault::KEY_FILE_ENV, &key)
        .output()
        .unwrap();
    assert!(
        retried.status.success(),
        "retry refused: {}",
        String::from_utf8_lossy(&retried.stderr)
    );
    assert!(!legacy_file(&config).exists());
    vault::set_key_file_for(&config, Some(&key));
    assert_eq!(
        secrets::get(&config, "retry_token").unwrap().as_deref(),
        Some("retry-value")
    );
}
#[test]
fn serve_starts_locked_with_an_unreferenced_mcp_declaration() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let config = home.join("config");
    let scratch = root.path().join("scratch");
    legacy_store(
        &config,
        &[("named_token", "locked-value", "2026-12-19T10:00:00Z")],
    );
    // Initialize the ordinary persona files before adding the declaration.
    let mut initial = cli(&home, &scratch)
        .arg("serve")
        .arg("--listen")
        .arg("127.0.0.1:0")
        .env("BOSCO_TOKEN", TOKEN)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stderr = initial.stderr.take().unwrap();
    let (sender, received) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    let mut started = false;
    while let Ok(line) = received.recv_timeout(Duration::from_secs(30)) {
        if line.starts_with("Bosco listening on") {
            started = true;
            break;
        }
    }
    assert!(started, "the initial serve did not listen");
    let _ = initial.kill();
    let _ = initial.wait();

    let definition = config.join("personas/coordinator.md");
    let text = std::fs::read_to_string(&definition).unwrap();
    let mut parts = text.splitn(3, "---");
    let _ = parts.next();
    let header = parts.next().unwrap().to_owned();
    let body = parts.next().unwrap_or("");
    std::fs::write(
        &definition,
        format!("---{header}mcp:\n  - server: plain\n    tool: browse\n---{body}"),
    )
    .unwrap();
    std::fs::write(
        config.join("persona-mcp.json"),
        r#"{"plain":{"type":"http","url":"http://127.0.0.1:9/mcp"}}"#,
    )
    .unwrap();

    let mut child = cli(&home, &scratch)
        .arg("serve")
        .arg("--listen")
        .arg("127.0.0.1:0")
        .env("BOSCO_TOKEN", TOKEN)
        .env(
            assistant::vault::KEY_FILE_ENV,
            root.path().join("missing-key"),
        )
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stderr = child.stderr.take().unwrap();
    let (sender, received) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    let mut listening = false;
    let mut lines = Vec::new();
    while let Ok(line) = received.recv_timeout(Duration::from_secs(30)) {
        if line.starts_with("Bosco listening on") {
            listening = true;
            break;
        }
        lines.push(line);
    }
    let alive = child.try_wait().unwrap().is_none();
    let _ = child.kill();
    let _ = child.wait();
    assert!(alive && listening, "serve did not start: {lines:?}");
    assert!(lines.iter().any(|line| line.contains("locked:key_missing")));
    assert!(lines.iter().all(|line| !line.contains("locked-value")));
}
