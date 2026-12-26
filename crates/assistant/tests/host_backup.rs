//! `bosco backup <dir>`: a consistent, private copy of a home, with its manifest.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::{Command, Output};
use std::time::Duration;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const BIN: &str = env!("CARGO_BIN_EXE_bosco");

fn assistant(home: &Path) -> Command {
    let mut command = Command::new(BIN);
    command.arg("--home").arg(home).env_remove("BOSCO_HOME");
    // Keep key lookup away from the user's real configuration directory.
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

/// Fills a home with the sample tasks and workflows.
fn seed(home: &Path) {
    std::fs::create_dir_all(home.join("data")).unwrap();
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(assistant_engine::test_support::sample::seed(
            &home.join("data/engine.db"),
            std::time::SystemTime::now(),
        ))
        .unwrap();
}

fn backup(home: &Path, target: &Path) -> Output {
    assistant(home).arg("backup").arg(target).output().unwrap()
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

/// Checks every manifest entry against the copied file and returns `path -> (size, sha256)`.
fn verify_manifest(
    target: &Path,
    engine_schema_version: Option<i64>,
) -> BTreeMap<String, (u64, String)> {
    let manifest: Value =
        serde_json::from_slice(&std::fs::read(target.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["live"], json!(true));
    assert_eq!(
        manifest["assistant_version"],
        json!(env!("CARGO_PKG_VERSION"))
    );
    assert_eq!(
        manifest["engine_schema_version"],
        json!(engine_schema_version)
    );
    let created = manifest["created_at"].as_str().unwrap();
    assert!(created.contains('T') && created.ends_with('Z'), "{created}");
    assert_eq!(
        manifest["note"],
        json!("a backup taken while the host runs may miss the last seconds of a JSON state file")
    );
    let mut files = BTreeMap::new();
    for entry in manifest["files"].as_array().unwrap() {
        let path = entry["path"].as_str().unwrap().to_owned();
        let size = entry["size"].as_u64().unwrap();
        let sha256 = entry["sha256"].as_str().unwrap().to_owned();
        assert!(!path.starts_with('/'), "{path}");
        assert_ne!(path, "manifest.json");
        assert!(
            files.insert(path.clone(), (size, sha256)).is_none(),
            "{path}"
        );
    }
    for (relative, (size, sha256)) in &files {
        let bytes = std::fs::read(target.join(relative))
            .unwrap_or_else(|error| panic!("{relative}: {error}"));
        assert_eq!(bytes.len() as u64, *size, "{relative}");
        assert_eq!(sha256_hex(&bytes), *sha256, "{relative}");
    }
    files
}

#[test]
fn backup_copies_databases_state_and_persona_roots_into_a_private_directory() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    seed(&home);

    write_file(&home.join("config/auth.json"), b"{\"providers\":{}}", 0o600);
    write_file(
        &home.join("config/secrets.vault"),
        b"{\"version\":1,\"key_id\":\"00\",\"check\":{},\"secrets\":{}}",
        0o600,
    );
    write_file(&home.join("config/models.json"), b"{\"models\":[]}", 0o644);
    write_file(
        &home.join("data/credentials/secrets.json"),
        b"{\"version\":1,\"secrets\":[]}",
        0o600,
    );
    write_file(
        &home.join("data/telegram-state.json"),
        b"{\"offset\":42}",
        0o600,
    );
    write_file(
        &home.join("data/workspace/notes/todo.md"),
        b"buy milk\n",
        0o644,
    );
    write_file(
        &home.join("personas/coordinator/notes.md"),
        b"persona note\n",
        0o600,
    );
    make_db(&home.join("data/withnav.db"), "rules", "allow-bash", 0);
    make_db(
        &home.join("data/personas/coordinator.db"),
        "events",
        "persona-event",
        0,
    );
    make_db(
        &home.join("data/browser.db"),
        "sessions",
        "browser-session",
        0,
    );
    make_db(
        &home.join("data/assistant.db"),
        "sessions",
        "session-one",
        0,
    );
    make_db(&home.join("data/extra.db"), "things", "extra-row", 0);

    // Everything below is a lock, marker, backup copy, SQLite sidecar or socket and is
    // skipped rather than backed up.
    std::fs::write(home.join("data/engine.db.lock"), b"lock").unwrap();
    std::fs::write(
        home.join("data/engine.db.migration-in-progress"),
        b"from=1\nto=2\n",
    )
    .unwrap();
    std::fs::write(
        home.join("data/engine.db.pre-migration-22-to-23.db"),
        b"old",
    )
    .unwrap();
    std::fs::write(
        home.join("data/assistant.db.safety-before-upgrade.db"),
        b"safety",
    )
    .unwrap();
    std::fs::write(home.join("data/ghost.db-wal"), b"wal").unwrap();
    std::fs::write(home.join("data/ghost.db-shm"), b"shm").unwrap();
    std::fs::write(home.join("data/ghost.db-journal"), b"journal").unwrap();
    #[cfg(unix)]
    let _socket = std::os::unix::net::UnixListener::bind(home.join("data/agent.sock")).unwrap();

    let target = root.path().join("backup-one");
    let output = backup(&home, &target);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains(target.to_str().unwrap()), "{stdout}");
    assert!(stdout.contains("databases: 6"), "{stdout}");

    let files = verify_manifest(&target, Some(assistant_engine::latest_schema_version()));
    let mut expected = vec![
        "config/auth.json",
        "config/secrets.vault",
        "config/models.json",
        "data/assistant.db",
        "data/browser.db",
        "data/credentials/secrets.json",
        "data/engine.db",
        "data/extra.db",
        "data/personas/coordinator.db",
        "data/telegram-state.json",
        "data/withnav.db",
        "data/workspace/notes/todo.md",
        "personas/coordinator/notes.md",
    ];
    expected.sort();
    let mut actual: Vec<String> = files.keys().cloned().collect();
    actual.sort();
    assert_eq!(actual, expected);
    assert!(
        stdout.contains(&format!("files: {}", files.len())),
        "{stdout}"
    );

    assert_eq!(
        read_rows(&target.join("data/withnav.db"), "rules"),
        ["allow-bash"]
    );
    assert_eq!(
        read_rows(&target.join("data/personas/coordinator.db"), "events"),
        ["persona-event"]
    );
    assert_eq!(
        read_rows(&target.join("data/browser.db"), "sessions"),
        ["browser-session"]
    );
    assert_eq!(
        read_rows(&target.join("data/assistant.db"), "sessions"),
        ["session-one"]
    );
    assert_eq!(
        read_rows(&target.join("data/extra.db"), "things"),
        ["extra-row"]
    );
    let engine = rusqlite::Connection::open_with_flags(
        target.join("data/engine.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .unwrap();
    let version: i64 = engine
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, assistant_engine::latest_schema_version());
    let demo_tasks: i64 = engine
        .query_row(
            "SELECT count(*) FROM task WHERE id = 'demo-task-edf'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(demo_tasks, 1);

    for skipped in [
        "data/engine.db.lock",
        "data/engine.db.migration-in-progress",
        "data/engine.db.pre-migration-22-to-23.db",
        "data/assistant.db.safety-before-upgrade.db",
        "data/ghost.db-wal",
        "data/ghost.db-shm",
        "data/ghost.db-journal",
        "data/agent.sock",
    ] {
        assert!(!files.contains_key(skipped), "{skipped} was copied");
        assert!(!target.join(skipped).exists(), "{skipped} exists in backup");
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&target), 0o700);
        assert_eq!(mode(&target.join("manifest.json")), 0o600);
        assert_eq!(mode(&target.join("config/auth.json")), 0o600);
        assert_eq!(mode(&target.join("config/secrets.vault")), 0o600);
        assert_eq!(mode(&target.join("data/credentials/secrets.json")), 0o600);
        assert_eq!(mode(&target.join("data/engine.db")), 0o600);
    }
}

#[test]
fn backup_follows_persona_roots_from_bosco_json() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let external = root.path().join("external-roots");
    write_file(
        &home.join("config/bosco.json"),
        json!({"persona_roots": external}).to_string().as_bytes(),
        0o644,
    );
    write_file(
        &external.join("budget/notes.md"),
        b"external persona root\n",
        0o600,
    );
    let target = root.path().join("backup");
    let output = backup(&home, &target);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let files = verify_manifest(&target, None);
    assert!(files.contains_key("config/bosco.json"));
    assert!(files.contains_key("personas/budget/notes.md"));
    assert_eq!(
        std::fs::read(target.join("personas/budget/notes.md")).unwrap(),
        b"external persona root\n"
    );
}

#[test]
fn backup_refuses_an_existing_target() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    write_file(&home.join("config/models.json"), b"{}", 0o644);

    let directory = root.path().join("existing-directory");
    std::fs::create_dir(&directory).unwrap();
    std::fs::write(directory.join("keep.txt"), b"keep").unwrap();
    let output = backup(&home, &directory);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("already exists"), "{stderr}");
    assert_eq!(std::fs::read(directory.join("keep.txt")).unwrap(), b"keep");
    assert!(!directory.join("manifest.json").exists());

    let file = root.path().join("existing-file");
    std::fs::write(&file, b"keep-file").unwrap();
    let output = backup(&home, &file);
    assert!(!output.status.success());
    assert_eq!(std::fs::read(&file).unwrap(), b"keep-file");
}

#[test]
fn backup_reads_a_consistent_snapshot_while_another_connection_holds_a_write_transaction() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    seed(&home);
    let source = home.join("data/engine.db");
    let writer = rusqlite::Connection::open(&source).unwrap();
    writer.busy_timeout(Duration::from_secs(5)).unwrap();
    writer.pragma_update(None, "journal_mode", "WAL").unwrap();
    writer
        .pragma_update(None, "wal_autocheckpoint", 0i64)
        .unwrap();
    writer
        .execute_batch(
            "CREATE TABLE held_items(value TEXT NOT NULL);
             INSERT INTO held_items VALUES ('committed');
             BEGIN IMMEDIATE;
             INSERT INTO held_items VALUES ('uncommitted');",
        )
        .unwrap();

    let target = root.path().join("backup");
    let output = backup(&home, &target);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");

    let files = verify_manifest(&target, Some(assistant_engine::latest_schema_version()));
    assert!(files.contains_key("data/engine.db"));
    let copy = target.join("data/engine.db");
    assert_eq!(read_rows(&copy, "held_items"), ["committed"]);
    let db = rusqlite::Connection::open_with_flags(
        &copy,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .unwrap();
    let check: String = db
        .query_row("PRAGMA quick_check", [], |row| row.get(0))
        .unwrap();
    assert_eq!(check, "ok");
    let demo_tasks: i64 = db
        .query_row(
            "SELECT count(*) FROM task WHERE id = 'demo-task-edf'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(demo_tasks, 1);
    drop(db);

    writer.execute_batch("ROLLBACK").unwrap();
    drop(writer);
}

// Given a home whose vault ciphertext sits under `config/`, and a key file named by the
//   environment (outside the home, then misplaced inside `config/`)
// When a backup is taken
// Then the vault ciphertext is copied (0600) and the key file never is
#[test]
fn backup_carries_the_vault_ciphertext_and_never_the_key() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    write_file(
        &home.join("config/secrets.vault"),
        b"{\"version\":1,\"key_id\":\"ab\",\"check\":{},\"secrets\":{}}",
        0o600,
    );
    let outside = root.path().join("keys/vault.key");
    write_file(&outside, &[0x61; 32], 0o600);
    let target = root.path().join("backup-outside");
    let output = assistant(&home)
        .arg("backup")
        .arg(&target)
        .env(assistant::vault::KEY_FILE_ENV, &outside)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let files = verify_manifest(&target, None);
    assert!(files.contains_key("config/secrets.vault"));
    assert!(
        files.keys().all(|path| !path.ends_with("vault.key")),
        "{files:?}"
    );

    let misplaced = home.join("config/vault.key");
    write_file(&misplaced, &[0x62; 32], 0o600);
    let target = root.path().join("backup-misplaced");
    let output = assistant(&home)
        .arg("backup")
        .arg(&target)
        .env(assistant::vault::KEY_FILE_ENV, &misplaced)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let files = verify_manifest(&target, None);
    assert!(files.contains_key("config/secrets.vault"));
    assert!(
        !files.contains_key("config/vault.key") && !target.join("config/vault.key").exists(),
        "the key file was copied into the backup"
    );
}

// Given a persona working folder the owner pointed elsewhere, and a link inside a copied folder
// When a backup is written and restored from the command line
// Then neither is copied, and both are named before and after writing, in the manifest and by
//   the restore
#[cfg(unix)]
#[test]
fn what_a_backup_leaves_out_is_named_by_backup_manifest_and_restore() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let project = root.path().join("project");
    write_file(&project.join("code.rs"), b"fn main() {}", 0o600);
    write_file(
        &home.join("config/personas/ops.md"),
        format!(
            "---\ndescription: Ops\nroot: {}\n---\nPlan.\n",
            project.display()
        )
        .as_bytes(),
        0o600,
    );
    write_file(&home.join("personas/budget/kept.txt"), b"kept", 0o600);
    let link = home.join("personas/budget/elsewhere");
    std::os::unix::fs::symlink(&project, &link).unwrap();
    let target = root.path().join("backup");
    let output = backup(&home, &target);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let printed = String::from_utf8(output.stdout).unwrap();
    for left_out in [&project, &link] {
        let line = format!("Non inclus : {}", left_out.display());
        assert_eq!(printed.matches(&line).count(), 2, "{printed}");
    }
    assert!(printed.find("Non inclus : ").unwrap() < printed.find("backup: ").unwrap());
    let manifest: Value =
        serde_json::from_slice(&std::fs::read(target.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(
        manifest["not_included"],
        json!([
            {"kind": "persona_root", "path": project},
            {"kind": "link", "path": link},
        ])
    );
    assert!(!target.join("personas/budget/elsewhere").exists());
    let restored = assistant(&root.path().join("restored"))
        .arg("restore")
        .arg(&target)
        .output()
        .unwrap();
    assert!(
        restored.status.success(),
        "{}",
        String::from_utf8_lossy(&restored.stderr)
    );
    let printed = String::from_utf8(restored.stdout).unwrap();
    for left_out in [&project, &link] {
        assert!(
            printed.contains(&format!("Non inclus : {}", left_out.display())),
            "{printed}"
        );
    }
}

// Given a disk that refuses further bytes part way through a copy
// When a backup is written
// Then the command fails and leaves no partial backup
#[cfg(unix)]
#[test]
fn a_copy_that_runs_out_of_room_leaves_no_backup() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    write_file(
        &home.join("data/big.bin"),
        &vec![7_u8; 8 * 1024 * 1024],
        0o600,
    );
    let target = root.path().join("backup");
    // A file size limit with its signal ignored makes the write fail as on a full disk.
    let output = Command::new("sh")
        .arg("-c")
        .arg(r#"trap "" XFSZ; ulimit -f 1024; exec "$0" --home "$1" backup "$2""#)
        .arg(BIN)
        .arg(&home)
        .arg(&target)
        .env_remove(assistant::vault::KEY_FILE_ENV)
        .env_remove(assistant::vault::CREDENTIALS_ENV)
        .env("XDG_CONFIG_HOME", root.path().join("xdg-config"))
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("big.bin"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!target.exists());
}
