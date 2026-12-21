use super::*;
use crate::store::{open_reader, open_writer};

#[tokio::test]
async fn settings_seed_revision_and_audit_commit_atomically() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let db = open_writer(&path).unwrap();
    db.execute_batch(include_str!("../migrations/definition_grant_settings.sql"))
        .unwrap();
    db.execute_batch(include_str!("../migrations/settings_change_log.sql"))
        .unwrap();
    let store = Store::start_writer(path.clone(), db, 4).unwrap();
    let changes = BTreeMap::from([("prices.model.input".into(), Value::String("0.075".into()))]);
    assert_eq!(
        store
            .write_settings(0, changes.clone(), "owner".into(), 1, true)
            .await
            .unwrap(),
        WriteResult::Applied(1)
    );
    assert_eq!(
        store
            .write_settings(0, changes.clone(), "owner".into(), 2, false)
            .await
            .unwrap(),
        WriteResult::Stale
    );
    let snapshot = store.read_settings().await.unwrap();
    assert_eq!(snapshot.revision, 1);
    assert_eq!(
        snapshot.values,
        BTreeMap::from([("prices.model.input".into(), serde_json::json!(75_000))])
    );
    let db = open_reader(&path).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT (SELECT count(*) FROM settings_audit),(SELECT count(*) FROM change_log)",
            [],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
        )
        .unwrap(),
        (1, 1)
    );
}

#[tokio::test]
async fn failed_change_log_rolls_back_all_setting_writes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let db = open_writer(&path).unwrap();
    db.execute_batch(include_str!("../migrations/definition_grant_settings.sql"))
        .unwrap();
    db.execute_batch(include_str!("../migrations/settings_change_log.sql"))
        .unwrap();
    db.execute_batch("CREATE TRIGGER fail_change BEFORE INSERT ON change_log BEGIN SELECT RAISE(ABORT,'injected failure'); END;").unwrap();
    let store = Store::start_writer(path.clone(), db, 4).unwrap();
    let changes = BTreeMap::from([("prices.model.input".into(), Value::String("0.075".into()))]);
    assert!(
        store
            .write_settings(0, changes, "owner".into(), 1, true)
            .await
            .is_err()
    );
    let reader = open_reader(&path).unwrap();
    let counts = reader.query_row("SELECT (SELECT revision FROM settings_revision WHERE singleton=1),(SELECT count(*) FROM setting),(SELECT count(*) FROM settings_audit),(SELECT count(*) FROM change_log)",[],|r| Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?,r.get::<_,i64>(3)?))).unwrap();
    assert_eq!(counts, (0, 0, 0, 0));
}
