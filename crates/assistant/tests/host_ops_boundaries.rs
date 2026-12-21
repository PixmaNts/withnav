#![cfg(unix)]

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::process::Output;
use std::time::Duration;

use rusqlite::Connection;
use serde_json::Value;

fn run(root: &Path, args: &[&str]) -> Output {
    std::process::Command::new(env!("CARGO_BIN_EXE_assistant"))
        .current_dir(root)
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("xdg"))
        .env_remove("ASSISTANT_HOME")
        .args(args)
        .output()
        .unwrap()
}

fn check_private_tree(path: &Path) {
    for entry in fs::read_dir(path).unwrap() {
        let path = entry.unwrap().path();
        let metadata = fs::symlink_metadata(&path).unwrap();
        let mode = metadata.permissions().mode() & 0o777;
        if metadata.is_dir() {
            assert_eq!(mode, 0o700, "directory {}", path.display());
            check_private_tree(&path);
        } else {
            assert_eq!(mode, 0o600, "file {}", path.display());
        }
    }
}

// Given a home with a 0644 secret, a WAL-mode SQLite database inside a persona root and another
//   under config, with both writers still live and their sidecars present
// When `backup` runs
// Then every database is copied with its committed rows, no WAL/SHM/journal sidecar is copied,
//   and every file and directory of the backup is private (0600 / 0700)
#[test]
fn backup_snapshots_sqlite_databases_everywhere_and_writes_private_modes() {
    let root = tempfile::tempdir().unwrap();
    let p = |s: &str| root.path().join(s);
    for dir in ["a/config", "a/data", "a/personas/ops"] {
        fs::create_dir_all(p(dir)).unwrap();
    }
    let secret = p("a/config/secrets.json");
    fs::write(&secret, "{}").unwrap();
    fs::set_permissions(&secret, fs::Permissions::from_mode(0o644)).unwrap();
    let workspace = p("a/data/workspace.txt");
    fs::write(&workspace, "keep").unwrap();
    fs::set_permissions(&workspace, fs::Permissions::from_mode(0o644)).unwrap();

    let persona_db = Connection::open(p("a/personas/ops/notes.db")).unwrap();
    persona_db
        .execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA wal_autocheckpoint=0;
             CREATE TABLE t(x);
             INSERT INTO t VALUES(3);",
        )
        .unwrap();
    let config_db = Connection::open(p("a/config/cache.db")).unwrap();
    config_db
        .execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA wal_autocheckpoint=0;
             CREATE TABLE c(x);
             INSERT INTO c VALUES(7);",
        )
        .unwrap();

    let output = run(root.path(), &["--home", "a", "backup", "b"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let persona_copy = Connection::open(p("b/personas/ops/notes.db")).unwrap();
    assert_eq!(
        persona_copy
            .query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    let config_copy = Connection::open(p("b/config/cache.db")).unwrap();
    assert_eq!(
        config_copy
            .query_row("SELECT count(*) FROM c", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    for sidecar in [
        "b/personas/ops/notes.db-wal",
        "b/personas/ops/notes.db-shm",
        "b/config/cache.db-wal",
        "b/config/cache.db-shm",
    ] {
        assert!(!p(sidecar).exists(), "{sidecar} was copied");
    }
    assert_eq!(
        fs::metadata(p("b/config/secrets.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    check_private_tree(&p("b"));
    drop(persona_db);
    drop(config_db);
}

// Given a valid backup whose `config` directory was replaced by a symlink to a folder outside
// When `restore` tries to write it into a new home
// Then the symlink is refused before anything is written: no new home and no outside changes
#[test]
fn restore_refuses_a_symlink_in_the_backup_tree() {
    let root = tempfile::tempdir().unwrap();
    let p = |s: &str| root.path().join(s);
    for dir in ["a/config", "a/data", "outside"] {
        fs::create_dir_all(p(dir)).unwrap();
    }
    fs::write(p("a/config/secrets.json"), b"{}").unwrap();
    fs::set_permissions(
        p("a/config/secrets.json"),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();

    let output = run(root.path(), &["--home", "a", "backup", "b"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    fs::rename(p("b/config"), p("outside/c")).unwrap();
    symlink("../outside/c", p("b/config")).unwrap();

    let output = run(root.path(), &["restore", "b", "--home", "r"]);
    assert!(!output.status.success());
    assert!(!p("r").exists());
    assert_eq!(fs::read(p("outside/c/secrets.json")).unwrap(), b"{}");
}

// Given a symlinked `$XDG_CONFIG_HOME/systemd`, and separately a home path containing a space and
//   a dollar sign
// When `install-service` runs
// Then it refuses to write through the symlink, and otherwise writes the unit with the env file's
//   real absolute path and escapes `$` in ExecStart
#[test]
fn install_service_stays_inside_xdg_config_and_escapes_the_unit() {
    let root = tempfile::tempdir().unwrap();
    let p = |s: &str| root.path().join(s);
    for dir in ["a", "xdg", "outside"] {
        fs::create_dir_all(p(dir)).unwrap();
    }
    symlink("../outside", p("xdg/systemd")).unwrap();
    let refused = run(root.path(), &["--home", "a", "install-service"]);
    assert!(!refused.status.success());
    assert!(!p("outside/user").exists());
    assert!(!p("outside/withnav-assistant").exists());

    fs::remove_file(p("xdg/systemd")).unwrap();
    fs::create_dir_all(p("home $USER")).unwrap();
    let installed = run(root.path(), &["--home", "home $USER", "install-service"]);
    assert!(
        installed.status.success(),
        "{}",
        String::from_utf8_lossy(&installed.stderr)
    );
    let env_path = p("xdg/withnav-assistant/env");
    let unit = fs::read_to_string(p("xdg/systemd/user/withnav-assistant.service")).unwrap();
    assert!(
        unit.contains(&format!("EnvironmentFile={}\n", env_path.display())),
        "{unit}"
    );
    assert!(!unit.contains("%h/.config/withnav-assistant/env"), "{unit}");
    // The unit starts the home's launch pointer, quoted and escaped like the home itself.
    let escaped_home = p("home $USER").display().to_string().replace('$', "$$");
    let expected = format!(
        "ExecStart=\"{escaped_home}/bin/current/assistant\" --home \"{escaped_home}\" serve --listen 127.0.0.1:8711\n"
    );
    assert!(
        !p("a/bin").exists(),
        "the refused install created no launch pointer"
    );
    assert!(unit.contains(&expected), "{unit}\nexpected:\n{expected}");
}

// Given a stopped home whose WAL-mode engine database has no `-wal`/`-shm` sidecars and whose
//   owner-editable Telegram state and cron event carry unsafe values
// When `health` runs
// Then no sidecars are created, the unsafe values are omitted from the report, and the schema
//   and counts are still reported
#[test]
fn health_is_read_only_on_a_stopped_wal_database_and_omits_unsafe_values() {
    let root = tempfile::tempdir().unwrap();
    let p = |s: &str| root.path().join(s);
    fs::create_dir_all(p("a/data")).unwrap();
    fs::create_dir_all(p("a/config")).unwrap();
    fs::create_dir_all(p("xdg")).unwrap();
    fs::write(
        p("a/config/telegram.json"),
        r#"{"owner_user_id": 4242, "chat_id": 4242}"#,
    )
    .unwrap();
    fs::write(
        p("a/data/telegram-state.json"),
        r#"{"offset": 5, "last_digest_day": "<b>not-a-day</b>"}"#,
    )
    .unwrap();
    let db = Connection::open(p("a/data/engine.db")).unwrap();
    db.busy_timeout(Duration::from_secs(5)).unwrap();
    db.execute_batch(
        "PRAGMA journal_mode=WAL;
         PRAGMA user_version=1;
         CREATE TABLE event(admission_id INTEGER PRIMARY KEY, source_id TEXT, occurred TEXT);
         INSERT INTO event(source_id, occurred) VALUES ('cron', '<b>not-a-time</b>');",
    )
    .unwrap();
    drop(db);
    for ext in ["wal", "shm"] {
        let _ = fs::remove_file(p(&format!("a/data/engine.db-{ext}")));
    }
    assert!(!p("a/data/engine.db-wal").exists());
    assert!(!p("a/data/engine.db-shm").exists());

    let output = run(root.path(), &["--home", "a", "health"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    for ext in ["wal", "shm"] {
        assert!(
            !p(&format!("a/data/engine.db-{ext}")).exists(),
            "health created engine.db-{ext}"
        );
    }
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["engine_schema"], 1);
    assert_eq!(report["quick_check"], "ok");
    assert!(report.get("last_cron_admission").is_none(), "{report}");
    assert!(
        report["telegram"].get("last_digest_day").is_none(),
        "{report}"
    );
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        !text.contains("not-a-day") && !text.contains("not-a-time"),
        "{text}"
    );
}
