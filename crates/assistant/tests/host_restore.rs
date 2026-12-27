//! `bosco restore <dir> --home <new home>` and a restored home that starts without
//! repeating work: refused destinations and manifests, checksum verification, modes, and the
//! engine/host behaviour after a backup is restored into a fresh home.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use assistant::grants::Presence;
use assistant::pairing::PairingStore;
use assistant::persona_host::PersonaHost;
use assistant::web::{HostConfig, HostState, router};
use assistant::{AssistantDirs, profile};
use assistant_api::web::{CardQuery, RunQuery};
use assistant_engine::cards::Surface;
use assistant_engine::{CardAnswered, Engine, Finish, NewTask, NoteSubmitted, Proposal};
use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use axum::response::Response;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tower::ServiceExt;
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, ResponseTemplate};

#[path = "support/clock.rs"]
mod clock;
use clock::HandClock;

const BIN: &str = env!("CARGO_BIN_EXE_bosco");
const TOKEN: &str = "0123456789abcdef0123456789abcdef";
const ORIGIN: &str = "http://127.0.0.1:8711";
const BOT_TOKEN: &str = "123456:fake-bot-token-never-shown";
const OWNER_ID: i64 = 4242;

fn assistant(home: &Path) -> Command {
    let mut command = Command::new(BIN);
    command.arg("--home").arg(home).env_remove("BOSCO_HOME");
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

fn backup(home: &Path, target: &Path) -> Output {
    assistant(home).arg("backup").arg(target).output().unwrap()
}

fn restore(backup_dir: &Path, home: &Path) -> Output {
    Command::new(BIN)
        .arg("restore")
        .arg(backup_dir)
        .arg("--home")
        .arg(home)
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

fn make_db(path: &Path, table: &str, value: &str, user_version: i64) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    let db = rusqlite::Connection::open(path).unwrap();
    db.busy_timeout(Duration::from_secs(5)).unwrap();
    db.pragma_update(None, "journal_mode", "WAL").unwrap();
    db.pragma_update(None, "user_version", user_version)
        .unwrap();
    db.execute_batch(&format!("CREATE TABLE {table}(value TEXT NOT NULL);"))
        .unwrap();
    db.execute(&format!("INSERT INTO {table}(value) VALUES (?1)"), [value])
        .unwrap();
}

fn read_rows(path: &Path, table: &str) -> Vec<String> {
    let db = rusqlite::Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .unwrap();
    let mut statement = db
        .prepare(&format!("SELECT value FROM {table} ORDER BY value"))
        .unwrap();
    statement
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn manifest_files(backup_dir: &Path) -> BTreeMap<String, (u64, String)> {
    let manifest: Value =
        serde_json::from_slice(&std::fs::read(backup_dir.join("manifest.json")).unwrap()).unwrap();
    manifest["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| {
            (
                entry["path"].as_str().unwrap().to_owned(),
                (
                    entry["size"].as_u64().unwrap(),
                    entry["sha256"].as_str().unwrap().to_owned(),
                ),
            )
        })
        .collect()
}

fn instant(utc: &str) -> SystemTime {
    time::OffsetDateTime::parse(utc, &time::format_description::well_known::Rfc3339)
        .unwrap()
        .into()
}

fn now_ms() -> i64 {
    i64::try_from(time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000).unwrap()
}

async fn json_body(response: Response) -> Value {
    serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap()
}

async fn get_json(app: &Router, path: &str, cookie: &str) -> Value {
    let response = app
        .clone()
        .oneshot(
            Request::get(path)
                .header("cookie", cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK, "{path}");
    json_body(response).await
}

async fn owner_post(app: &Router, path: &str, cookie: &str, body: &Value) -> Response {
    app.clone()
        .oneshot(
            Request::post(path)
                .header("cookie", cookie)
                .header("x-assistant-request", "1")
                .header("origin", ORIGIN)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap()
}

#[test]
fn restore_refuses_a_non_empty_home_and_accepts_an_empty_one() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    write_file(&source.join("config/models.json"), b"{}", 0o644);
    let backup_dir = root.path().join("backup");
    let output = backup(&source, &backup_dir);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let occupied = root.path().join("occupied-home");
    write_file(&occupied.join("keep.txt"), b"keep", 0o600);
    let output = restore(&backup_dir, &occupied);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("not empty"), "{stderr}");
    assert_eq!(std::fs::read(occupied.join("keep.txt")).unwrap(), b"keep");
    assert!(!occupied.join("config/models.json").exists());

    let empty = root.path().join("empty-home");
    std::fs::create_dir(&empty).unwrap();
    let output = restore(&backup_dir, &empty);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        std::fs::read(empty.join("config/models.json")).unwrap(),
        b"{}"
    );
}

#[test]
fn restore_refuses_a_tampered_file_naming_it_before_writing() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    let original = b"{\"models\":[]}";
    write_file(&source.join("config/models.json"), original, 0o644);
    let backup_dir = root.path().join("backup");
    let output = backup(&source, &backup_dir);
    assert!(output.status.success());

    // Same size as the manifest entry: only the SHA-256 catches the change.
    let tampered = root.path().join("tampered.json");
    write_file(
        &source.join("config/models.json"),
        b"{\"nodels\":[]}",
        0o644,
    );
    let output = backup(&source, &tampered);
    assert!(output.status.success());
    std::fs::rename(
        tampered.join("config/models.json"),
        backup_dir.join("config/models.json"),
    )
    .unwrap();

    let home = root.path().join("fresh-home");
    let output = restore(&backup_dir, &home);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("config/models.json"), "{stderr}");
    assert!(
        stderr.contains("sha256") || stderr.contains("checksum"),
        "{stderr}"
    );
    assert!(!home.exists(), "nothing is written before verification");
}

#[test]
fn restore_refuses_a_backup_of_another_schema() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    write_file(&source.join("config/models.json"), b"{}", 0o644);
    let backup_dir = root.path().join("backup");
    let output = backup(&source, &backup_dir);
    assert!(output.status.success());
    let manifest_path = backup_dir.join("manifest.json");
    let mut manifest: Value =
        serde_json::from_slice(&std::fs::read(&manifest_path).unwrap()).unwrap();
    manifest["engine_schema_version"] = json!(7);
    std::fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();

    let home = root.path().join("fresh-home");
    let output = restore(&backup_dir, &home);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("restore it with Bosco"), "{stderr}");
    assert!(stderr.contains("schema"), "{stderr}");
    assert!(!home.exists());
}

// Given a persona's folder holding a script its owner may run
// When the home is backed up and restored
// Then the script can still be run, by its owner only
#[cfg(unix)]
#[test]
fn a_restored_script_can_still_be_run() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    write_file(&source.join("personas/ops/check.sh"), b"#!/bin/sh\n", 0o755);
    let backup_dir = root.path().join("backup");
    assert!(backup(&source, &backup_dir).status.success());
    let home = root.path().join("restored");
    let output = restore(&backup_dir, &home);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    for script in [
        backup_dir.join("personas/ops/check.sh"),
        home.join("personas/ops/check.sh"),
    ] {
        let mode = std::fs::metadata(&script).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700, "{}", script.display());
    }
}

// Given a backup whose permission database was damaged and is no database any more
// When it is restored
// Then the rest of the home is back, and that file as it was
#[test]
fn a_damaged_permission_database_does_not_cost_the_restore() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    write_file(&source.join("data/withnav.db"), &[7; 8192], 0o600);
    make_db(
        &source.join("data/engine.db"),
        "rows",
        "engine-row",
        assistant_engine::SCHEMA_VERSION,
    );
    let backup_dir = root.path().join("backup");
    assert!(backup(&source, &backup_dir).status.success());
    let home = root.path().join("restored");
    let output = restore(&backup_dir, &home);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let engine = home.join("data/engine.db");
    assert_eq!(read_rows(&engine, "rows"), ["engine-row"]);
    assert_eq!(
        std::fs::read(home.join("data/withnav.db")).unwrap(),
        [7; 8192]
    );
}

// Given a backup read from a read-only disc, which shows every file as readable by all and writable
//   by nobody
// When it is restored
// Then the home is complete, Bosco can write every file of it, and nobody else can read one
#[cfg(unix)]
#[test]
fn a_write_protected_backup_is_restored() {
    use std::os::unix::fs::PermissionsExt;
    use withnav_harness::permission::store::PermissionStore;
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    write_file(&source.join("config/auth.json"), b"{}", 0o600);
    write_file(&source.join("personas/ops/check.sh"), b"#!/bin/sh\n", 0o755);
    PermissionStore::open(source.join("data")).unwrap();
    let backup_dir = root.path().join("backup");
    assert!(backup(&source, &backup_dir).status.success());
    let mut files: Vec<String> = manifest_files(&backup_dir).into_keys().collect();
    files.sort();
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    for file in &files {
        let path = backup_dir.join(file);
        let shown = if file.ends_with(".sh") { 0o555 } else { 0o444 };
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(shown)).unwrap();
    }

    let home = root.path().join("restored");
    let output = restore(&backup_dir, &home);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    for file in &files {
        let expected = if file.ends_with(".sh") { 0o700 } else { 0o600 };
        assert_eq!(mode(&home.join(file)), expected, "{file}");
    }
}

#[test]
fn restore_copies_the_home_with_private_modes_and_prints_the_next_steps() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    write_file(
        &source.join("config/auth.json"),
        b"{\"providers\":{\"mock\":{\"api_key\":\"secret\"}}}",
        0o600,
    );
    write_file(
        &source.join("config/models.json"),
        b"{\"models\":[]}",
        0o644,
    );
    write_file(
        &source.join("data/credentials/secrets.json"),
        b"{\"version\":1,\"secrets\":[]}",
        0o600,
    );
    write_file(
        &source.join("config/secrets.vault"),
        b"{\"version\":1,\"key_id\":\"00\",\"check\":{},\"secrets\":{}}",
        0o600,
    );
    write_file(
        &source.join("data/telegram-state.json"),
        b"{\"offset\":7}",
        0o600,
    );
    write_file(
        &source.join("data/workspace/notes/todo.md"),
        b"buy milk\n",
        0o644,
    );
    write_file(
        &source.join("personas/coordinator/notes.md"),
        b"persona note\n",
        0o600,
    );
    make_db(
        &source.join("data/engine.db"),
        "rows",
        "engine-row",
        assistant_engine::SCHEMA_VERSION,
    );
    make_db(&source.join("data/browser.db"), "rows", "browser-row", 0);
    make_db(
        &source.join("data/personas/coordinator.db"),
        "rows",
        "persona-row",
        0,
    );

    let backup_dir = root.path().join("backup");
    let output = backup(&source, &backup_dir);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    // The backup directory holds exactly what its manifest names besides manifest.json.
    let files = manifest_files(&backup_dir);
    for (relative, (size, sha256)) in &files {
        let bytes = std::fs::read(backup_dir.join(relative)).unwrap();
        assert_eq!(bytes.len() as u64, *size);
        assert_eq!(sha256_hex(&bytes), *sha256);
    }

    let home = root.path().join("restored");
    let output = restore(&backup_dir, &home);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("BOSCO_TOKEN"), "{stdout}");
    assert!(stdout.contains("provider"), "{stdout}");
    assert!(stdout.contains("auth.json"), "{stdout}");
    assert!(stdout.contains("BOSCO_TELEGRAM_BOT_TOKEN"), "{stdout}");
    assert!(stdout.contains("telegram_bot_token"), "{stdout}");
    assert!(stdout.contains("secrets vault key"), "{stdout}");
    assert!(stdout.contains("backup never carries it"), "{stdout}");
    assert!(
        stdout.contains(&format!("bosco --home {} serve", home.display())),
        "{stdout}"
    );

    for relative in files.keys() {
        assert!(home.join(relative).is_file(), "{relative} was not restored");
    }
    assert_eq!(
        std::fs::read(home.join("config/models.json")).unwrap(),
        b"{\"models\":[]}"
    );
    assert_eq!(
        read_rows(&home.join("data/engine.db"), "rows"),
        ["engine-row"]
    );
    assert_eq!(
        read_rows(&home.join("data/browser.db"), "rows"),
        ["browser-row"]
    );
    assert_eq!(
        read_rows(&home.join("data/personas/coordinator.db"), "rows"),
        ["persona-row"]
    );
    let engine = rusqlite::Connection::open_with_flags(
        home.join("data/engine.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .unwrap();
    let version: i64 = engine
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, assistant_engine::SCHEMA_VERSION);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        for directory in [
            home.clone(),
            home.join("config"),
            home.join("data"),
            home.join("data/personas"),
            home.join("data/workspace"),
            home.join("data/workspace/notes"),
            home.join("personas"),
            home.join("personas/coordinator"),
        ] {
            assert_eq!(mode(&directory), 0o700, "{}", directory.display());
        }
        for secret in [
            home.join("config/auth.json"),
            home.join("config/secrets.vault"),
            home.join("data/credentials/secrets.json"),
            home.join("data/engine.db"),
            home.join("data/browser.db"),
            home.join("data/personas/coordinator.db"),
        ] {
            assert_eq!(mode(&secret), 0o600, "{}", secret.display());
        }
        assert_eq!(mode(&home.join("config/models.json")), 0o600);
        assert_eq!(mode(&home.join("data/workspace/notes/todo.md")), 0o600);
    }
}

// Given a home with a paired browser, a browser disconnected after the backup and a pending link,
//   and another table in the same database
// When the backup is restored
// Then no browser is signed in and no link works, the rest of that database is kept, the command
//   says so, and a new link works
#[test]
fn a_restored_home_keeps_no_browser_and_no_pending_link() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    std::fs::create_dir_all(source.join("data")).unwrap();
    make_db(
        &source.join("data/engine.db"),
        "rows",
        "engine-row",
        assistant_engine::SCHEMA_VERSION,
    );
    make_db(&source.join("data/browser.db"), "rows", "kept-row", 0);
    let now = now_ms();
    let mut store = PairingStore::open(&source.join("data/browser.db")).unwrap();
    let mut signed_in = || {
        let code = store.mint_code(now).unwrap();
        store.exchange(&code, now).unwrap().unwrap().0
    };
    let (paired, lost) = (signed_in(), signed_in());
    let link = store.mint_code(now).unwrap();
    let backup_dir = root.path().join("backup");
    assert!(backup(&source, &backup_dir).status.success());
    store.revoke(&lost).unwrap();

    let home = root.path().join("restored");
    let output = restore(&backup_dir, &home);
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(output.status.success(), "{stdout}");
    assert!(stdout.contains("every browser is signed out"), "{stdout}");
    let database = home.join("data/browser.db");
    let mut restored = PairingStore::open(&database).unwrap();
    assert!(!restored.session_valid(&paired, now).unwrap());
    assert!(!restored.session_valid(&lost, now).unwrap());
    assert!(restored.exchange(&link, now).unwrap().is_none());
    assert_eq!(read_rows(&database, "rows"), ["kept-row"]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&database).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    let code = restored.mint_code(now).unwrap();
    assert!(restored.exchange(&code, now).unwrap().is_some());
    // The source home is untouched.
    assert!(store.session_valid(&paired, now).unwrap());
}

#[test]
fn restore_drops_moved_persona_folder_overrides_so_the_new_home_uses_defaults() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    let external_roots = root.path().join("external-roots");
    let external_defs = root.path().join("external-defs");
    write_file(
        &source.join("config/bosco.json"),
        json!({
            "personas_dir": external_defs,
            "persona_roots": external_roots,
            "auto_tasks": {"per_hour": 3}
        })
        .to_string()
        .as_bytes(),
        0o644,
    );
    write_file(
        &external_roots.join("budget/notes.md"),
        b"root note\n",
        0o600,
    );
    write_file(
        &external_defs.join("budget.md"),
        b"---\ndescription: \"Budget\"\naccess: full\ntools: {}\nmemory: false\n---\nBudget.\n",
        0o600,
    );
    let backup_dir = root.path().join("backup");
    let output = backup(&source, &backup_dir);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let files = manifest_files(&backup_dir);
    assert!(files.contains_key("personas/budget/notes.md"));
    assert!(files.contains_key("config/personas/budget.md"));

    let home = root.path().join("restored");
    let output = restore(&backup_dir, &home);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        std::fs::read(home.join("personas/budget/notes.md")).unwrap(),
        b"root note\n"
    );
    assert!(home.join("config/personas/budget.md").is_file());
    let settings: Value =
        serde_json::from_slice(&std::fs::read(home.join("config/bosco.json")).unwrap()).unwrap();
    assert!(
        settings.get("persona_roots").is_none() && settings.get("personas_dir").is_none(),
        "{settings}"
    );
    assert_eq!(settings["auto_tasks"]["per_hour"], 3);
    let configured = AssistantDirs::under(&home).unwrap().configured().unwrap();
    assert_eq!(configured.persona_roots, home.join("personas"));
    assert_eq!(configured.personas_dir, home.join("config/personas"));
}

fn cron_definition() -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": "cron-recovery", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "clock.cron@1", "expression": "*/5 * * * *",
                       "timezone": "UTC", "catch_up": "once"}],
        "limits": {"allowance_s": 60},
        "outputs": {"ran": {"type": "boolean"}},
        "steps": [{"id": "mark", "output": {"ran": "True"}}]
    })
}

fn seen_definition() -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": "seen-key", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}],
        "limits": {"allowance_s": 60},
        "outputs": {"added": {"type": "boolean"}},
        "steps": [
            {"id": "remember", "seen": {
                "set": "offers", "key": "event.payload.text", "mode": "add"
            }},
            {"id": "out", "output": {"added": "remember.added"}}
        ]
    })
}

fn ask_definition() -> Value {
    json!({
        "lang": 1, "kind": "workflow", "id": "owner-question", "persona": "budget",
        "mode": "parallel", "sensitivity": "private", "inputs": [],
        "subscribe": [{"event": "owner.note@1"}],
        "limits": {"allowance_s": 60},
        "outputs": {"chosen": {"type": "boolean"}},
        "steps": [
            {"id": "which", "ask": {
                "context": "event.payload.text",
                "options": ["keep", "drop"],
                "on_answer": {
                    "keep": [{"id": "kept", "output": {"chosen": "True"}}],
                    "drop": [{"id": "dropped", "output": {"chosen": "False"}}]
                },
                "on_refused": [{"id": "refused", "output": {"chosen": "False"}}]
            }}
        ]
    })
}

async fn approve(engine: &Engine, definition: Value) {
    let Proposal::Proposed { card, .. } = engine
        .propose_workflow(serde_json::to_vec(&definition).unwrap())
        .await
        .unwrap()
    else {
        panic!("workflow was refused");
    };
    assert!(matches!(
        engine
            .answer_card(&card.id, &card.binding, "approve", Surface::Web)
            .await
            .unwrap(),
        CardAnswered::Answered(_)
    ));
}

/// A fake Bot API: `getUpdates` returns whatever `queue` holds, whatever offset is asked.
struct FakeBot {
    server: MockServer,
    updates: Arc<Mutex<Vec<Value>>>,
}

impl FakeBot {
    async fn start() -> Self {
        let server = MockServer::start().await;
        let updates: Arc<Mutex<Vec<Value>>> = Arc::default();
        let listed = Arc::clone(&updates);
        Mock::given(method("POST"))
            .respond_with(move |request: &wiremock::Request| {
                if request.url.path().ends_with("/getUpdates") {
                    ResponseTemplate::new(200)
                        .set_body_json(json!({"ok": true, "result": *listed.lock().unwrap()}))
                } else {
                    ResponseTemplate::new(200).set_body_json(json!({"ok": true, "result": {}}))
                }
            })
            .mount(&server)
            .await;
        Self { server, updates }
    }

    fn queue(&self, updates: Vec<Value>) {
        *self.updates.lock().unwrap() = updates;
    }

    async fn offsets(&self) -> Vec<Value> {
        self.server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|request| request.url.path().ends_with("/getUpdates"))
            .map(|request| {
                serde_json::from_slice::<Value>(&request.body).unwrap()["offset"].clone()
            })
            .collect()
    }

    async fn sent(&self) -> Vec<String> {
        self.server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|request| request.url.path().ends_with("/sendMessage"))
            .map(|request| {
                serde_json::from_slice::<Value>(&request.body).unwrap()["text"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect()
    }
}

fn owner_update(id: i64, text: &str) -> Value {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    json!({
        "update_id": id,
        "message": {
            "message_id": id, "date": now, "text": text,
            "from": {"id": OWNER_ID, "is_bot": false, "first_name": "x"},
            "chat": {"id": OWNER_ID, "type": "private"}
        }
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restored_home_starts_without_doing_work_twice() {
    let root = tempfile::tempdir().unwrap();
    let source_home = root.path().join("source-home");
    let dirs = AssistantDirs::under(&source_home).unwrap();
    dirs.create().unwrap();
    std::fs::write(
        dirs.models_path(),
        json!({
            "providers": {"mock": {
                "base_url": "http://127.0.0.1:9/v1",
                "api_key_env": "BOSCO_TEST_KEY_NEVER_SET",
                "headers": {},
                "connect_timeout_ms": 2000,
                "request_timeout_ms": 20000
            }},
            "models": {"mock/mock-model": {
                "provider": "mock", "model": "mock-model",
                "reasoning_history": "preserve", "context_window": 128000,
                "supports_tools": true
            }}
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(
        dirs.config_dir.join("config.json"),
        json!({
            "default_agent": profile::AGENT,
            "agents": {profile::AGENT: {"model": "mock/mock-model"}}
        })
        .to_string(),
    )
    .unwrap();
    write_file(
        &dirs.config_dir.join("auth.json"),
        b"{\"providers\":{\"mock\":{\"api_key\":\"test-key\"}}}",
        0o600,
    );
    write_file(
        &dirs.config_dir.join("telegram.json"),
        json!({"owner_user_id": OWNER_ID, "chat_id": OWNER_ID})
            .to_string()
            .as_bytes(),
        0o600,
    );
    write_file(
        &dirs.data_dir.join("telegram-state.json"),
        b"{\"offset\":100}",
        0o600,
    );

    let t0 = instant("2026-12-09T09:00:00Z");
    let clock = Arc::new(HandClock::new(t0));
    let engine = Engine::open_with_clock(dirs.engine_db(), clock.clone()).unwrap();
    engine.set_personas(["coordinator", "budget", "ops", "shopper"]);

    // An approved cron workflow that already ran at 09:05.
    approve(&engine, cron_definition()).await;
    clock.advance(Duration::from_secs(300));
    assert_eq!(engine.wake_due_crons().await.unwrap(), 1);
    let cron_runs = |engine: &Engine| -> Vec<String> {
        let mut times: Vec<String> = engine
            .runs(&RunQuery {
                workflow: Some("cron-recovery".into()),
                ..RunQuery::default()
            })
            .unwrap()
            .items
            .into_iter()
            .filter_map(|run| run.occurred_at)
            .collect();
        times.sort();
        times
    };
    assert_eq!(cron_runs(&engine), ["2026-12-09T09:05:00Z"]);

    // A seen key recorded by an owner's note.
    approve(&engine, seen_definition()).await;
    let NoteSubmitted::Started(seen_note) = engine
        .run_owner_note("seen-key", "R-SEEN", "https://offer.example/1", None)
        .await
        .unwrap()
    else {
        panic!("the seen workflow did not start");
    };
    assert_eq!(seen_note.state.as_deref(), Some("succeeded"));

    // A pending ask card.
    approve(&engine, ask_definition()).await;
    let NoteSubmitted::Started(ask_note) = engine
        .run_owner_note("owner-question", "R-ASK", "On garde cette offre ?", None)
        .await
        .unwrap()
    else {
        panic!("the ask workflow did not start");
    };
    assert_eq!(ask_note.state.as_deref(), Some("waiting"));
    let pending = engine
        .cards(&CardQuery {
            state: Some("pending".into()),
            ..CardQuery::default()
        })
        .unwrap()
        .items;
    let ask_card = pending
        .into_iter()
        .find(|card| {
            matches!(
                &card.subject,
                assistant_api::web::CardSubject::Step { run_id, .. }
                    if run_id == &ask_note.run_id
            )
        })
        .expect("the ask step has a pending card");
    let ask_card_id = ask_card.id.clone();
    let ask_binding = ask_card.binding.clone();

    // A done task.
    let created = engine
        .create_owner_task(
            NewTask {
                title: "Tâche déjà faite".into(),
                description: "Rien à refaire".into(),
                category: "maisons".into(),
                due_at: None,
                assignee: "owner".into(),
                result_request: false,
            },
            t0,
        )
        .await
        .unwrap();
    let done_task_id = created.item.id.clone();
    let Finish::Done(done) = engine
        .finish_task_as_owner(&done_task_id, created.item.revision)
        .await
        .unwrap()
    else {
        panic!("the task was not finished");
    };
    assert_eq!(done.item.state, "done");

    engine.close();

    let backup_dir = root.path().join("backup");
    let output = backup(&source_home, &backup_dir);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let restored_home = root.path().join("restored-home");
    let output = restore(&backup_dir, &restored_home);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    // Start a host on the restored home with a clock at the already-run occurrence.
    let restored_dirs = AssistantDirs::under(&restored_home)
        .unwrap()
        .configured()
        .unwrap();
    let restored_clock = Arc::new(HandClock::new(instant("2026-12-09T09:05:00Z")));
    let engine =
        Engine::open_with_clock(restored_dirs.engine_db(), restored_clock.clone()).unwrap();
    let personas = PersonaHost::start(&restored_dirs, None, &engine, Presence::Owner).unwrap();
    let config = HostConfig {
        listen: "127.0.0.1:8711".parse().unwrap(),
        public_origin: None,
    };
    let state = HostState::new(
        engine.clone(),
        restored_dirs.browser_db(),
        TOKEN.into(),
        &config,
    )
    .unwrap();
    let app = router(state);
    let code = PairingStore::open(&restored_dirs.browser_db())
        .unwrap()
        .mint_code(now_ms())
        .unwrap();
    let paired = app
        .clone()
        .oneshot(
            Request::post("/api/v1/pair/exchange")
                .header("origin", ORIGIN)
                .body(Body::from(json!({"code": code}).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(paired.status(), StatusCode::NO_CONTENT);
    let cookie = paired.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split_once("; ")
        .unwrap()
        .0
        .to_owned();

    // The already-admitted occurrence is not admitted again; a later one is.
    assert_eq!(engine.wake_due_crons().await.unwrap(), 0);
    assert_eq!(cron_runs(&engine), ["2026-12-09T09:05:00Z"]);

    // The seen key is still remembered.
    let workflow = get_json(&app, "/api/v1/workflows/seen-key", &cookie).await;
    assert_eq!(
        workflow["seen"],
        json!([{"set": "offers", "count": 1, "last_key": "https://offer.example/1"}])
    );

    // The ask card is still pending and answerable through the owner route.
    let cards = get_json(&app, "/api/v1/cards?state=pending", &cookie).await;
    let card = cards["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|card| card["id"] == ask_card_id.as_str())
        .expect("the ask card is still pending");
    assert_eq!(card["binding"], json!(ask_binding));
    assert_eq!(card["state"], "pending");
    let answered = owner_post(
        &app,
        &format!("/api/v1/cards/{ask_card_id}/answer"),
        &cookie,
        &json!({"option": "keep", "binding": ask_binding}),
    )
    .await;
    assert_eq!(answered.status(), StatusCode::OK);
    assert_eq!(json_body(answered).await["state"], "approved");
    assert_eq!(engine.drain_runs().await.unwrap(), 1);
    let run = engine.run(&ask_note.run_id).unwrap().unwrap();
    assert_eq!(run.item.state, "succeeded");
    assert!(
        run.outputs
            .iter()
            .any(|output| output.name == "chosen" && output.value == json!(true))
    );

    // The done task is still done.
    let task = get_json(&app, &format!("/api/v1/tasks/{done_task_id}"), &cookie).await;
    assert_eq!(task["state"], "done");
    assert_eq!(task["title"], "Tâche déjà faite");

    // The Telegram channel starts from the restored offset and ignores what is below it.
    let bot = FakeBot::start().await;
    bot.queue(vec![owner_update(90, "Ancien message")]);
    let channel = personas
        .telegram_at(Some(BOT_TOKEN.into()), &bot.server.uri(), Duration::ZERO)
        .unwrap()
        .expect("telegram.json opts in");
    assert_eq!(channel.poll_once().await.unwrap(), 0);
    assert_eq!(bot.offsets().await, [json!(100)]);
    assert!(bot.sent().await.is_empty());
    let state: Value = serde_json::from_slice(
        &std::fs::read(restored_dirs.data_dir.join("telegram-state.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(state["offset"], 100);

    restored_clock.advance(Duration::from_secs(300));
    assert_eq!(engine.wake_due_crons().await.unwrap(), 1);
    assert_eq!(
        cron_runs(&engine),
        ["2026-12-09T09:05:00Z", "2026-12-09T09:10:00Z"]
    );

    drop(channel);
    drop(app);
    personas.close().await;
    engine.close();
}
