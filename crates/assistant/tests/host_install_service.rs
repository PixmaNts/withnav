//! `assistant install-service`: the systemd user unit and the private env template, with a
//! temporary `XDG_CONFIG_HOME` so the real home is never touched.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::json;

const BIN: &str = env!("CARGO_BIN_EXE_assistant");

fn install(home: &Path, config_home: &Path, extra: &[&str]) -> Output {
    let user_home = config_home.parent().unwrap().join("user-home");
    Command::new(BIN)
        .arg("--home")
        .arg(home)
        .arg("install-service")
        .args(extra)
        .env("XDG_CONFIG_HOME", config_home)
        .env("HOME", &user_home)
        .env_remove("ASSISTANT_HOME")
        .output()
        .unwrap()
}

fn write_file(path: &Path, contents: &[u8], mode: u32) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, contents).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }
    #[cfg(not(unix))]
    let _ = mode;
}

fn xdg_root(root: &tempfile::TempDir, name: &str) -> PathBuf {
    let config_home = root.path().join(name);
    std::fs::create_dir_all(&config_home).unwrap();
    config_home
}

fn home_with_provider(root: &Path, name: &str) -> PathBuf {
    let home = root.join(name);
    std::fs::create_dir_all(home.join("config")).unwrap();
    std::fs::write(
        home.join("config/models.json"),
        json!({
            "providers": {
                "omniroute": {
                    "base_url": "http://127.0.0.1:20128/v1",
                    "api_key_env": "ASSISTANT_OMNIROUTE_KEY"
                },
                "other": {
                    "base_url": "http://127.0.0.1:20129/v1"
                }
            },
            "models": {}
        })
        .to_string(),
    )
    .unwrap();
    home
}

fn expected_unit(binary: &str, home: &Path, env_path: &Path, listen: &str) -> String {
    format!(
        "[Unit]\n\
         Description=WithNav Assistant ({home})\n\
         After=network-online.target\n\
         \n\
         [Service]\n\
         Type=simple\n\
         ExecStart={binary} --home {home} serve --listen {listen}\n\
         EnvironmentFile={env}\n\
         Restart=on-failure\n\
         RestartSec=5\n\
         \n\
         [Install]\n\
         WantedBy=default.target\n",
        home = home.display(),
        env = env_path.display()
    )
}

fn binary_path() -> String {
    std::fs::canonicalize(BIN).unwrap().display().to_string()
}

#[test]
fn install_service_writes_the_unit_and_the_private_env_template() {
    let root = tempfile::tempdir().unwrap();
    let config_home = xdg_root(&root, "xdg");
    let home = home_with_provider(root.path(), "assistant-home");
    let home_abs = std::path::absolute(&home).unwrap();

    let output = install(&home, &config_home, &[]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let unit_path = config_home.join("systemd/user/withnav-assistant.service");
    let env_path = config_home.join("withnav-assistant/env");
    for expected in [
        "edit",
        env_path.to_str().unwrap(),
        "systemctl --user daemon-reload",
        "systemctl --user enable --now withnav-assistant",
        "loginctl enable-linger $USER",
        "journalctl --user -u withnav-assistant",
    ] {
        assert!(
            stdout.contains(expected),
            "{expected:?} missing in:\n{stdout}"
        );
    }

    let unit = std::fs::read_to_string(&unit_path).unwrap();
    assert_eq!(
        unit,
        expected_unit(&binary_path(), &home_abs, &env_path, "127.0.0.1:8711")
    );

    let env = std::fs::read_to_string(&env_path).unwrap();
    assert_eq!(
        env,
        "# ASSISTANT_TOKEN=\n# ASSISTANT_OMNIROUTE_KEY=\n# ASSISTANT_TELEGRAM_BOT_TOKEN=\n"
    );
    for line in env.lines() {
        assert!(line.starts_with("# "), "{line}");
        assert!(line.ends_with('='), "{line}");
        assert!(!line.contains("\"") && !line.contains('\''), "{line}");
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&env_path), 0o600);
        assert_eq!(
            mode(&config_home.join("withnav-assistant")),
            0o700,
            "the env parent is private"
        );
    }
    assert!(!root.path().join("user-home/.config").exists());
    let credentials = config_home.join("withnav-assistant/credentials");
    assert!(credentials.is_dir());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&credentials)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o700, "the credentials folder is private");
    }
}

// Given some sealed `.cred` files already in the credentials folder (one unrelated file too)
// When `install-service` runs
// Then the unit carries one LoadCredentialEncrypted line per known existing credential and none
//   for the missing ones or the unrelated file
#[test]
fn install_service_loads_only_existing_credential_files() {
    let root = tempfile::tempdir().unwrap();
    let config_home = xdg_root(&root, "xdg");
    let credentials = config_home.join("withnav-assistant/credentials");
    write_file(&credentials.join("host-token.cred"), b"sealed", 0o600);
    write_file(
        &credentials.join("ASSISTANT_OMNIROUTE_KEY.cred"),
        b"sealed",
        0o600,
    );
    write_file(&credentials.join("unrelated.cred"), b"sealed", 0o600);
    let home = home_with_provider(root.path(), "assistant-home");

    let output = install(&home, &config_home, &[]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let unit = std::fs::read_to_string(config_home.join("systemd/user/withnav-assistant.service"))
        .unwrap();
    let host = format!(
        "LoadCredentialEncrypted=host-token:{}",
        credentials.join("host-token.cred").display()
    );
    let provider = format!(
        "LoadCredentialEncrypted=ASSISTANT_OMNIROUTE_KEY:{}",
        credentials.join("ASSISTANT_OMNIROUTE_KEY.cred").display()
    );
    assert!(unit.contains(&host), "{unit}");
    assert!(unit.contains(&provider), "{unit}");
    for absent in ["vault-key", "telegram-bot-token", "unrelated"] {
        assert!(
            !unit.contains(&format!("LoadCredentialEncrypted={absent}:")),
            "{absent} must not be loaded: {unit}"
        );
    }
    let lines: Vec<&str> = unit
        .lines()
        .filter(|line| line.starts_with("LoadCredentialEncrypted="))
        .collect();
    assert_eq!(lines.len(), 2, "{lines:?}");
}

// Given a credentials folder that already holds host-token.cred and nothing else
// When `install-service` runs
// Then the next steps print the exact sealing command for each missing credential (and the vault
//   key's plaintext deletion after checking `vault status`), and none for host-token
#[test]
fn install_service_prints_a_sealing_command_per_missing_credential() {
    let root = tempfile::tempdir().unwrap();
    let config_home = xdg_root(&root, "xdg");
    let credentials = config_home.join("withnav-assistant/credentials");
    write_file(&credentials.join("host-token.cred"), b"sealed", 0o600);
    let home = home_with_provider(root.path(), "assistant-home");

    let output = install(&home, &config_home, &[]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let vault_credential = credentials.join("vault-key.cred");
    let vault_key = config_home.join("withnav-assistant/vault.key");
    assert!(
        stdout.contains(&format!(
            "systemd-creds encrypt --user --name=vault-key {} {}",
            vault_key.display(),
            vault_credential.display()
        )),
        "{stdout}"
    );
    assert!(stdout.contains("assistant vault status"), "{stdout}");
    assert!(
        stdout.contains(&format!("rm {}", vault_key.display())),
        "the plaintext vault key deletion is explained: {stdout}"
    );
    for name in ["ASSISTANT_OMNIROUTE_KEY", "telegram-bot-token"] {
        let path = credentials.join(format!("{name}.cred"));
        let expected = format!(
            "umask 077; read -rs v; printf '%s' \"$v\" | systemd-creds encrypt --user --name={name} - {}; unset v",
            path.display()
        );
        assert!(stdout.contains(&expected), "{expected}\n{stdout}");
    }
    assert!(
        !stdout.contains("--name=host-token"),
        "an existing credential is not asked again: {stdout}"
    );
}

// Given an env file holding an uncommented ASSISTANT_TOKEN line
// When `install-service` runs
// Then it warns naming the variable and never prints its value
#[test]
fn install_service_warns_about_uncommented_env_lines_without_printing_values() {
    const VALUE: &str = "super-secret-bearer-value-0123456789";
    let root = tempfile::tempdir().unwrap();
    let config_home = xdg_root(&root, "xdg");
    let env_path = config_home.join("withnav-assistant/env");
    write_file(
        &env_path,
        format!("# ASSISTANT_TELEGRAM_BOT_TOKEN=\nASSISTANT_TOKEN={VALUE}\n").as_bytes(),
        0o600,
    );
    let home = home_with_provider(root.path(), "assistant-home");

    let output = install(&home, &config_home, &[]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(combined.contains("ASSISTANT_TOKEN"), "{combined}");
    assert!(
        combined.to_lowercase().contains("uncommented"),
        "{combined}"
    );
    assert!(
        !combined.contains(VALUE),
        "the value is never printed: {combined}"
    );
}

#[test]
fn install_service_leaves_an_existing_env_file_untouched() {
    let root = tempfile::tempdir().unwrap();
    let config_home = xdg_root(&root, "xdg");
    let env_path = config_home.join("withnav-assistant/env");
    write_file(&env_path, b"ASSISTANT_TOKEN=already-set\n", 0o640);
    let home = home_with_provider(root.path(), "assistant-home");

    let output = install(&home, &config_home, &[]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        std::fs::read(&env_path).unwrap(),
        b"ASSISTANT_TOKEN=already-set\n"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&env_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o640, "an existing env file keeps its mode");
    }
}

#[test]
fn install_service_refuses_an_existing_unit_until_forced() {
    let root = tempfile::tempdir().unwrap();
    let config_home = xdg_root(&root, "xdg");
    let unit_path = config_home.join("systemd/user/withnav-assistant.service");
    let env_path = config_home.join("withnav-assistant/env");
    write_file(&unit_path, b"[Unit]\nDescription=old\n", 0o644);
    let home = home_with_provider(root.path(), "assistant-home");
    let home_abs = std::path::absolute(&home).unwrap();

    let refused = install(&home, &config_home, &[]);
    assert!(!refused.status.success());
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("already exists"), "{stderr}");
    assert!(stderr.contains("--force"), "{stderr}");
    assert_eq!(
        std::fs::read_to_string(&unit_path).unwrap(),
        "[Unit]\nDescription=old\n"
    );
    assert!(!env_path.exists(), "a refusal writes nothing else");

    let forced = install(&home, &config_home, &["--force"]);
    assert!(
        forced.status.success(),
        "{}",
        String::from_utf8_lossy(&forced.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(&unit_path).unwrap(),
        expected_unit(&binary_path(), &home_abs, &env_path, "127.0.0.1:8711")
    );
    assert!(env_path.is_file());
}

#[test]
fn install_service_quotes_paths_with_spaces_and_takes_the_listen_address() {
    let root = tempfile::tempdir().unwrap();
    let config_home = xdg_root(&root, "xdg");
    let home = home_with_provider(root.path(), "my assistant home");
    let home_abs = std::path::absolute(&home).unwrap();

    let output = install(&home, &config_home, &["--listen", "127.0.0.1:9123"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let unit_path = config_home.join("systemd/user/withnav-assistant.service");
    let unit = std::fs::read_to_string(&unit_path).unwrap();
    let binary = binary_path();
    let binary_arg = if binary.chars().any(char::is_whitespace) {
        format!("\"{binary}\"")
    } else {
        binary
    };
    let expected = format!(
        "ExecStart={binary_arg} --home \"{}\" serve --listen 127.0.0.1:9123\n",
        home_abs.display()
    );
    assert!(unit.contains(&expected), "{unit}\nexpected:\n{expected}");
    assert!(unit.contains(&format!(
        "Description=WithNav Assistant ({})\n",
        home_abs.display()
    )));

    let env_path = config_home.join("withnav-assistant/env");
    let env = std::fs::read_to_string(&env_path).unwrap();
    assert!(env.starts_with("# ASSISTANT_TOKEN=\n"), "{env}");
}
