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

/// The unit starts the home's launch pointer, never the binary that ran `install-service`.
fn pointer_binary(home: &Path) -> String {
    home.join("bin/current/assistant").display().to_string()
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
        expected_unit(
            &pointer_binary(&home_abs),
            &home_abs,
            &env_path,
            "127.0.0.1:8711"
        )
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
    let binary_arg = format!("\"{}\"", pointer_binary(&home_abs));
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

// Given a home without a launch pointer
// When `install-service` runs
// Then `<home>/bin/current` points at the folder of the binary that ran it, and the unit starts
//   `<home>/bin/current/assistant`; a second forced install keeps a pointer the updater moved
#[cfg(unix)]
#[test]
fn install_service_creates_the_launch_pointer_once_and_keeps_an_existing_one() {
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
    let unit = std::fs::read_to_string(config_home.join("systemd/user/withnav-assistant.service"))
        .unwrap();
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

// Given a home whose `bin/current` is a regular file
// When `install-service` runs
// Then it refuses, names the file, and writes no unit
#[test]
fn install_service_refuses_a_launch_pointer_that_is_not_a_symlink() {
    let root = tempfile::tempdir().unwrap();
    let config_home = xdg_root(&root, "xdg");
    let home = home_with_provider(root.path(), "assistant-home");
    let home_abs = std::path::absolute(&home).unwrap();
    write_file(&home_abs.join("bin/current"), b"not a link", 0o644);

    let output = install(&home, &config_home, &[]);

    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("bin/current exists and is not a symlink"),
        "{stderr}"
    );
    assert!(
        !config_home
            .join("systemd/user/withnav-assistant.service")
            .exists()
    );
}

/// The unit's `ExecStart` after `serve`.
fn serve_line(config_home: &Path) -> String {
    let unit = std::fs::read_to_string(config_home.join("systemd/user/withnav-assistant.service"))
        .unwrap();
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
    let home = home_with_provider(root.path(), "assistant-home");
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
        "https://Assistant.example/",
        "--trusted-proxy",
        "127.0.0.1",
        "--trusted-proxy",
        "10.9.8.7/16",
    ]);
    let both = "--public-origin https://assistant.example --trusted-proxy 127.0.0.1 --trusted-proxy 10.9.0.0/16";
    assert_eq!(serve_options(&config_home), both);
    assert!(
        first.contains("public address: https://assistant.example"),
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
        "--public-origin https://assistant.example --trusted-proxy ::1"
    );
    run(&["--force", "--from-settings"]);
    assert_eq!(serve_options(&config_home), "");
}

// Given a unit whose options were written by hand, in the forms systemd accepts
// When `install-service --force` is run
// Then they are kept
#[test]
fn install_service_keeps_options_written_by_hand() {
    let root = tempfile::tempdir().unwrap();
    let config_home = xdg_root(&root, "xdg");
    let home = home_with_provider(root.path(), "assistant-home");
    let unit = config_home.join("systemd/user/withnav-assistant.service");
    for options in [
        "--public-origin=https://assistant.example --trusted-proxy=127.0.0.1",
        "\"--public-origin\" 'https://assistant.example' --trusted-proxy \"127.0.0.1\"",
        "--public-origin https://assistant.example \\\n  --trusted-proxy 127.0.0.1",
    ] {
        let text = format!(
            "[Service]\nExecStart=/x/assistant --home \"/a b\" serve --listen 127.0.0.1:8711 {options}\n"
        );
        write_file(&unit, text.as_bytes(), 0o644);
        let output = install(&home, &config_home, &["--force"]);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            serve_options(&config_home),
            "--public-origin https://assistant.example --trusted-proxy 127.0.0.1",
            "{options}"
        );
    }
}

// Given wrong options, or an existing unit that holds one
// When `install-service` runs
// Then it refuses, names the option and leaves the unit as it was
#[test]
fn install_service_refuses_a_wrong_public_address_or_proxy() {
    let root = tempfile::tempdir().unwrap();
    let config_home = xdg_root(&root, "xdg");
    let home = home_with_provider(root.path(), "assistant-home");
    let unit = config_home.join("systemd/user/withnav-assistant.service");
    for (option, value) in [
        ("--public-origin", "https://assistant.example/app"),
        ("--trusted-proxy", "0.0.0.0/0"),
    ] {
        let output = install(&home, &config_home, &[option, value]);
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains(option));
        assert!(!unit.exists());

        let text = format!("[Service]\nExecStart=/x/assistant serve {option} {value}\n");
        write_file(&unit, text.as_bytes(), 0o644);
        let output = install(&home, &config_home, &["--force"]);
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains(option));
        assert_eq!(std::fs::read_to_string(&unit).unwrap(), text);
        // The right one on the command line replaces it.
        let right = if option == "--public-origin" {
            "https://assistant.example"
        } else {
            "127.0.0.1"
        };
        let output = install(&home, &config_home, &["--force", option, right]);
        assert!(output.status.success(), "{output:?}");
        assert_eq!(serve_options(&config_home), format!("{option} {right}"));
        std::fs::remove_file(&unit).unwrap();
    }
}

/// What systemd says of `unit`, whose program must not exist.
fn systemd_says(unit: &Path) -> Option<String> {
    let output = Command::new("systemd-analyze")
        .args(["--user", "verify"])
        .arg(unit)
        .env("LC_ALL", "C")
        .output()
        .ok()?;
    Some(String::from_utf8_lossy(&output.stderr).into_owned())
}

// Given units whose `ExecStart` is written in the forms systemd accepts
// When `install-service --force` is run without options, then with some
// Then the address, the public address and the proxies are kept as systemd reads them, each one
//   given on the command line replacing its own
#[test]
fn reinstall_reads_the_unit_as_systemd_does() {
    let root = tempfile::tempdir().unwrap();
    let config = xdg_root(&root, "xdg");
    let home = home_with_provider(root.path(), "assistant-home");
    let unit = config.join("systemd/user/withnav-assistant.service");
    let kept = "--listen 100.64.0.10:9000 --public-origin https://site.example --trusted-proxy 127.0.0.1 --trusted-proxy 10.9.0.0/16";
    let plain = "--trusted-proxy 127.0.0.1 --trusted-proxy 10.9.0.0/16";
    for line in [
        format!(
            r#"ExecStart = /x/assistant serve "--public-origin=https://site.example" --listen=100.64.0.10:9000 {plain}"#
        ),
        format!(
            r"  ExecStart=/x/assistant --home=/y serve --listen 100.64.0.10:9\x3000 --public-origin https://site\x2eexample {plain}"
        ),
        format!(
            r#"ExecStart=-/x/assistant --home '/a "b' serve --public-ori"gin" https://site\056exampl\u0065 --listen 100.64.0.10:9000 {plain}"#
        ),
        format!(
            "ExecStart=/x/assistant --home %h/assistant serve \\\n# a comment\n; another\n  --listen 100.64.0.10:9000 \\\n  --public-origin https://site.example {plain}"
        ),
        format!(
            "ExecStart=/x/other serve --listen 1.2.3.4:5\nExecStart=\n[Install]\nExecStart=/x/none\n[Service]\nExecStart=@/x/assistant name serve --listen 100.64.0.10:9000 --public-origin https://site.example {plain}"
        ),
        format!(
            "Environment=A=b\\\\\nExecStart=/x/assistant serve --listen 100.64.0.10:9000 --public-origin https://site.example {plain} --home ${{HOME}}/y\r"
        ),
    ] {
        write_file(&unit, format!("[Service]\n{line}\n").as_bytes(), 0o644);
        if let Some(said) = systemd_says(&unit) {
            // It names the program it does not find, and has nothing else to say of the line.
            assert!(
                said.contains("Command /x/assistant is not executable") || line.contains("=-"),
                "{said}"
            );
            assert!(
                !said.contains("escape") && !said.contains("quoting"),
                "{said}"
            );
        }
        let output = install(&home, &config, &["--force"]);
        assert!(output.status.success(), "{line}\n{output:?}");
        assert_eq!(serve_line(&config), kept, "{line}");
    }
    let run = |options: &[&str]| {
        let output = install(&home, &config, &[&["--force"], options].concat());
        assert!(output.status.success(), "{output:?}");
        serve_line(&config)
    };
    assert_eq!(
        run(&["--listen", "127.0.0.1:8000"]),
        kept.replace("100.64.0.10:9000", "127.0.0.1:8000")
    );
    assert_eq!(run(&["--from-settings"]), "--listen 127.0.0.1:8000");
}

// Given units systemd starts with options that cannot be known from the unit, or that it refuses
// When `install-service --force` is run
// Then nothing is written, and the message quotes the line and names the options to give; giving
//   them all is enough
#[test]
fn reinstall_refuses_a_unit_it_cannot_read_with_certainty() {
    let root = tempfile::tempdir().unwrap();
    let config = xdg_root(&root, "xdg");
    let home = home_with_provider(root.path(), "assistant-home");
    let unit = config.join("systemd/user/withnav-assistant.service");
    for line in [
        "ExecStart=/x/assistant serve $OPTIONS",
        "ExecStart=/x/assistant serve --public-origin ${ORIGIN}",
        "ExecStart=/x/assistant serve --public-origin https://%H.example",
        "ExecStart=/x/assistant $HOME_OPTION serve",
        r"ExecStart=/x/assistant serve --public-origin https://a\qb.example",
        r"ExecStart=/x/assistant serve --public-origin https://a\x2",
        "ExecStart=/x/assistant serve \"--public-origin https://site.example",
        "ExecStart=/bin/sh -c 'exec /x/assistant serve --public-origin https://site.example'",
        "ExecStart=/x/assistant serve --public-origin",
        "ExecStart=/x/assistant serve --public-origin https://a.example --public-origin https://b.example",
        "ExecStart=/x/assistant serve --a-later-option",
        "ExecStart=/x/assistant serve\nExecStart=/x/assistant serve --listen 127.0.0.1:9000",
        "ExecStart=/x/assistant serve ; /x/other",
        "ExecStart=|/x/assistant serve",
    ] {
        let text = format!("[Service]\n{line}\n");
        write_file(&unit, text.as_bytes(), 0o644);
        let output = install(&home, &config, &["--force"]);
        assert!(!output.status.success(), "{line}");
        let said = String::from_utf8_lossy(&output.stderr);
        for part in [
            "--listen",
            "--public-origin",
            "--trusted-proxy",
            "--from-settings",
        ] {
            assert!(said.contains(part), "{line}: {said}");
        }
        let shown = line.lines().last().unwrap().split_once('=').unwrap().1;
        assert!(said.contains(shown), "{line}: {said}");
        assert_eq!(std::fs::read_to_string(&unit).unwrap(), text);
    }
    for options in [
        &["--listen", "127.0.0.1:9000", "--from-settings"][..],
        &[
            "--listen",
            "127.0.0.1:9000",
            "--public-origin",
            "https://site.example",
            "--trusted-proxy",
            "127.0.0.1",
        ],
    ] {
        write_file(
            &unit,
            b"[Service]\nExecStart=/x/assistant serve $OPTIONS\n",
            0o644,
        );
        let output = install(&home, &config, &[&["--force"], options].concat());
        assert!(output.status.success(), "{output:?}");
    }
}
