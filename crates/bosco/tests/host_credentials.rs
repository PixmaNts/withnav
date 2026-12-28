//! Service credentials delivered by systemd: the vault key, the host bearer token, the Telegram
//! bot token and the provider keys, read from fake `CREDENTIALS_DIRECTORY` folders in temporary
//! homes by spawning the real binary. This process never sets credentials in its own environment.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::SocketAddr;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

#[path = "support/vault.rs"]
mod vault_support;

const BIN: &str = env!("CARGO_BIN_EXE_bosco");
const TOKEN_CREDENTIAL: &str = "credential-host-token-0123456789abcdef";
const TOKEN_ENV: &str = "environment-host-token-0123456789abcdef";
const PROVIDER_KEY_CREDENTIAL: &str = "sk-credential-provider-key-0123456789";
const PROVIDER_KEY_ENV: &str = "sk-environment-provider-key-0123456789";

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) {}

fn write_credential(dir: &Path, name: &str, contents: &[u8]) {
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, contents).unwrap();
    set_mode(&path, 0o400);
}

fn bosco(home: &Path, scratch: &Path) -> Command {
    let mut command = Command::new(BIN);
    command
        .arg("--home")
        .arg(home)
        .env_remove("BOSCO_HOME")
        .env_remove("BOSCO_TOKEN")
        .env_remove("BOSCO_TELEGRAM_BOT_TOKEN")
        .env_remove(bosco::vault::KEY_FILE_ENV)
        .env_remove(bosco::vault::CREDENTIALS_ENV)
        .env("HOME", scratch.join("home"))
        .env("XDG_CONFIG_HOME", scratch.join("xdg-config"))
        .env("XDG_DATA_HOME", scratch.join("xdg-data"))
        .env("XDG_CACHE_HOME", scratch.join("xdg-cache"));
    command
}

/// A spawned `serve` child, killed when dropped so a failing assertion never leaves a server
/// process behind.
struct ServeChild(Child);

impl Drop for ServeChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Spawns `serve --listen 127.0.0.1:0`, waits for the listening line and returns the child, its
/// address, the stderr line receiver and the lines read before it listened.
fn start_serve(mut command: Command) -> (ServeChild, SocketAddr, Receiver<String>, Vec<String>) {
    let mut child = command
        .args(["serve", "--listen", "127.0.0.1:0"])
        .stderr(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let stderr = child.stderr.take().unwrap();
    let (sender, received) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    let mut lines = Vec::new();
    let address = loop {
        let line = received
            .recv_timeout(Duration::from_secs(30))
            .unwrap_or_else(|_| panic!("serve did not listen; stderr: {lines:?}"));
        if let Some(rest) = line.strip_prefix("Bosco listening on http://") {
            break rest.trim().parse::<SocketAddr>().unwrap();
        }
        lines.push(line);
    };
    (ServeChild(child), address, received, lines)
}

fn stop(child: &mut ServeChild, received: Receiver<String>, mut lines: Vec<String>) -> Vec<String> {
    let _ = child.0.kill();
    let _ = child.0.wait();
    while let Ok(line) = received.recv_timeout(Duration::from_secs(5)) {
        lines.push(line);
    }
    lines
}

fn http(address: SocketAddr, request: &str) -> String {
    let mut stream = std::net::TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response
}

fn health_detail(address: SocketAddr, bearer: &str) -> String {
    http(
        address,
        &format!(
            "GET /api/v1/health/detail HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {bearer}\r\nConnection: close\r\n\r\n"
        ),
    )
}

// Given a vault initialized with a key file, copied to a 0400 credential and the key file removed
// When `vault status` runs with the credentials directory, then with a group-readable credential
// Then the 0400 owner-only key unlocks the vault and the group-readable one is refused naming
//   the path
#[test]
fn a_0400_vault_key_credential_unlocks_the_vault() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let scratch = root.path().join("scratch");
    let key_file = root.path().join("keys/vault.key");
    let credentials = root.path().join("credentials");
    std::fs::create_dir_all(&credentials).unwrap();

    let init = bosco(&home, &scratch)
        .args(["vault", "init"])
        .env(bosco::vault::KEY_FILE_ENV, &key_file)
        .output()
        .unwrap();
    assert!(
        init.status.success(),
        "{}",
        String::from_utf8_lossy(&init.stderr)
    );
    let key_bytes = std::fs::read(&key_file).unwrap();
    let credential = credentials.join("vault-key");
    std::fs::write(&credential, &key_bytes).unwrap();
    set_mode(&credential, 0o400);
    std::fs::remove_file(&key_file).unwrap();

    let status = bosco(&home, &scratch)
        .args(["vault", "status"])
        .env(bosco::vault::CREDENTIALS_ENV, &credentials)
        .output()
        .unwrap();
    assert!(
        status.status.success(),
        "{}",
        String::from_utf8_lossy(&status.stderr)
    );
    let stdout = String::from_utf8_lossy(&status.stdout);
    assert!(stdout.contains("state: unlocked"), "{stdout}");
    assert!(stdout.contains("(credential)"), "{stdout}");

    set_mode(&credential, 0o440);
    let refused = bosco(&home, &scratch)
        .args(["vault", "status"])
        .env(bosco::vault::CREDENTIALS_ENV, &credentials)
        .output()
        .unwrap();
    assert!(!refused.status.success(), "a group-readable key is refused");
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("vault-key"), "{stderr}");
}

// Given a host-token credential (with one trailing newline), once with BOSCO_TOKEN unset and
//   once with BOSCO_TOKEN set to another token
// When `serve` starts and the owner API is read with each bearer
// Then the credential token authenticates the host, wins over the environment, and never appears
//   in the server's output
#[test]
fn host_token_credential_serves_the_bearer_and_wins_over_the_env() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let scratch = root.path().join("scratch");
    let credentials = root.path().join("credentials");
    write_credential(
        &credentials,
        "host-token",
        format!("{TOKEN_CREDENTIAL}\n").as_bytes(),
    );

    let mut command = bosco(&home, &scratch);
    command.env(bosco::vault::CREDENTIALS_ENV, &credentials);
    let (mut child, address, received, pre) = start_serve(command);
    let response = health_detail(address, TOKEN_CREDENTIAL);
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    let lines = stop(&mut child, received, pre);
    assert!(
        lines.iter().all(|line| !line.contains(TOKEN_CREDENTIAL)),
        "{lines:?}"
    );

    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let scratch = root.path().join("scratch");
    let mut command = bosco(&home, &scratch);
    command
        .env(bosco::vault::CREDENTIALS_ENV, &credentials)
        .env("BOSCO_TOKEN", TOKEN_ENV);
    let (mut child, address, received, pre) = start_serve(command);
    let with_credential = health_detail(address, TOKEN_CREDENTIAL);
    assert!(
        with_credential.starts_with("HTTP/1.1 200"),
        "{with_credential}"
    );
    let with_env = health_detail(address, TOKEN_ENV);
    assert!(
        with_env.starts_with("HTTP/1.1 401"),
        "the credential overrides the environment token: {with_env}"
    );
    let lines = stop(&mut child, received, pre);
    assert!(
        lines.iter().all(|line| !line.contains(TOKEN_CREDENTIAL)),
        "{lines:?}"
    );
}

// Given an opted-in Telegram config, a fake loopback Bot API, a telegram-bot-token credential and
//   another BOSCO_TELEGRAM_BOT_TOKEN in the environment
// When `serve` starts
// Then the fake Bot API is called with the credential token and never with the environment one
#[test]
fn telegram_bot_token_credential_wins_over_the_env() {
    const CREDENTIAL_TOKEN: &str = "123456:credential-telegram-token";
    const ENV_TOKEN: &str = "654321:environment-telegram-token";
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let bot = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let stop_flag = Arc::new(AtomicBool::new(false));
    let stop_bg = Arc::clone(&stop_flag);
    let (seen_tx, seen_rx) = std::sync::mpsc::channel::<String>();
    let thread = std::thread::spawn(move || {
        while !stop_bg.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut buf = [0u8; 4096];
                    let read = stream.read(&mut buf).unwrap_or(0);
                    let request = String::from_utf8_lossy(&buf[..read]).to_string();
                    if let Some(line) = request.lines().next()
                        && line.contains("/getUpdates")
                    {
                        let _ = seen_tx.send(line.to_owned());
                    }
                    let payload = r#"{"ok":true,"result":[]}"#;
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        payload.len(),
                        payload
                    );
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(_) => break,
            }
        }
    });

    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let config = home.join("config");
    let scratch = root.path().join("scratch");
    let credentials = root.path().join("credentials");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(
        config.join("telegram.json"),
        json!({"owner_user_id": 7, "chat_id": 7}).to_string(),
    )
    .unwrap();
    write_credential(
        &credentials,
        "telegram-bot-token",
        CREDENTIAL_TOKEN.as_bytes(),
    );

    let mut command = bosco(&home, &scratch);
    command
        .env(bosco::vault::CREDENTIALS_ENV, &credentials)
        .env("BOSCO_TOKEN", TOKEN_CREDENTIAL)
        .env("BOSCO_TELEGRAM_BOT_TOKEN", ENV_TOKEN)
        .env("BOSCO_TELEGRAM_API", format!("http://{bot}"));
    let (mut child, _address, received, pre) = start_serve(command);
    let request = seen_rx
        .recv_timeout(Duration::from_secs(20))
        .unwrap_or_else(|_| panic!("the fake Bot API was not called; stderr: {pre:?}"));
    assert!(
        request.contains(&format!("/bot{CREDENTIAL_TOKEN}/getUpdates")),
        "the credential token is the bot token: {request}"
    );
    assert!(!request.contains(ENV_TOKEN), "{request}");
    let lines = stop(&mut child, received, pre);
    assert!(
        lines
            .iter()
            .all(|line| !line.contains(CREDENTIAL_TOKEN) && !line.contains(ENV_TOKEN)),
        "{lines:?}"
    );
    stop_flag.store(true, Ordering::Relaxed);
    let _ = thread.join();
}

struct FakeProvider {
    address: SocketAddr,
    seen: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl FakeProvider {
    fn start() -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_bg = Arc::clone(&seen);
        let thread = std::thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let mut buf = [0u8; 8192];
                        let read = stream.read(&mut buf).unwrap_or(0);
                        let request = String::from_utf8_lossy(&buf[..read]).to_string();
                        seen_bg.lock().unwrap().push(request);
                        let payload = r#"{"data":[{"id":"probe","context_length":32000}]}"#;
                        let _ = write!(
                            stream,
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            payload.len(),
                            payload
                        );
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            address,
            seen,
            stop,
            thread: Some(thread),
        }
    }
}

impl Drop for FakeProvider {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

// Given a home whose models.json names BOSCO_TEST_PROVIDER_KEY for its provider, a credential
//   holding one key, and the environment holding another
// When `serve` starts and the owner tests the connection through the admin route
// Then the provider receives the credential key and never the environment key
#[test]
fn provider_key_credential_reaches_the_provider_and_overrides_the_env() {
    const API_KEY_ENV: &str = "BOSCO_TEST_PROVIDER_KEY";
    let provider = FakeProvider::start();
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let scratch = root.path().join("scratch");
    let credentials = root.path().join("credentials");
    write_credential(
        &credentials,
        API_KEY_ENV,
        PROVIDER_KEY_CREDENTIAL.as_bytes(),
    );

    let mut command = bosco(&home, &scratch);
    command
        .env(bosco::vault::CREDENTIALS_ENV, &credentials)
        .env("BOSCO_TOKEN", TOKEN_CREDENTIAL)
        .env(API_KEY_ENV, PROVIDER_KEY_ENV);
    let (mut child, address, received, pre) = start_serve(command);

    let mut store = bosco::pairing::PairingStore::open(&home.join("data/browser.db")).unwrap();
    let now =
        i64::try_from(time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000).unwrap();
    let code = store.mint_code(now).unwrap();
    let body = format!(r#"{{"code":"{code}"}}"#);
    let exchanged = http(
        address,
        &format!(
            "POST /api/v1/pair/exchange HTTP/1.1\r\nHost: {address}\r\nOrigin: http://{address}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ),
    );
    assert!(
        exchanged.starts_with("HTTP/1.1 204") || exchanged.starts_with("HTTP/1.1 200"),
        "{exchanged}"
    );
    let cookie = exchanged
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            if name.eq_ignore_ascii_case("set-cookie") {
                value.split(';').next().map(str::trim)
            } else {
                None
            }
        })
        .expect("a session cookie")
        .to_owned();

    // The owner saves the connection, as the Administration screen does.
    let read = http(
        address,
        &format!(
            "GET /api/v1/admin HTTP/1.1\r\nHost: {address}\r\nCookie: {cookie}\r\nConnection: close\r\n\r\n"
        ),
    );
    let state: Value = serde_json::from_str(read.split("\r\n\r\n").nth(1).unwrap()).unwrap();
    let body = json!({"revision": state["revision"], "confirm_redirect": true, "catalogue": {
        "providers": {"local": {
            "base_url": format!("http://{}/v1", provider.address),
            "api_key_env": API_KEY_ENV
        }},
        "models": [{"provider": "local", "model": "probe"}]
    }})
    .to_string();
    let saved = http(
        address,
        &format!(
            "POST /api/v1/admin/catalogue HTTP/1.1\r\nHost: {address}\r\nOrigin: http://{address}\r\nCookie: {cookie}\r\nx-bosco-request: 1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ),
    );
    assert!(saved.starts_with("HTTP/1.1 200"), "{saved}");
    // The key of a credential is read at the start, for the connections saved then.
    let mut lines = stop(&mut child, received, pre);
    let mut command = bosco(&home, &scratch);
    command
        .env(bosco::vault::CREDENTIALS_ENV, &credentials)
        .env("BOSCO_TOKEN", TOKEN_CREDENTIAL)
        .env(API_KEY_ENV, PROVIDER_KEY_ENV);
    let (mut child, address, received, pre) = start_serve(command);

    let tested = http(
        address,
        &format!(
            "POST /api/v1/admin/providers/local/test HTTP/1.1\r\nHost: {address}\r\nOrigin: http://{address}\r\nCookie: {cookie}\r\nx-bosco-request: 1\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        ),
    );
    assert!(tested.starts_with("HTTP/1.1 200"), "{tested}");
    let payload = tested.split("\r\n\r\n").nth(1).unwrap_or("");
    let report: Value = serde_json::from_str(payload).unwrap_or_else(|_| panic!("{tested}"));
    assert_eq!(report["ok"], json!(true), "{report}");

    let seen = provider.seen.lock().unwrap().clone();
    assert!(
        seen.iter()
            .any(|request| request.contains(&format!("Bearer {PROVIDER_KEY_CREDENTIAL}"))),
        "the provider received the credential key: {seen:?}"
    );
    assert!(
        seen.iter()
            .all(|request| !request.contains(PROVIDER_KEY_ENV)),
        "the environment key was overridden: {seen:?}"
    );
    lines.extend(stop(&mut child, received, pre));
    assert!(
        lines
            .iter()
            .all(|line| !line.contains(PROVIDER_KEY_CREDENTIAL) && !line.contains(PROVIDER_KEY_ENV)),
        "{lines:?}"
    );
}

// Given no CREDENTIALS_DIRECTORY and no BOSCO_TOKEN
// When the host is asked to serve
// Then it exits 1 and names both places the bearer can come from
#[test]
fn serving_without_a_token_names_both_sources() {
    let root = tempfile::tempdir().unwrap();
    let output = Command::new(BIN)
        .arg("--home")
        .arg(root.path().join("bosco-home"))
        .args(["serve", "--listen", "127.0.0.1:0"])
        .env_remove("CREDENTIALS_DIRECTORY")
        .env_remove("BOSCO_TOKEN")
        .env("HOME", root.path().join("home"))
        .env("XDG_CONFIG_HOME", root.path().join("xdg-config"))
        .env("TMPDIR", root.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(output.stderr).unwrap(),
        "error: the host-token credential or BOSCO_TOKEN must be set before serving\n"
    );
}

/// Pairs a browser with the served home and reads the Telegram setup it is shown.
fn telegram_setup(home: &Path, scratch: &Path, address: SocketAddr) -> Value {
    let paired = bosco(home, scratch)
        .args(["pair", "--url", &format!("http://{address}")])
        .output()
        .unwrap();
    let link = String::from_utf8(paired.stdout).unwrap();
    let code = link.lines().next().unwrap().split("#pair=").nth(1).unwrap();
    let body = json!({ "code": code }).to_string();
    let exchanged = http(
        address,
        &format!(
            "POST /api/v1/pair/exchange HTTP/1.1\r\nHost: {address}\r\nOrigin: http://{address}\r\nX-Bosco-Request: 1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ),
    );
    let cookie = exchanged
        .lines()
        .find_map(|line| line.strip_prefix("set-cookie: "))
        .and_then(|line| line.split(';').next())
        .expect("a session cookie");
    let response = http(
        address,
        &format!(
            "GET /api/v1/admin/telegram HTTP/1.1\r\nHost: {address}\r\nCookie: {cookie}\r\nConnection: close\r\n\r\n"
        ),
    );
    serde_json::from_str(response.split("\r\n\r\n").nth(1).unwrap()).unwrap()
}

// Given an opted-in config, a stored token and blank values where the service gives the token
// When `serve` starts
// Then the stored token is the one in use, a blank credential still hides the environment
//   variable, and both the setup page and health say the channel runs until the host stops
#[test]
fn blank_token_values_leave_the_stored_one_and_serve_reports_the_channel_running() {
    for blank_credential in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let scratch = root.path().join("scratch");
        let config = home.join("config");
        let key = root.path().join("vault.key");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(
            config.join("telegram.json"),
            json!({"owner_user_id": 7, "chat_id": 7}).to_string(),
        )
        .unwrap();
        vault_support::install_key(&config, &key, 0x21);
        bosco::secrets::set(&config, "telegram_bot_token", "123456:stored").unwrap();

        let mut command = bosco(&home, &scratch);
        command
            .env("BOSCO_TOKEN", TOKEN_ENV)
            .env(bosco::vault::KEY_FILE_ENV, &key)
            // Nothing answers there: the channel runs and retries.
            .env("BOSCO_TELEGRAM_API", "http://127.0.0.1:1");
        if blank_credential {
            let credentials = root.path().join("credentials");
            write_credential(&credentials, "telegram-bot-token", b" \n");
            command
                .env(bosco::vault::CREDENTIALS_ENV, &credentials)
                .env("BOSCO_TELEGRAM_BOT_TOKEN", "654321:environment");
        } else {
            command.env("BOSCO_TELEGRAM_BOT_TOKEN", "   ");
        }
        let (mut child, address, received, pre) = start_serve(command);
        let state = telegram_setup(&home, &scratch, address);
        assert_eq!(state["token"]["source"], "secret", "{state} {pre:?}");
        assert_eq!(state["channel_running"], true, "{state} {pre:?}");
        assert_eq!(state["start_problem"], Value::Null);
        let health = health_detail(address, TOKEN_ENV);
        assert!(health.contains("\"running\":true"), "{health}");
        stop(&mut child, received, pre);
        let detail =
            bosco::health::detail(&home.join("data/engine.db"), &config, &home.join("data"), 0);
        assert!(!detail.telegram.running);
    }
}
