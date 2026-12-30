//! `bosco install-service`: the systemd user unit and the private env template, with a
//! temporary `XDG_CONFIG_HOME` so the real home is never touched.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::json;

const BIN: &str = env!("CARGO_BIN_EXE_bosco");

fn install(home: &Path, config_home: &Path, extra: &[&str]) -> Output {
    let user_home = config_home.parent().unwrap().join("user-home");
    Command::new(BIN)
        .arg("--home")
        .arg(home)
        .arg("install-service")
        .args(extra)
        .env("XDG_CONFIG_HOME", config_home)
        .env("HOME", &user_home)
        .env_remove("BOSCO_HOME")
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
                    "api_key_env": "BOSCO_OMNIROUTE_KEY"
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
         Description=Bosco ({home})\n\
         After=network-online.target\n\
         \n\
         [Service]\n\
         Type=simple\n\
         ExecStart={binary} --home {home} serve --listen {listen}\n\
         EnvironmentFile={env}\n\
         Restart=on-failure\n\
         RestartSec=5\n\
         RestartSteps=6\n\
         RestartMaxDelaySec=5min\n\
         \n\
         [Install]\n\
         WantedBy=default.target\n",
        home = home.display(),
        env = env_path.display()
    )
}

/// The unit starts the home's launch pointer, never the binary that ran `install-service`.
fn pointer_binary(home: &Path) -> String {
    home.join("bin/current/bosco").display().to_string()
}

#[test]
fn install_service_writes_the_unit_and_the_private_env_template() {
    let root = tempfile::tempdir().unwrap();
    let config_home = xdg_root(&root, "xdg");
    let home = home_with_provider(root.path(), "bosco-home");
    let home_abs = std::path::absolute(&home).unwrap();

    let output = install(&home, &config_home, &[]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let unit_path = config_home.join("systemd/user/bosco.service");
    let env_path = config_home.join("bosco/env");
    for expected in [
        "edit",
        env_path.to_str().unwrap(),
        "systemctl --user daemon-reload",
        "systemctl --user enable --now bosco",
        "loginctl enable-linger $USER",
        "journalctl --user -u bosco",
    ] {
        assert!(
            stdout.contains(expected),
            "{expected:?} missing in:\n{stdout}"
        );
    }

    let unit = std::fs::read_to_string(&unit_path).unwrap();
    assert_eq!(
        unit,
        expected_unit(
            &pointer_binary(&home_abs),
            &home_abs,
            &env_path,
            "127.0.0.1:8711"
        )
    );

    let env = std::fs::read_to_string(&env_path).unwrap();
    assert_eq!(env, "# BOSCO_OMNIROUTE_KEY=\n# BOSCO_TELEGRAM_BOT_TOKEN=\n");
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
            mode(&config_home.join("bosco")),
            0o700,
            "the env parent is private"
        );
    }
    assert!(!root.path().join("user-home/.config").exists());
    let credentials = config_home.join("bosco/credentials");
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
    let credentials = config_home.join("bosco/credentials");
    write_file(
        &credentials.join("telegram-bot-token.cred"),
        b"sealed",
        0o600,
    );
    write_file(
        &credentials.join("BOSCO_OMNIROUTE_KEY.cred"),
        b"sealed",
        0o600,
    );
    write_file(&credentials.join("unrelated.cred"), b"sealed", 0o600);
    let home = home_with_provider(root.path(), "bosco-home");

    let output = install(&home, &config_home, &[]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let unit = std::fs::read_to_string(config_home.join("systemd/user/bosco.service")).unwrap();
    let host = format!(
        "LoadCredentialEncrypted=telegram-bot-token:{}",
        credentials.join("telegram-bot-token.cred").display()
    );
    let provider = format!(
        "LoadCredentialEncrypted=BOSCO_OMNIROUTE_KEY:{}",
        credentials.join("BOSCO_OMNIROUTE_KEY.cred").display()
    );
    assert!(unit.contains(&host), "{unit}");
    assert!(unit.contains(&provider), "{unit}");
    for absent in ["vault-key", "unrelated"] {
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

// Given a credentials folder that already holds telegram-bot-token.cred and nothing else
// When `install-service` runs
// Then the next steps print the exact sealing command for each missing credential (and the vault
//   key's plaintext deletion after checking `vault status`), and none for telegram-bot-token
#[test]
fn install_service_prints_a_sealing_command_per_missing_credential() {
    let root = tempfile::tempdir().unwrap();
    let config_home = xdg_root(&root, "xdg");
    let credentials = config_home.join("bosco/credentials");
    write_file(
        &credentials.join("telegram-bot-token.cred"),
        b"sealed",
        0o600,
    );
    let home = home_with_provider(root.path(), "bosco-home");

    let output = install(&home, &config_home, &[]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let vault_credential = credentials.join("vault-key.cred");
    let vault_key = config_home.join("bosco/vault.key");
    assert!(
        stdout.contains(&format!(
            "systemd-creds encrypt --user --name=vault-key {} {}",
            vault_key.display(),
            vault_credential.display()
        )),
        "{stdout}"
    );
    assert!(stdout.contains("bosco vault status"), "{stdout}");
    assert!(
        stdout.contains(&format!("rm {}", vault_key.display())),
        "the plaintext vault key deletion is explained: {stdout}"
    );
    let name = "BOSCO_OMNIROUTE_KEY";
    let path = credentials.join(format!("{name}.cred"));
    let expected = format!(
        "umask 077; read -rs v; printf '%s' \"$v\" | systemd-creds encrypt --user --name={name} - {}; unset v",
        path.display()
    );
    assert!(stdout.contains(&expected), "{expected}\n{stdout}");
    assert!(
        !stdout.contains("--name=telegram-bot-token"),
        "an existing credential is not asked again: {stdout}"
    );
}

// Given an env file holding an uncommented BOSCO_TELEGRAM_BOT_TOKEN line
// When `install-service` runs
// Then it warns naming the variable and never prints its value
#[test]
fn install_service_warns_about_uncommented_env_lines_without_printing_values() {
    const VALUE: &str = "super-secret-bot-value-0123456789";
    let root = tempfile::tempdir().unwrap();
    let config_home = xdg_root(&root, "xdg");
    let env_path = config_home.join("bosco/env");
    write_file(
        &env_path,
        format!("# BOSCO_OMNIROUTE_KEY=\nBOSCO_TELEGRAM_BOT_TOKEN={VALUE}\n").as_bytes(),
        0o600,
    );
    let home = home_with_provider(root.path(), "bosco-home");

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
    assert!(combined.contains("BOSCO_TELEGRAM_BOT_TOKEN"), "{combined}");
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
    let env_path = config_home.join("bosco/env");
    write_file(&env_path, b"BOSCO_TELEGRAM_BOT_TOKEN=already-set\n", 0o640);
    let home = home_with_provider(root.path(), "bosco-home");

    let output = install(&home, &config_home, &[]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        std::fs::read(&env_path).unwrap(),
        b"BOSCO_TELEGRAM_BOT_TOKEN=already-set\n"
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
    let unit_path = config_home.join("systemd/user/bosco.service");
    let env_path = config_home.join("bosco/env");
    let written = "[Unit]\nAfter=network-online.target\n";
    write_file(&unit_path, written.as_bytes(), 0o644);
    let home = home_with_provider(root.path(), "bosco-home");
    let home_abs = std::path::absolute(&home).unwrap();

    let refused = install(&home, &config_home, &[]);
    assert!(!refused.status.success());
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("already exists"), "{stderr}");
    assert!(stderr.contains("--force"), "{stderr}");
    assert_eq!(std::fs::read_to_string(&unit_path).unwrap(), written);
    assert!(!env_path.exists(), "a refusal writes nothing else");

    let forced = install(&home, &config_home, &["--force"]);
    assert!(
        forced.status.success(),
        "{}",
        String::from_utf8_lossy(&forced.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(&unit_path).unwrap(),
        expected_unit(
            &pointer_binary(&home_abs),
            &home_abs,
            &env_path,
            "127.0.0.1:8711"
        )
    );
    assert!(env_path.is_file());
}

#[test]
fn install_service_quotes_paths_with_spaces_and_takes_the_listen_address() {
    let root = tempfile::tempdir().unwrap();
    let config_home = xdg_root(&root, "xdg");
    let home = home_with_provider(root.path(), "my bosco home");
    let home_abs = std::path::absolute(&home).unwrap();

    let output = install(&home, &config_home, &["--listen", "127.0.0.1:9123"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let unit_path = config_home.join("systemd/user/bosco.service");
    let unit = std::fs::read_to_string(&unit_path).unwrap();
    let binary_arg = format!("\"{}\"", pointer_binary(&home_abs));
    let expected = format!(
        "ExecStart={binary_arg} --home \"{}\" serve --listen 127.0.0.1:9123\n",
        home_abs.display()
    );
    assert!(unit.contains(&expected), "{unit}\nexpected:\n{expected}");
    assert!(unit.contains(&format!("Description=Bosco ({})\n", home_abs.display())));

    let env_path = config_home.join("bosco/env");
    let env = std::fs::read_to_string(&env_path).unwrap();
    assert!(env.starts_with("# BOSCO_OMNIROUTE_KEY=\n"), "{env}");
}

// Given a home without a launch pointer
// When `install-service` runs
// Then `<home>/bin/current` points at the folder of the binary that ran it, and the unit starts
//   `<home>/bin/current/bosco`; a second forced install keeps a pointer moved by hand
#[cfg(unix)]
#[test]
fn install_service_creates_the_launch_pointer_once_and_keeps_an_existing_one() {
    let root = tempfile::tempdir().unwrap();
    let config_home = xdg_root(&root, "xdg");
    let home = home_with_provider(root.path(), "bosco-home");
    let home_abs = std::path::absolute(&home).unwrap();

    let output = install(&home, &config_home, &[]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let pointer = home_abs.join("bin/current");
    let folder = std::fs::canonicalize(BIN)
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    assert_eq!(std::fs::read_link(&pointer).unwrap(), folder);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(home_abs.join("bin"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700, "bin is private");
    }
    let unit = std::fs::read_to_string(config_home.join("systemd/user/bosco.service")).unwrap();
    assert!(
        unit.contains(&format!(
            "ExecStart={} --home {} serve --listen 127.0.0.1:8711\n",
            pointer_binary(&home_abs),
            home_abs.display()
        )),
        "{unit}"
    );

    let release = home_abs.join("bin/0.2.0");
    std::fs::create_dir_all(&release).unwrap();
    std::fs::remove_file(&pointer).unwrap();
    std::os::unix::fs::symlink("0.2.0", &pointer).unwrap();
    let output = install(&home, &config_home, &["--force"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(std::fs::read_link(&pointer).unwrap(), Path::new("0.2.0"));
}

/// The unit's `ExecStart` after `serve`.
fn serve_line(config_home: &Path) -> String {
    let unit = std::fs::read_to_string(config_home.join("systemd/user/bosco.service")).unwrap();
    let line = unit
        .lines()
        .find(|line| line.starts_with("ExecStart="))
        .unwrap();
    line.split_once(" serve ").unwrap().1.to_owned()
}

/// The unit's `serve` options after the listen address.
fn serve_options(config_home: &Path) -> String {
    let line = serve_line(config_home);
    let options = line.strip_prefix("--listen ").unwrap();
    options
        .split_once(' ')
        .map_or(String::new(), |(_, options)| options.to_owned())
}

// Given a home
// When `install-service` takes a public address and trusted proxies, is run again with `--force`
//   alone, then with one of them, then with `--from-settings`
// Then the unit carries them, keeps those not given again, and drops both at last
#[test]
fn install_service_sets_and_keeps_the_public_address_and_the_trusted_proxies() {
    let root = tempfile::tempdir().unwrap();
    let config_home = xdg_root(&root, "xdg");
    let home = home_with_provider(root.path(), "bosco-home");
    let run = |extra: &[&str]| {
        let output = install(&home, &config_home, extra);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    let first = run(&[
        "--public-origin",
        "https://Bosco.example/",
        "--trusted-proxy",
        "127.0.0.1",
        "--trusted-proxy",
        "10.9.8.7/16",
    ]);
    let both = "--public-origin https://bosco.example --trusted-proxy 127.0.0.1 --trusted-proxy 10.9.0.0/16";
    assert_eq!(serve_options(&config_home), both);
    assert!(
        first.contains("public address: https://bosco.example"),
        "{first}"
    );
    assert!(
        first.contains("trusted proxies: 127.0.0.1, 10.9.0.0/16"),
        "{first}"
    );
    run(&["--force"]);
    assert_eq!(serve_options(&config_home), both);
    run(&["--force", "--trusted-proxy", "::1"]);
    assert_eq!(
        serve_options(&config_home),
        "--public-origin https://bosco.example --trusted-proxy ::1"
    );
    run(&["--force", "--from-settings", "--listen", "127.0.0.1:9000"]);
    assert_eq!(serve_line(&config_home), "--listen 127.0.0.1:9000");
    run(&["--force"]);
    assert_eq!(serve_line(&config_home), "--listen 127.0.0.1:9000");
}

// Given wrong options
// When `install-service` runs
// Then it refuses, names the option and writes no unit
#[test]
fn install_service_refuses_a_wrong_public_address_or_proxy() {
    let root = tempfile::tempdir().unwrap();
    let config_home = xdg_root(&root, "xdg");
    let home = home_with_provider(root.path(), "bosco-home");
    for (option, value) in [
        ("--public-origin", "https://bosco.example/app"),
        ("--trusted-proxy", "0.0.0.0/0"),
    ] {
        let output = install(&home, &config_home, &[option, value]);
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains(option));
        assert!(!config_home.join("systemd/user/bosco.service").exists());
    }
}

// Given a unit the command wrote, in a home whose path systemd needs quoted, then changed by hand
// When `install-service --force` is run
// Then nothing is written and the message shows what would be lost; a credential sealed since the
//   unit was written is not a change
#[test]
fn reinstall_keeps_a_unit_the_owner_changed() {
    let root = tempfile::tempdir().unwrap();
    let config_home = xdg_root(&root, "xdg");
    let home = home_with_provider(root.path(), "my bosco home");
    let unit = config_home.join("systemd/user/bosco.service");
    let public = ["--public-origin", "https://bosco.example"];
    assert!(install(&home, &config_home, &public).status.success());
    write_file(
        &config_home.join("bosco/credentials/telegram-bot-token.cred"),
        b"sealed",
        0o600,
    );
    assert!(install(&home, &config_home, &["--force"]).status.success());
    let written = std::fs::read_to_string(&unit).unwrap();
    assert!(
        written.contains("serve --listen 127.0.0.1:8711 --public-origin https://bosco.example\n")
    );
    assert!(written.contains("LoadCredentialEncrypted="), "{written}");
    assert!(install(&home, &config_home, &["--force"]).status.success());
    assert_eq!(std::fs::read_to_string(&unit).unwrap(), written);

    for (from, to, shown) in [
        (
            "Type=simple",
            "Type=simple\nEnvironment=A=b",
            "Environment=A=b",
        ),
        ("Type=simple", "Type=simple\n# mine", "# mine"),
        ("RestartSec=5", "RestartSec=10", "RestartSec=10"),
        (
            "WantedBy=",
            "LoadCredentialEncrypted=mine:/etc/mine.cred\nWantedBy=",
            "mine:/etc/mine.cred",
        ),
        (
            "--listen 127.0.0.1:8711",
            "--listen=127.0.0.1:8711",
            "--listen=127.0.0.1:8711",
        ),
        ("serve --listen", "serve $OPTIONS --listen", "$OPTIONS"),
        (
            "serve --listen",
            "serve --a-later-option --listen",
            "--a-later-option",
        ),
        ("ExecStart=", "ExecStart=/usr/bin/nice ", "/usr/bin/nice"),
        (
            "bosco.example",
            "bosco.example \\\n  --trusted-proxy ::1",
            "--trusted-proxy ::1",
        ),
    ] {
        let changed = written.replacen(from, to, 1);
        write_file(&unit, changed.as_bytes(), 0o644);
        let output = install(&home, &config_home, &["--force"]);
        assert!(!output.status.success(), "{to}");
        let said = String::from_utf8_lossy(&output.stderr);
        assert!(said.contains(shown), "{to}: {said}");
        assert_eq!(std::fs::read_to_string(&unit).unwrap(), changed);
    }
}

// Given a unit that loads one more credential from Bosco's own folder, added by hand
// When `install-service --force` is run
// Then it is shown and kept; a line Bosco wrote for a credential whose file is gone is not
#[test]
fn reinstall_keeps_a_credential_added_to_bosco_s_folder() {
    let root = tempfile::tempdir().unwrap();
    let config_home = xdg_root(&root, "xdg");
    let home = home_with_provider(root.path(), "bosco-home");
    let unit = config_home.join("systemd/user/bosco.service");
    let credentials = config_home.join("bosco/credentials");
    write_file(
        &credentials.join("telegram-bot-token.cred"),
        b"sealed",
        0o600,
    );
    assert!(install(&home, &config_home, &[]).status.success());
    let written = std::fs::read_to_string(&unit).unwrap();

    let added = format!(
        "LoadCredentialEncrypted=mine:{}",
        credentials.join("mine.cred").display()
    );
    let changed = written.replace("Restart=on", &format!("{added}\nRestart=on"));
    write_file(&unit, changed.as_bytes(), 0o644);
    let output = install(&home, &config_home, &["--force"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains(&added));
    assert_eq!(std::fs::read_to_string(&unit).unwrap(), changed);

    write_file(&unit, written.as_bytes(), 0o644);
    std::fs::remove_file(credentials.join("telegram-bot-token.cred")).unwrap();
    assert!(install(&home, &config_home, &["--force"]).status.success());
    let unit = std::fs::read_to_string(&unit).unwrap();
    assert!(!unit.contains("LoadCredentialEncrypted="), "{unit}");
}

// Given a unit an earlier release wrote for `--home <folder>/`, which kept the trailing slash
// When `install-service --force` is run
// Then it is replaced, unless another line of it was changed
#[test]
fn reinstall_takes_a_unit_written_with_a_trailing_slash_on_the_home() {
    let root = tempfile::tempdir().unwrap();
    let config_home = xdg_root(&root, "xdg");
    let home = home_with_provider(root.path(), "bosco-home");
    let unit = config_home.join("systemd/user/bosco.service");
    assert!(install(&home, &config_home, &[]).status.success());
    let written = std::fs::read_to_string(&unit).unwrap();
    let home_abs = std::path::absolute(&home).unwrap().display().to_string();
    let earlier = written
        .replace(&format!("({home_abs})"), &format!("({home_abs}/)"))
        .replace(
            &format!("--home {home_abs} "),
            &format!("--home {home_abs}/ "),
        );
    assert_eq!(earlier.len(), written.len() + 2, "{earlier}");

    for given in [home.clone(), home.join("")] {
        write_file(&unit, earlier.as_bytes(), 0o644);
        let output = install(&given, &config_home, &["--force"]);
        assert!(output.status.success(), "{output:?}");
        assert_eq!(std::fs::read_to_string(&unit).unwrap(), written);
    }
    let changed = earlier.replace("RestartSec=5", "RestartSec=10");
    write_file(&unit, changed.as_bytes(), 0o644);
    assert!(!install(&home, &config_home, &["--force"]).status.success());
    assert_eq!(std::fs::read_to_string(&unit).unwrap(), changed);
}
