//! The engine host's command line: `serve` on a fresh home, `pair`, and `seed-demo`.

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};

use serde_json::{Value, json};

#[path = "support/vault.rs"]
mod vault_support;

const BIN: &str = env!("CARGO_BIN_EXE_assistant");
const TOKEN: &str = "0123456789abcdef0123456789abcdef";

#[test]
fn serve_ignores_legacy_mail_configuration_and_warns() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    std::fs::create_dir_all(home.join("config")).unwrap();
    let file = home.join("config/mail-intake.json");
    std::fs::write(&file, b"invalid legacy configuration").unwrap();
    let mut child = assistant(&home)
        .args(["serve", "--listen", "127.0.0.1:0"])
        .env("ASSISTANT_TOKEN", TOKEN)
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
    let mut warnings = Vec::new();
    loop {
        let line = lines.next().expect("server must start").unwrap();
        if line.contains("mail-intake.json") {
            warnings.push(line.clone());
        }
        if line.starts_with("assistant listening on http://") {
            break;
        }
    }
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(
        warnings,
        ["config/mail-intake.json is ignored; mail now goes through workflows"]
    );
    assert_eq!(
        std::fs::read(file).unwrap(),
        b"invalid legacy configuration"
    );
}

fn assistant(home: &Path) -> Command {
    let mut command = Command::new(BIN);
    command.arg("--home").arg(home).env_remove("ASSISTANT_HOME");
    // Keep key resolution away from the user's real configuration directory.
    let xdg = home
        .parent()
        .map(|parent| parent.join("xdg-config"))
        .unwrap_or_else(|| home.join("xdg-config"));
    command
        .env_remove(assistant::vault::KEY_FILE_ENV)
        .env_remove(assistant::vault::CREDENTIALS_ENV)
        .env("XDG_CONFIG_HOME", xdg);
    command
}

fn seed_demo(home: &Path) -> std::process::Output {
    assistant(home).arg("seed-demo").output().unwrap()
}

/// Every task and card id in a home's engine.db, read after its server stopped.
fn engine_rows(home: &Path) -> (Vec<String>, Vec<String>) {
    let db = rusqlite::Connection::open(home.join("data/engine.db")).unwrap();
    let ids = |sql: &str| {
        db.prepare(sql)
            .unwrap()
            .query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    };
    (
        ids("SELECT id FROM task ORDER BY id"),
        ids("SELECT id FROM card ORDER BY id"),
    )
}

/// `serve` on an ephemeral port; returns the child and its address once it listens.
fn serve(home: &Path) -> (Child, String) {
    let mut child = assistant(home)
        .args(["serve", "--listen", "127.0.0.1:0"])
        .env("ASSISTANT_TOKEN", TOKEN)
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stderr = child.stderr.take().unwrap();
    let mut lines = BufReader::new(stderr).lines();
    let address = loop {
        let line = lines.next().expect("serve printed its address").unwrap();
        if let Some(address) = line.strip_prefix("assistant listening on http://") {
            break address.to_owned();
        }
    };
    // Keep reading: the server's next message on a closed pipe would panic and stop it.
    std::thread::spawn(move || lines.for_each(drop));
    (child, address)
}

#[test]
fn seed_demo_marks_an_empty_home_and_adds_nothing_the_second_time() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("demo");
    let first = seed_demo(&home);
    assert!(first.status.success(), "{first:?}");
    let report: Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(report["tasks_created"], 3);
    assert_eq!(report["workflows_created"], 2);
    assert_eq!(report["events_admitted"], 1);
    assert_eq!(report["runs_finished"], 2);
    assert_eq!(
        report["engine_db"].as_str().unwrap(),
        home.join("data/engine.db").to_str().unwrap()
    );
    assert!(home.join("data/demo-home").is_file());
    let second = seed_demo(&home);
    assert!(second.status.success(), "{second:?}");
    let report: Value = serde_json::from_slice(&second.stdout).unwrap();
    for count in [
        "tasks_created",
        "workflows_created",
        "events_admitted",
        "runs_finished",
    ] {
        assert_eq!(report[count], 0, "{count}");
    }
}

#[test]
fn seed_demo_refuses_a_home_holding_other_data_and_an_implicit_home() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("real");
    std::fs::create_dir_all(home.join("data")).unwrap();
    std::fs::write(home.join("data/work.db"), b"preserve").unwrap();
    let refused = seed_demo(&home);
    assert!(!refused.status.success());
    assert!(refused.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("not a demo home"),
        "{refused:?}"
    );
    assert!(!home.join("data/engine.db").exists());
    assert!(!home.join("data/demo-home").exists());
    assert_eq!(
        std::fs::read(home.join("data/work.db")).unwrap(),
        b"preserve"
    );
    let implicit = Command::new(BIN)
        .arg("seed-demo")
        .env("ASSISTANT_HOME", root.path().join("other"))
        .output()
        .unwrap();
    assert!(!implicit.status.success());
    assert!(String::from_utf8_lossy(&implicit.stderr).contains("explicit --home"));
    assert!(!root.path().join("other").exists());
}

#[test]
fn serve_creates_engine_db_without_the_prototype_store_and_pair_prints_a_link() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("fresh");
    let unpaired = assistant(&home)
        .args(["pair", "--url", "http://127.0.0.1:1"])
        .output()
        .unwrap();
    assert!(!unpaired.status.success());
    assert!(String::from_utf8_lossy(&unpaired.stderr).contains("run serve first"));
    let (mut child, address) = serve(&home);
    let paired = assistant(&home)
        .args(["pair", "--url", &format!("http://{address}/")])
        .output()
        .unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(paired.status.success(), "{paired:?}");
    let stdout = String::from_utf8(paired.stdout).unwrap();
    let link = stdout.lines().next().unwrap();
    let code = link
        .strip_prefix(&format!("open http://{address}/#pair="))
        .expect("a pairing link");
    assert_eq!(code.len(), 64);
    let data = home.join("data");
    assert!(data.join("engine.db").is_file());
    assert!(data.join("browser.db").is_file());
    assert!(!data.join("work.db").exists());
    assert!(!data.join("assistant.db").exists());
    let token = assistant(&home)
        .arg("serve")
        .env_remove("ASSISTANT_TOKEN")
        .output()
        .unwrap();
    assert!(!token.status.success());
    assert!(String::from_utf8_lossy(&token.stderr).contains("ASSISTANT_TOKEN"));
}

/// Run `command`, expected to fail quickly; a command still running after ten seconds is
/// stopped and reported, so a missing refusal fails the test instead of hanging it.
fn refused_within(command: &mut Command) -> String {
    let mut child = command
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    for _ in 0..100 {
        if let Some(status) = child.try_wait().unwrap() {
            let mut stderr = String::new();
            std::io::Read::read_to_string(&mut child.stderr.take().unwrap(), &mut stderr).unwrap();
            assert!(!status.success(), "{stderr}");
            return stderr;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    child.kill().unwrap();
    child.wait().unwrap();
    panic!("still running after ten seconds");
}

#[test]
fn seed_demo_refuses_a_served_home_without_the_demo_mark_and_writes_nothing() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("served");
    let (mut child, _) = serve(&home);
    child.kill().unwrap();
    child.wait().unwrap();
    let before = engine_rows(&home);
    let refused = seed_demo(&home);
    assert!(!refused.status.success());
    assert!(refused.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("not a demo home"),
        "{refused:?}"
    );
    assert!(!home.join("data/demo-home").exists());
    assert_eq!(engine_rows(&home), before);
    assert_eq!(before, (vec![], vec![]));
}

#[test]
fn seed_demo_refuses_while_serve_holds_the_home_and_writes_nothing() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("demo");
    std::fs::create_dir_all(home.join("data")).unwrap();
    std::fs::write(home.join("data/demo-home"), "demo\n").unwrap();
    let (mut child, _) = serve(&home);
    let refused = seed_demo(&home);
    let second = refused_within(
        assistant(&home)
            .args(["serve", "--listen", "127.0.0.1:0"])
            .env("ASSISTANT_TOKEN", TOKEN),
    );
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(!refused.status.success(), "{refused:?}");
    assert!(refused.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("stop `assistant serve`"),
        "{refused:?}"
    );
    assert_eq!(engine_rows(&home), (vec![], vec![]));
    // A second server on the same home is refused the same way.
    assert!(
        second.contains("stop `assistant serve`"),
        "the second server did not stop with the expected error: {second}"
    );
    // Once the server stopped, the demo home seeds.
    let seeded = seed_demo(&home);
    assert!(seeded.status.success(), "{seeded:?}");
    assert_eq!(engine_rows(&home).0.len(), 3);
    assert!(engine_rows(&home).1.is_empty(), "a demo home holds no card");
}

// Given a demo home holding a queued demonstration run that cannot be claimed (a trigger refuses
//   the queued -> running step)
// When the owner starts `serve`
// Then the server listens and answers /api/v1/health, and the drain, which runs in the
//   background once the listener is bound, reports its failure
#[test]
fn serve_reports_a_failed_drain_at_start_and_serves_anyway() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("demo");
    assert!(seed_demo(&home).status.success());
    {
        let db = rusqlite::Connection::open(home.join("data/engine.db")).unwrap();
        db.execute_batch(
            "INSERT INTO event(admission_id,source_id,event_id,kind,kind_version,trust,occurred,
                               received,admission_sequence,content_hash,payload)
               SELECT 900, source_id, 'stalled', kind, kind_version, trust, occurred, received,
                      900, 'stalled', payload
               FROM event WHERE source_id='demo' ORDER BY admission_id LIMIT 1;
             INSERT INTO run(id,event_admission_id,workflow_id,definition_version,state,
                             admission_sequence,remaining_allowance_ms)
               SELECT 'stalled', 900, workflow_id, definition_version, 'queued', 900, 60000
               FROM run ORDER BY id LIMIT 1;
             CREATE TRIGGER refuse_claim BEFORE UPDATE OF state ON run
               WHEN OLD.state='queued' AND NEW.state='running'
               BEGIN SELECT RAISE(ABORT, 'claim refused'); END;",
        )
        .unwrap();
    }
    let mut child = assistant(&home)
        .args(["serve", "--listen", "127.0.0.1:0"])
        .env("ASSISTANT_TOKEN", TOKEN)
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Read on a thread, so a missing line fails the test after a bound instead of hanging it.
    let (sender, received) = std::sync::mpsc::channel();
    let stderr = child.stderr.take().unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    let next = || {
        received
            .recv_timeout(std::time::Duration::from_secs(20))
            .expect("serve printed a line")
    };
    let address = loop {
        let line = next();
        if let Some(address) = line.strip_prefix("assistant listening on http://") {
            break address.to_owned();
        }
    };
    let health = {
        use std::io::{Read, Write};
        let mut stream = std::net::TcpStream::connect(&address).unwrap();
        write!(
            stream,
            "GET /api/v1/health HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    };
    assert!(health.starts_with("HTTP/1.1 200"), "{health}");
    let reported = std::iter::repeat_with(next)
        .any(|line| line.contains("queued workflow runs could not be drained"));
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(reported);
}

// Given a home whose config/telegram.json opts the owner in and whose secret store holds
//   telegram_bot_token, with ASSISTANT_TELEGRAM_BOT_TOKEN unset and ASSISTANT_TELEGRAM_API
//   pointing at a loopback fake Bot API
// When the owner starts serve
// Then the channel starts with the stored token (the fake Bot API sees it on getUpdates) and no
//   line the server writes on stderr carries it
#[test]
fn serve_reads_the_telegram_bot_token_from_the_secret_store() {
    use std::io::{Read, Write};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    const STORED: &str = "123456:fake-stored-token-NEVER-SHOWN";
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let bot = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_bg = Arc::clone(&stop);
    let (seen_tx, seen_rx) = std::sync::mpsc::channel::<String>();
    let thread = std::thread::spawn(move || {
        while !stop_bg.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
                    let mut buf = [0u8; 4096];
                    let read = stream.read(&mut buf).unwrap_or(0);
                    let request = String::from_utf8_lossy(&buf[..read]);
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
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(_) => break,
            }
        }
    });

    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("telegram");
    let config = home.join("config");
    let key = root.path().join("vault.key");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(
        config.join("telegram.json"),
        json!({
            "owner_user_id": 7,
            "chat_id": 7,
            "notify": {"enabled": true, "max_per_hour": 4},
            "quiet_start": "21:30",
            "quiet_end": "07:15",
            "digest_at": null
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(
        config.join("assistant.json"),
        json!({"auto_tasks": {"per_persona": 2, "total": 5, "per_hour": 9}}).to_string(),
    )
    .unwrap();
    vault_support::install_key(&config, &key, 0x21);
    assistant::secrets::set(&config, "telegram_bot_token", STORED).unwrap();

    let mut child = assistant(&home)
        .args(["serve", "--listen", "127.0.0.1:0"])
        .env("ASSISTANT_TOKEN", TOKEN)
        .env("ASSISTANT_TELEGRAM_API", format!("http://{bot}"))
        .env(assistant::vault::KEY_FILE_ENV, &key)
        .env_remove("ASSISTANT_TELEGRAM_BOT_TOKEN")
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let (sender, received) = std::sync::mpsc::channel();
    let stderr = child.stderr.take().unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    let mut lines = Vec::new();
    let mut channel_started = false;
    while !channel_started {
        let line = received
            .recv_timeout(std::time::Duration::from_secs(20))
            .unwrap_or_else(|_| panic!("serve did not report Telegram; saw: {lines:?}"));
        if line.starts_with("Telegram: ") {
            channel_started = true;
        }
        lines.push(line);
    }
    let request = seen_rx
        .recv_timeout(std::time::Duration::from_secs(20))
        .unwrap_or_else(|_| panic!("the fake Bot API was not called; stderr: {lines:?}"));
    assert!(
        request.contains(&format!("/bot{STORED}/getUpdates")),
        "the stored token is the bot token: {request}"
    );
    child.kill().unwrap();
    child.wait().unwrap();
    stop.store(true, Ordering::Relaxed);
    let _ = thread.join();
    for line in received.try_iter() {
        lines.push(line);
    }
    assert!(
        lines.iter().all(|line| !line.contains(STORED)),
        "the token never appears in the server's output"
    );
}

// `fetch` converts a page in a child started from the running program: without this command a page
// reaches a persona or a workflow flattened, without its headings and links.
#[test]
fn the_program_answers_the_page_converter_command() {
    use std::io::Write as _;
    let mut child = Command::new(BIN)
        .args(["internal-html-convert", "--format", "markdown"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"<h1>Tarif</h1><p><a href=\"https://example.test/a\">12 euros</a></p>")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("# Tarif"), "{text}");
    assert!(
        text.contains("[12 euros](https://example.test/a)"),
        "{text}"
    );
}

// Given the converter command started by hand on more than a page the parent would ever send
// When it reads its input
// Then it refuses instead of holding all of it
#[test]
fn the_converter_command_refuses_an_endless_page() {
    use std::io::Write as _;
    let mut child = Command::new(BIN)
        .args(["internal-html-convert", "--format", "text"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    // The command may stop reading first: a broken pipe is what is expected of it.
    let sent = (0..64).take_while(|_| input.write_all(&[b'a'; 1024 * 1024]).is_ok());
    let sent = sent.count();
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert!(!output.status.success() && output.stdout.is_empty());
    assert!(sent < 64, "it read {sent} MiB");
}

/// A web server on this machine answering every request with one HTML page.
fn html_page() -> String {
    use std::io::Write as _;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
            while lines.next().is_some_and(|l| l.is_ok_and(|l| !l.is_empty())) {}
            let page = "<html><body><h1>Tarif</h1><p>Voir \
                <a href=\"https://example.test/a\">12 euros</a></p></body></html>";
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\n\
                 connection: close\r\n\r\n{page}",
                page.len()
            );
        }
    });
    format!("http://{address}")
}

/// What the test's engine knows of the host that will run the workflow: Budget holds `fetch`.
struct FetchHeld;

impl assistant_engine::ports::actuator::Actuator for FetchHeld {
    type Request = assistant_engine::ports::tools::ToolRequest;
    type Response = assistant_engine::ports::tools::ToolAnswer;
    type Error = assistant_engine::ports::tools::ToolFailure;

    fn effect_class(&self, _: &Self::Request) -> assistant_engine::ports::actuator::EffectClass {
        assistant_engine::ports::actuator::EffectClass::Read
    }

    fn perform(
        &self,
        _: assistant_engine::Permit,
        _: Self::Request,
    ) -> assistant_engine::ports::actuator::ActuatorFuture<'_, Self::Response, Self::Error> {
        unreachable!("this engine only approves the workflow")
    }
}

impl assistant_engine::ports::tools::PersonaTools for FetchHeld {
    fn describe(
        &self,
        _: &str,
        _: &str,
        _: &str,
    ) -> Option<assistant_engine::ports::tools::ToolDescription> {
        Some(Default::default())
    }
}

// Given a home whose Budget holds `fetch`, a written rule naming a server of this machine, and an
//   approved workflow that fetches its page a few seconds from now and keeps the text
// When the real program serves that home until then
// Then the run succeeds and its output keeps the page's heading and link: the program converted
//   the page in a child of itself
#[test]
fn the_served_program_fetches_a_page_as_markdown_for_a_workflow() {
    use withnav_harness::permission::rules::{Effect, RuleOrigin, RuleScope};
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let dirs = assistant::dirs::AssistantDirs::under(&home).unwrap();
    dirs.create().unwrap();
    std::fs::write(
        dirs.models_path(),
        json!({
            "providers": {"mock": {"base_url": "http://127.0.0.1:9/v1",
                "api_key_env": "ASSISTANT_TEST_KEY_NEVER_SET", "headers": {}}},
            "models": {"mock/mock-model": {"provider": "mock", "model": "mock-model",
                "context_window": 128000, "supports_tools": true}}
        })
        .to_string(),
    )
    .unwrap();
    let agent = assistant::profile::AGENT;
    std::fs::write(
        dirs.config_dir.join("config.json"),
        json!({"default_agent": agent, "agents": {agent: {"model": "mock/mock-model"}}})
            .to_string(),
    )
    .unwrap();
    std::fs::create_dir_all(&dirs.personas_dir).unwrap();
    std::fs::write(
        dirs.personas_dir.join("budget.md"),
        "---\ndescription: d\ntools:\n  fetch: true\n---\nYou count.\n",
    )
    .unwrap();
    let page = html_page();
    withnav_harness::permission::store::PermissionStore::open(&dirs.data_dir)
        .unwrap()
        .add(
            "fetch",
            &format!("{page}/*"),
            Effect::Allow,
            RuleScope::Global,
            RuleOrigin::Manual,
        )
        .unwrap();
    let at = (time::OffsetDateTime::now_utc() + time::Duration::seconds(6))
        .replace_nanosecond(0)
        .unwrap()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap();
    let workflow = json!({
        "lang": 1, "kind": "workflow", "id": "tarif", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "clock.once@1", "at": at}], "limits": {"allowance_s": 60},
        "outputs": {"body": {"type": "string"}},
        "steps": [
            {"id": "page", "tool": {"native": "fetch", "arguments": {"url": format!("'{page}/'")},
                "text": {"max_bytes": 1000, "too_long": "refuse"}}},
            {"id": "say", "output": {"body": "page.text"}}
        ]
    });
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let engine = assistant_engine::Engine::open(dirs.data_dir.join("engine.db")).unwrap();
        engine.set_personas(["coordinator", "budget"]);
        engine.set_tools(std::sync::Arc::new(FetchHeld));
        let proposed = engine
            .propose_workflow(serde_json::to_vec(&workflow).unwrap())
            .await
            .unwrap();
        let assistant_engine::Proposal::Proposed { card, .. } = proposed else {
            panic!("refused: {proposed:?}");
        };
        let surface = assistant_engine::cards::Surface::Web;
        engine
            .answer_card(&card.id, &card.binding, "approve", surface)
            .await
            .unwrap();
        engine.close();
    });
    let (mut child, _) = serve(&home);
    let started = std::time::Instant::now();
    let read = || {
        let db = rusqlite::Connection::open_with_flags(
            home.join("data/engine.db"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .ok()?;
        db.query_row(
            "SELECT r.state, COALESCE((SELECT value FROM output WHERE run_id=r.id), ''),
                COALESCE((SELECT outcome FROM effect WHERE run_id=r.id), '')
             FROM run r WHERE r.finished_at IS NOT NULL",
            [],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            },
        )
        .ok()
    };
    let ended = loop {
        if let Some(ended) = read() {
            break Some(ended);
        }
        if started.elapsed() > std::time::Duration::from_secs(40) {
            break None;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    };
    child.kill().unwrap();
    child.wait().unwrap();
    let (state, body, outcome) = ended.expect("the run ended");
    assert_eq!(state, "succeeded", "{outcome}");
    let body: String = serde_json::from_str(&body).unwrap();
    assert!(body.contains("# Tarif"), "{body}");
    assert!(
        body.contains("[12 euros](https://example.test/a)"),
        "{body}"
    );
}
