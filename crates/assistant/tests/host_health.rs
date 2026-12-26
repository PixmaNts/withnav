//! Health that says something: the bearer/owner detail route and the read-only CLI report.

use std::path::Path;
use std::process::{Command, Output};
use std::time::Duration;

use assistant::AssistantDirs;
use assistant::vault;
use assistant::web::{HostConfig, HostState, router};
use assistant_engine::Engine;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use axum::response::Response;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

#[path = "support/vault.rs"]
mod vault_support;

const BIN: &str = env!("CARGO_BIN_EXE_bosco");
const TOKEN: &str = "0123456789abcdef0123456789abcdef";
const SECRET_TITLE: &str = "Tâche secrète 987";

fn now_ms() -> i64 {
    i64::try_from(time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000).unwrap()
}

/// Creates a home with a real engine database and one of each counted condition, plus
/// Telegram config and state. Returns the open engine.
fn home_with_health_conditions(home: &Path) -> Engine {
    std::fs::create_dir_all(home.join("config")).unwrap();
    std::fs::create_dir_all(home.join("data")).unwrap();
    std::fs::write(
        home.join("config/telegram.json"),
        json!({"owner_user_id": 4242, "chat_id": 4242}).to_string(),
    )
    .unwrap();
    std::fs::write(
        home.join("data/telegram-state.json"),
        json!({"offset": 5, "last_digest_day": "2026-12-09"}).to_string(),
    )
    .unwrap();
    let engine = Engine::open(home.join("data/engine.db")).unwrap();
    let db = rusqlite::Connection::open(home.join("data/engine.db")).unwrap();
    db.busy_timeout(Duration::from_secs(5)).unwrap();
    db.execute_batch("PRAGMA foreign_keys=OFF;").unwrap();
    let binding = "a".repeat(64);
    let old_claim = now_ms() - 10 * 60 * 1000;
    db.execute_batch(&format!(
        "INSERT INTO card(id,request_id,change_id,binding,request,options,urgent,state,created_at,expires_at)
           VALUES ('secret-card-id','secret-request-id','secret-change-id','{binding}','{{}}','[\"approve\"]',0,'pending',1,2);
         INSERT INTO workflow(id,mode,state) VALUES ('secret-workflow-id','parallel','invalid');
         INSERT INTO workflow(id,mode,state) VALUES ('secret-retired-id','parallel','disabled');
         INSERT INTO run(id,workflow_id,definition_version,state,admission_sequence,claim_owner,claim_generation,claim_expiry,remaining_allowance_ms)
           VALUES ('secret-run-id','secret-workflow-id',1,'running',1,'worker',1,{old_claim},60000);
         INSERT INTO task(id,title,description,kind,category,state,assignee_kind,assignee_id,creator_kind,required_rights,evidence)
           VALUES ('secret-task-id','{SECRET_TITLE}','hidden description','incident','effect_recovery','todo',
                   'persona','coordinator','effect_recovery','[]','[]');
         INSERT INTO event(admission_id,source_id,event_id,kind,kind_version,trust,occurred,received,admission_sequence,content_hash)
           VALUES (1,'cron','cron:secret-workflow-id:1:2026-12-09T09:05:00Z','clock.cron',1,'external',
                   '2026-12-09T09:05:00Z',{},1,'digest');",
        now_ms()
    ))
    .unwrap();
    engine
}

async fn json_body(response: Response) -> Value {
    serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap()
}

#[tokio::test]
async fn health_detail_reports_counts_and_never_leaks_titles_or_ids() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let engine = home_with_health_conditions(&home);
    // Keep key lookup inside the test: no key exists, so the vault reports locked:key_missing.
    vault::set_key_file_for(
        &home.join("config"),
        Some(&root.path().join("keys/vault.key")),
    );
    let config = HostConfig {
        listen: "127.0.0.1:8711".parse().unwrap(),
        public_origin: None,
    };
    let state = HostState::new(
        engine.clone(),
        home.join("data/browser.db"),
        TOKEN.into(),
        &config,
    )
    .unwrap()
    .with_assistant_dirs(&AssistantDirs::under(&home).unwrap());
    let app = router(state);

    let probe = app
        .clone()
        .oneshot(Request::get("/api/v1/health").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(probe.status(), StatusCode::OK);
    assert_eq!(json_body(probe).await, json!({"status": "ok"}));

    let anonymous = app
        .clone()
        .oneshot(
            Request::get("/api/v1/health/detail")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);

    let response = app
        .clone()
        .oneshot(
            Request::get("/api/v1/health/detail")
                .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_body(response).await;
    assert_eq!(body["version"], env!("CARGO_PKG_VERSION"));
    // Test builds never carry BOSCO_RELEASE_VERSION, so they identify as a dev build.
    assert_eq!(body["release"], "dev");
    assert_eq!(
        body["engine_schema"],
        assistant_engine::latest_schema_version()
    );
    assert_eq!(
        body["latest_schema"],
        assistant_engine::latest_schema_version()
    );
    assert_eq!(body["quick_check"], "ok");
    assert_eq!(body["migration_marker"], false);
    assert_eq!(body["pending_cards"], 1);
    assert_eq!(body["unresolved_incidents"], 1);
    assert_eq!(body["stalled_runs"], 1);
    assert_eq!(body["disabled_workflows"], 1);
    assert_eq!(body["retired_workflows"], 1);
    assert_eq!(body["last_cron_admission"], "2026-12-09T09:05:00Z");
    assert_eq!(
        body["telegram"],
        json!({"configured": true, "chat_id_set": true, "enabled": true, "running": false,
               "last_digest_day": "2026-12-09"})
    );
    assert_eq!(
        body["vault"],
        json!({"state": "locked:key_missing"}),
        "{body}"
    );
    let text = body.to_string();
    for forbidden in [
        SECRET_TITLE,
        "secret-task-id",
        "secret-card-id",
        "secret-run-id",
        "secret-workflow-id",
    ] {
        assert!(!text.contains(forbidden), "{forbidden} leaked in {text}");
    }
    engine.close();
}

fn health_command(home: &Path, user_home: &Path) -> Output {
    Command::new(BIN)
        .arg("--home")
        .arg(home)
        .arg("health")
        .env("HOME", user_home)
        .env("XDG_CONFIG_HOME", user_home.join(".config"))
        .env("XDG_DATA_HOME", user_home.join(".local/share"))
        .env_remove("BOSCO_HOME")
        .env_remove(vault::KEY_FILE_ENV)
        .env_remove(vault::CREDENTIALS_ENV)
        .output()
        .unwrap()
}

#[test]
fn assistant_health_reports_the_schema_and_counts_without_starting_personas() {
    let root = tempfile::tempdir().unwrap();
    let user_home = root.path().join("user");
    std::fs::create_dir_all(&user_home).unwrap();
    let home = root.path().join("home");
    let engine = home_with_health_conditions(&home);
    engine.close();

    let output = health_command(&home, &user_home);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["product"], "bosco");
    assert_eq!(report["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(report["release"], "dev");
    assert_eq!(report["status"], "ok");
    assert_eq!(
        report["engine_schema"],
        assistant_engine::latest_schema_version()
    );
    assert_eq!(
        report["latest_schema"],
        assistant_engine::latest_schema_version()
    );
    assert_eq!(report["quick_check"], "ok");
    assert_eq!(report["migration_marker"], false);
    assert_eq!(report["pending_cards"], 1);
    assert_eq!(report["unresolved_incidents"], 1);
    assert_eq!(report["stalled_runs"], 1);
    assert_eq!(report["disabled_workflows"], 1);
    assert_eq!(report["last_cron_admission"], "2026-12-09T09:05:00Z");
    assert_eq!(report["telegram"]["configured"], true);
    assert_eq!(report["telegram"]["chat_id_set"], true);
    assert_eq!(report["telegram"]["last_digest_day"], "2026-12-09");
    assert_eq!(report["vault"]["state"], "locked:key_missing");
    assert!(!home.join("data/assistant.db").exists());
    assert!(!home.join("data/withnav.db").exists());
    assert!(!home.join("data/personas").exists());
    assert!(!home.join("config/personas").exists());
    assert!(!home.join("personas").exists());
}

#[test]
fn assistant_health_reports_a_migration_marker_and_exits_non_zero() {
    let root = tempfile::tempdir().unwrap();
    let user_home = root.path().join("user");
    std::fs::create_dir_all(&user_home).unwrap();
    let home = root.path().join("home");
    let engine = home_with_health_conditions(&home);
    engine.close();
    std::fs::write(
        home.join("data/engine.db.migration-in-progress"),
        "from=1\nto=2\n",
    )
    .unwrap();

    let output = health_command(&home, &user_home);
    assert!(!output.status.success());
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["migration_marker"], true);
    assert_ne!(report["status"], "ok");
}

// Given a home whose vault holds a secret and a key file outside it
// When `bosco health` runs with the right key, with another key and without a key
// Then the report shows unlocked, locked:key_wrong and locked:key_missing, and never the value
#[test]
fn assistant_health_reports_the_vault_state_and_never_a_secret() {
    const SECRET: &str = "health-secret-value-never-shown";
    let root = tempfile::tempdir().unwrap();
    let user_home = root.path().join("user");
    std::fs::create_dir_all(&user_home).unwrap();
    let home = root.path().join("home");
    let engine = home_with_health_conditions(&home);
    engine.close();
    let config = home.join("config");
    let key = root.path().join("keys/vault.key");
    vault_support::write_key(&key, 0x44);
    vault::set_key_file_for(&config, Some(&key));
    assistant::secrets::set(&config, "telegram_bot_token", SECRET).unwrap();

    let health = |key: &Path| -> Value {
        let output = Command::new(BIN)
            .arg("--home")
            .arg(&home)
            .arg("health")
            .env("HOME", &user_home)
            .env("XDG_CONFIG_HOME", user_home.join(".config"))
            .env("XDG_DATA_HOME", user_home.join(".local/share"))
            .env(vault::KEY_FILE_ENV, key)
            .env_remove("BOSCO_HOME")
            .env_remove(vault::CREDENTIALS_ENV)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!text.contains(SECRET), "{text}");
        serde_json::from_slice(&output.stdout).unwrap()
    };

    assert_eq!(health(&key)["vault"]["state"], "unlocked");
    vault_support::write_key(&key, 0x45);
    assert_eq!(health(&key)["vault"]["state"], "locked:key_wrong");
    std::fs::remove_file(&key).unwrap();
    assert_eq!(health(&key)["vault"]["state"], "locked:key_missing");
}

#[test]
fn the_version_names_a_dev_build_without_a_release_version() {
    let output = Command::new(BIN)
        .arg("--version")
        .env_remove("BOSCO_HOME")
        .output()
        .unwrap();
    assert!(output.status.success());
    // The crate version keeps two dev builds apart; `(dev)` says it is no release. A package
    // (Nix) names the version it was made from instead.
    let said = option_env!("BOSCO_PACKAGE_VERSION").map_or_else(
        || concat!(env!("CARGO_PKG_VERSION"), " (dev)").to_owned(),
        str::to_owned,
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!("bosco {said}\n")
    );
    assert!(output.stderr.is_empty());
}

// A Nix build said `bosco 0.1.0 (dev)` on 0.13.0. It names its version without becoming a
// release build, which would offer to replace the program the system's configuration installed.
#[test]
fn the_nix_package_names_its_version_and_stays_a_dev_build() {
    let nix = include_str!("../../../nix/packages.nix");
    assert!(nix.contains("env.BOSCO_PACKAGE_VERSION = version;"));
    assert!(!nix.contains("BOSCO_RELEASE_VERSION"));
    assert_eq!(assistant::update::RELEASE, assistant::update::DEV_RELEASE);
}

// Given a home whose channel is turned off, then on with a server holding the running mark
// When the health facts are read
// Then they say whether the channel is enabled and whether it runs, keeping the earlier fields
#[test]
fn health_says_whether_the_channel_is_enabled_and_running() {
    let root = tempfile::tempdir().unwrap();
    let (config, data) = (root.path().join("config"), root.path().join("data"));
    std::fs::create_dir_all(&config).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    let read = || {
        let detail = assistant::health::detail(&data.join("engine.db"), &config, &data, 0);
        serde_json::to_value(detail).unwrap()["telegram"].clone()
    };
    let write = |enabled: bool| {
        let file = json!({"owner_user_id": 7, "chat_id": 7, "enabled": enabled});
        std::fs::write(config.join("telegram.json"), file.to_string()).unwrap();
    };
    write(false);
    assert_eq!(
        read(),
        json!({"configured": true, "chat_id_set": true, "enabled": false, "running": false})
    );
    write(true);
    let mark = assistant::health::mark_telegram_running(&data).unwrap();
    assert_eq!(read()["running"], true);
    assert_eq!(read()["enabled"], true);
    drop(mark);
    assert_eq!(read()["running"], false);
}

// Given a mark whose open file is also held by a process started meanwhile
// When the host releases it
// Then the health no longer reads it as running, though that process still holds the file
#[cfg(target_os = "linux")]
#[test]
fn a_released_mark_is_not_kept_up_by_a_process_that_inherited_it() {
    use std::os::fd::BorrowedFd;
    let root = tempfile::tempdir().unwrap();
    let mark = assistant::health::mark_authentication_off(root.path()).unwrap();
    let path = root.path().join("authentication-off.lock");
    let inherited = std::fs::read_dir("/proc/self/fd")
        .unwrap()
        .filter_map(|entry| entry.ok())
        .find(|entry| std::fs::read_link(entry.path()).is_ok_and(|target| target == path))
        .and_then(|entry| entry.file_name().to_str()?.parse::<i32>().ok())
        .unwrap();
    let _inherited = unsafe { BorrowedFd::borrow_raw(inherited) }
        .try_clone_to_owned()
        .unwrap();
    let off = || assistant::health::authentication_off(root.path(), root.path());
    assert!(off());
    drop(mark);
    assert!(!off());
}
