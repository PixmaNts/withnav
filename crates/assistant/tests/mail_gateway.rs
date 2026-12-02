use serde_json::json;
use time::macros::datetime;

use assistant::mail;
use mail::{FixtureSource, MailError, MailSource, ThunderbirdConfig, ThunderbirdSource};

#[path = "../../../tests/common/python.rs"]
mod python;

fn config(mode: &str, log: &std::path::Path) -> ThunderbirdConfig {
    serde_json::from_value(json!({
        "mcp": {"command": [python::python(), concat!(env!("CARGO_MANIFEST_DIR"), "/tests/mail_gateway_fake.py"), mode, log], "startup_timeout_ms": 3000, "call_timeout_ms": 3000},
        "account_id": "fake-account", "folder_path": "fake://inbox"
    })).unwrap()
}

#[tokio::test]
async fn probe_never_fetches_bodies_even_when_imap_sync_is_confirmed() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("probe-only");
    let source = ThunderbirdSource::start(config("ok", &log)).unwrap();
    let now = datetime!(2026-12-02 12:00 UTC);
    let probe = source.probe(now).await.unwrap();
    assert!(probe.live_imap_sync_confirmed);
    assert!(!probe.lossless_ingestion_supported);
    assert_eq!(
        std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        ["listAccounts", "listFolders", "searchMessages"]
    );
    source.shutdown().await;
}

#[tokio::test]
async fn failed_header_checks_do_not_upgrade_discovery_to_lossless() {
    let dir = tempfile::tempdir().unwrap();
    let now = datetime!(2026-12-02 12:00 UTC);
    for mode in ["truncated", "stale", "wrong-folder"] {
        let log = dir.path().join(mode);
        let bad = ThunderbirdSource::start(config(mode, &log)).unwrap();
        let probe = bad.probe(now).await.unwrap();
        assert!(!probe.paginated_search_verified);
        assert!(!probe.lossless_ingestion_supported);
        assert!(
            !std::fs::read_to_string(&log)
                .unwrap_or_default()
                .contains("getMessage")
        );
        bad.shutdown().await;
    }
}

#[tokio::test]
async fn reconciliation_rejects_bad_counts_and_paginates_across_restart() {
    let dir = tempfile::tempdir().unwrap();
    let now = datetime!(2026-12-02 12:00 UTC);
    let db = dir.path().join("work.db");
    let source = ThunderbirdSource::start(config("ok", &dir.path().join("ok"))).unwrap();
    let prefix = source.reconciliation_scope().unwrap();
    let history = mail::History::default();
    let batch = source.read(None, now, &history).await.unwrap();
    assert_eq!(batch.len(), 51);
    assert!(batch[0].message_id.ends_with(":rfc:id00@example.test"));
    assert!(batch[1].message_id.ends_with(":tb:id01"));
    let start = source.reconciliation_start(now, &history).unwrap();
    let mut store = assistant::store::WorkStore::open(&db).unwrap();
    assert_eq!(
        store
            .admit_with_window("fake", &batch, now, Some((&prefix, start)))
            .unwrap(),
        51
    );
    drop(store);
    let mut store = assistant::store::WorkStore::open(&db).unwrap();
    let cursor = store.cursor("fake").unwrap().unwrap();
    let history = mail::History {
        last_ok: Some(now),
        admitted_dates: store.scoped_mail_dates("fake", &prefix).unwrap(),
    };
    let later = datetime!(2026-12-06 12:00 UTC);
    let aged = mail::History {
        last_ok: Some(later),
        admitted_dates: history.admitted_dates.clone(),
    };
    assert!(
        source
            .read(Some(&cursor), later, &aged)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store
            .admit(
                "fake",
                &source.read(Some(&cursor), now, &history).await.unwrap(),
                now
            )
            .unwrap(),
        0
    );
    source.shutdown().await;
    for mode in [
        "mismatch",
        "unconfirmed",
        "truncated",
        "stale",
        "unknown-old",
    ] {
        let source = ThunderbirdSource::start(config(mode, &dir.path().join(mode))).unwrap();
        let error = source.read(Some(&cursor), now, &history).await.unwrap_err();
        store
            .source_failed("fake", &error.to_string(), now)
            .unwrap();
        let health = store.health("fake").unwrap().unwrap();
        assert!(!health.ok);
        assert!(health.last_ok_at.is_some());
        assert_eq!(
            store.cursor("fake").unwrap().as_deref(),
            Some(cursor.as_str())
        );
        source.shutdown().await;
    }
    let source = ThunderbirdSource::start(config("gone", &dir.path().join("gone"))).unwrap();
    let batch = source.read(Some(&cursor), now, &history).await.unwrap();
    assert!(batch.is_empty());
    store
        .admit_with_window("fake", &batch, now, Some((&prefix, start)))
        .unwrap();
    assert!(store.scoped_mail_dates("fake", &prefix).unwrap().is_empty());
    source.shutdown().await;
}

#[tokio::test]
async fn fixture_preserves_the_existing_reader() {
    let dir = tempfile::tempdir().unwrap();
    let fixture = FixtureSource::new(dir.path().into());
    let now = datetime!(2026-12-02 12:00 UTC);
    assert!(
        fixture
            .read(None, now, &Default::default())
            .await
            .unwrap()
            .is_empty()
    );
    std::fs::write(dir.path().join("bad.json"), "not JSON").unwrap();
    assert!(matches!(
        fixture.read(None, now, &Default::default()).await,
        Err(MailError::Fixture(_))
    ));
}

#[test]
fn cli_probe_tick_and_serve_use_the_configured_mail_source() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path();
    std::fs::create_dir(dir.join("config")).unwrap();
    let log = dir.join("calls");
    let settings = dir.join("config/assistant.json");
    let config = json!({
        "mailbox": {"name": "tb-test", "thunderbird": {
            "mcp": {"command": [python::python(), concat!(env!("CARGO_MANIFEST_DIR"), "/tests/mail_gateway_fake.py"), "empty", log]},
            "account_id": "fake-account", "folder_path": "fake://inbox"
        }},
        "digest": {"at": "23:59", "utc_offset": "+00:00"}
    });
    let run = |args: &[&str]| {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_assistant"))
            .arg("--home")
            .arg(dir)
            .args(args)
            .env("ASSISTANT_TOKEN", "local-only-test-token-not-a-secret")
            .env_remove("ASSISTANT_TELEGRAM_BOT_TOKEN")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    std::fs::write(&settings, config.to_string()).unwrap();
    assert_eq!(run(&["tick"])["source_status"], "ok");
    assert!(
        std::fs::read_to_string(&log)
            .unwrap()
            .contains("refreshFolder")
    );
    let probe = run(&["probe-mail"]);
    assert_eq!(probe["accounts"][0]["id"], "fake-account");
    assert_eq!(probe["folders"][0]["path"], "fake://inbox");
    assert_eq!(probe["accounts"][1]["id"], "other-account");
    assert_eq!(probe["folders"][1]["path"], "fake://other");
    assert!(
        probe["discovered_tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|name| name == "deleteMessages")
    );
    assert_eq!(probe["lossless_ingestion_supported"], false);
    assert!(
        probe["coverage_warning"]
            .as_str()
            .unwrap()
            .contains("not identities")
    );
    let calls = std::fs::read_to_string(&log).unwrap();
    assert_eq!(
        run(&["serve", "--ticks", "1", "--listen", "127.0.0.1:0"])["source_status"],
        "ok"
    );
    assert!(std::fs::read_to_string(log).unwrap().len() > calls.len());
    let store = assistant::store::WorkStore::open(&dir.join("data/work.db")).unwrap();
    assert!(store.cursor("tb-test").unwrap().is_none());
    assert!(store.health("tb-test").unwrap().unwrap().ok);
    for key in [
        "experimental_allow_bounded_polling",
        "allow_bounded_polling",
    ] {
        let mut unsafe_config = config.clone();
        unsafe_config["mailbox"]["thunderbird"][key] = json!(true);
        std::fs::write(&settings, unsafe_config.to_string()).unwrap();
        assert!(
            assistant::settings::Settings::load(&assistant::AssistantDirs::under(dir).unwrap())
                .is_err()
        );
    }
}
