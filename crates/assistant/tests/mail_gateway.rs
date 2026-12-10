use serde_json::json;

use assistant::mail;
use mail::{FixtureSource, MailError, MailSource, ThunderbirdConfig, ThunderbirdSource};

#[path = "../../../tests/common/python.rs"]
mod python;

fn utc(year: i32, month: u8, day: u8, hour: u8, minute: u8) -> time::OffsetDateTime {
    time::Date::from_calendar_date(year, month.try_into().unwrap(), day)
        .unwrap()
        .with_hms(hour, minute, 0)
        .unwrap()
        .assume_utc()
}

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
    let now = utc(2026, 12, 2, 12, 0);
    let probe = source.probe(now).await.unwrap();
    assert!(probe.live_imap_sync_confirmed);
    assert!(!probe.lossless_ingestion_supported);
    assert_eq!(
        std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        [
            "listAccounts",
            "listFolders",
            "listFolders",
            "searchMessages"
        ]
    );
    source.shutdown().await;
}

#[tokio::test]
async fn wrong_or_ambiguous_folder_account_never_refreshes_searches_or_reads_mail() {
    let dir = tempfile::tempdir().unwrap();
    let now = utc(2026, 12, 2, 12, 0);
    for mode in ["wrong-account", "duplicate-scope", "missing-scope"] {
        let log = dir.path().join(mode);
        let source = ThunderbirdSource::start(config(mode, &log)).unwrap();
        let probe = source.probe(now).await.unwrap();
        assert!(!probe.scoped_folder_found);
        assert!(!probe.paginated_search_verified);
        assert!(matches!(
            source.read(None, now, &mail::History::default()).await,
            Err(MailError::Scope)
        ));
        let trace = std::fs::read_to_string(&log).unwrap();
        assert!(!trace.contains("refreshFolder"));
        assert!(!trace.contains("searchMessages"));
        assert!(!trace.contains("getMessage"));
        source.shutdown().await;
    }
}

#[tokio::test]
async fn failed_header_checks_do_not_upgrade_discovery_to_lossless() {
    let dir = tempfile::tempdir().unwrap();
    let now = utc(2026, 12, 2, 12, 0);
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
    let now = utc(2026, 12, 2, 12, 0);
    let db = dir.path().join("work.db");
    let source = ThunderbirdSource::start(config("ok", &dir.path().join("ok"))).unwrap();
    let prefix = source.reconciliation_scope().unwrap();
    let history = mail::History::default();
    let batch = source.read(None, now, &history).await.unwrap();
    assert_eq!(batch.mails.len(), 51);
    assert!(
        batch.mails[0]
            .message_id
            .ends_with(":rfc:id00@example.test")
    );
    assert!(batch.mails[1].message_id.ends_with(":tb:id01"));
    let baseline = batch.baseline.unwrap();
    assert_eq!(baseline.older_count, 0);
    let mut store = assistant::store::WorkStore::open(&db).unwrap();
    assert_eq!(
        store
            .admit_with_window("fake", &batch.mails, now, Some((&prefix, baseline)))
            .unwrap(),
        51
    );
    drop(store);
    let mut store = assistant::store::WorkStore::open(&db).unwrap();
    let cursor = store.cursor("fake").unwrap().unwrap();
    let history = mail::History {
        baseline: store.mail_baseline("fake", &prefix).unwrap(),
        admitted_dates: store.scoped_mail_dates("fake", &prefix).unwrap(),
    };
    let later = utc(2026, 12, 6, 12, 0);
    let aged = mail::History {
        baseline: Some(mail::Baseline {
            checked_at: later,
            ..baseline
        }),
        admitted_dates: history.admitted_dates.clone(),
    };
    assert!(
        source
            .read(Some(&cursor), later, &aged)
            .await
            .unwrap()
            .mails
            .is_empty()
    );
    assert_eq!(
        store
            .admit(
                "fake",
                &source
                    .read(Some(&cursor), now, &history)
                    .await
                    .unwrap()
                    .mails,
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
    assert!(batch.mails.is_empty());
    store
        .admit_with_window(
            "fake",
            &batch.mails,
            now,
            Some((&prefix, batch.baseline.unwrap())),
        )
        .unwrap();
    assert!(store.scoped_mail_dates("fake", &prefix).unwrap().is_empty());
    source.shutdown().await;
}

#[tokio::test]
async fn enrolls_large_folder_then_persists_deletions_and_detects_backdated_growth() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("work.db");
    let now = utc(2026, 12, 2, 12, 0);
    let mut store = assistant::store::WorkStore::open(&db).unwrap();
    let initial = ThunderbirdSource::start(config("large", &dir.path().join("large"))).unwrap();
    let prefix = initial.reconciliation_scope().unwrap();
    let batch = initial
        .read(None, now, &mail::History::default())
        .await
        .unwrap();
    let baseline = batch.baseline.unwrap();
    assert_eq!(baseline.older_count, 5000);
    assert_eq!(
        store
            .admit_with_window("fake", &batch.mails, now, Some((&prefix, baseline)))
            .unwrap(),
        51
    );
    assert!(store.health("fake").unwrap().unwrap().ok);
    initial.shutdown().await;
    drop(store);
    let mut store = assistant::store::WorkStore::open(&db).unwrap();
    assert_eq!(
        store.mail_baseline("fake", &prefix).unwrap(),
        Some(baseline)
    );
    assert!(
        store
            .mail_baseline("fake", "other-folder")
            .unwrap()
            .is_none()
    );
    let cursor = store.cursor("fake").unwrap().unwrap();
    let history = |store: &assistant::store::WorkStore| mail::History {
        baseline: store.mail_baseline("fake", &prefix).unwrap(),
        admitted_dates: store.scoped_mail_dates("fake", &prefix).unwrap(),
    };
    let next = utc(2026, 12, 2, 13, 0);
    let deleted =
        ThunderbirdSource::start(config("deleted-old", &dir.path().join("deleted"))).unwrap();
    let batch = deleted
        .read(Some(&cursor), next, &history(&store))
        .await
        .unwrap();
    let reduced = batch.baseline.unwrap();
    assert_eq!(reduced.older_count, 4999);
    assert_eq!(
        store
            .admit_with_window("fake", &batch.mails, next, Some((&prefix, reduced)))
            .unwrap(),
        0
    );
    assert!(store.health("fake").unwrap().unwrap().ok);
    deleted.shutdown().await;
    let next = utc(2026, 12, 2, 14, 0);
    // One admitted message sits on the first boundary and ages out now. A genuine
    // backdated arrival in addition to that known rollover must still be rejected.
    for (mode, expected_backdated) in [("deleted-old", false), ("backdated", true)] {
        let reader = ThunderbirdSource::start(config(mode, &dir.path().join(mode))).unwrap();
        let result = reader.read(Some(&cursor), next, &history(&store)).await;
        if expected_backdated {
            let error = result.unwrap_err();
            assert!(matches!(error, MailError::Backdated));
            store
                .source_failed("fake", &error.to_string(), next)
                .unwrap();
            assert!(!store.health("fake").unwrap().unwrap().ok);
            assert_eq!(store.mail_baseline("fake", &prefix).unwrap(), Some(reduced));
        } else {
            let batch = result.unwrap();
            assert_eq!(batch.mails.len(), 50);
            assert_eq!(batch.baseline.unwrap().older_count, 5000);
        }
        reader.shutdown().await;
    }
    let capped = ThunderbirdSource::start(config("too-many", &dir.path().join("capped"))).unwrap();
    assert!(matches!(
        capped.read(None, now, &mail::History::default()).await,
        Err(MailError::WindowLimit)
    ));
    capped.shutdown().await;
}

#[tokio::test]
async fn fixture_preserves_the_existing_reader() {
    let dir = tempfile::tempdir().unwrap();
    let fixture = FixtureSource::new(dir.path().into());
    let now = utc(2026, 12, 2, 12, 0);
    assert!(
        fixture
            .read(None, now, &Default::default())
            .await
            .unwrap()
            .mails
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
        run(&["legacy-serve", "--ticks", "1", "--listen", "127.0.0.1:0"])["source_status"],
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

#[tokio::test]
async fn one_message_is_fetched_again_by_its_locator_without_searching() {
    let dir = tempfile::tempdir().unwrap();
    let calls = |log: &std::path::Path| -> Vec<String> {
        std::fs::read_to_string(log)
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    };
    let log = dir.path().join("ok");
    let source = ThunderbirdSource::start(config("ok", &log)).unwrap();
    assert_eq!(
        source.message_read_only("id07").await.unwrap(),
        "fixture body"
    );
    assert_eq!(calls(&log), ["listAccounts", "listFolders", "getMessage"]);
    // A locator that could not have come from a read is refused before any call.
    for bad in ["", " ", "id07|other", "id\n07"] {
        assert!(matches!(
            source.message_read_only(bad).await,
            Err(MailError::Configuration)
        ));
    }
    assert_eq!(calls(&log).len(), 3);
    source.shutdown().await;

    for (mode, tools) in [
        ("message-mismatch", 3),
        ("withheld", 3),
        ("message-gone", 3),
        ("missing-scope", 2),
        ("missing", 0),
    ] {
        let log = dir.path().join(mode);
        let source = ThunderbirdSource::start(config(mode, &log)).unwrap();
        let result = source.message_read_only("id07").await;
        match mode {
            "message-mismatch" | "withheld" => {
                assert!(
                    matches!(result, Err(MailError::Response("getMessage"))),
                    "{mode}"
                )
            }
            "message-gone" => {
                assert!(
                    matches!(result, Err(MailError::Request("getMessage"))),
                    "{mode}"
                )
            }
            "missing-scope" => assert!(matches!(result, Err(MailError::Scope)), "{mode}"),
            _ => assert!(
                matches!(result, Err(MailError::Capability("getMessage"))),
                "{mode}"
            ),
        }
        let made = calls(&log);
        assert_eq!(made.len(), tools, "{mode}: {made:?}");
        assert!(
            made.iter()
                .all(|c| c != "searchMessages" && c != "refreshFolder")
        );
        source.shutdown().await;
    }
}
