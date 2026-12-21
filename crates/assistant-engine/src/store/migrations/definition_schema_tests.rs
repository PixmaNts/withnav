use super::*;
use crate::store::open_writer;
use rusqlite::Connection;

fn database() -> (tempfile::TempDir, Connection) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let mut db = open_writer(&path).unwrap();
    let migrations = [
        Migration {
            version: 1,
            sql: include_str!("event_workflow_run.sql"),
        },
        Migration {
            version: 2,
            sql: include_str!("node_effect_output.sql"),
        },
        Migration {
            version: 3,
            sql: include_str!("definition_grant_settings.sql"),
        },
    ];
    apply(&mut db, &path, &migrations).unwrap();
    (dir, db)
}

#[test]
fn schema_constraints_are_enforced() {
    let (_dir, db) = database();
    db.execute_batch(r#"
        INSERT INTO definition_version VALUES
          ('workflow', 'wf', 1, 'hash', '{}'),
          ('persona', 'persona', 1, 'hash', '{}'),
          ('event_kind', 'parcel.delivered', 1, 'hash', '{}');
        INSERT INTO persona (id, state, active_version) VALUES ('persona', 'enabled', 1);
        INSERT INTO workflow (id, persona_id, mode, state, active_version) VALUES ('wf', 'persona', 'queued', 'enabled', 1);
        INSERT INTO source (id, kind) VALUES ('s', 'webhook');
        INSERT INTO event (source_id, event_id, kind, kind_version, trust, occurred, received, admission_sequence, content_hash)
          VALUES ('s', 'event', 'parcel.delivered', 1, 'external', 'at', 1, 1, 'digest');
        INSERT INTO run (id, event_admission_id, workflow_id, definition_version, state, admission_sequence, remaining_allowance_ms)
          VALUES ('run', 1, 'wf', 1, 'queued', 1, 100);
        INSERT INTO subscription (kind, kind_version, workflow_id) VALUES ('parcel.delivered', 1, 'wf');
        INSERT INTO node_result (run_id, node_id, iteration, result) VALUES ('run', 'node', 0, '{}');
        INSERT INTO effect (id, run_id, node_id, iteration, attempt, effect_class, state)
          VALUES ('effect', 'run', 'node', 0, 0, 'read', 'intent');
        INSERT INTO output (run_id, workflow_id, name, triggering_time, admission_sequence, schema_version, value)
          VALUES ('run', 'wf', 'name', 1, 1, 1, '{}');
    "#).unwrap();
    assert!(
        db.execute(
            "INSERT INTO definition_version VALUES ('workflow', 'wf', 1, 'other', '{}')",
            []
        )
        .is_err()
    );
    assert!(
        db.execute("UPDATE workflow SET active_version=99 WHERE id='wf'", [])
            .is_err()
    );
    assert!(
        db.execute("UPDATE workflow SET persona_id='missing' WHERE id='wf'", [])
            .is_err()
    );
    assert!(db.execute("INSERT INTO definition_change (id, target_kind, target_id, base_version, proposed_hash, proposed_definition) VALUES ('change', 'workflow', 'wf', 99, 'hash', '{}')", []).is_err());
    db.execute(
        "INSERT INTO definition_change VALUES ('c1', 'workflow', 'wf', 1, 'hash', '{}')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO definition_change VALUES ('c2', 'workflow', 'new', NULL, 'hash', '{}')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO definition_version VALUES ('persona', 'wf', 2, 'hash', '{}')",
        [],
    )
    .unwrap();
    assert!(
        db.execute("UPDATE workflow SET active_version=2 WHERE id='wf'", [])
            .is_err()
    );
    assert!(
        db.execute("UPDATE run SET definition_version=2 WHERE id='run'", [])
            .is_err()
    );
    db.execute(
        "INSERT INTO definition_version VALUES ('workflow', 'parcel.delivered', 2, 'hash', '{}')",
        [],
    )
    .unwrap();
    assert!(
        db.execute(
            "INSERT INTO subscription VALUES ('wf', 'parcel.delivered', 2, 'event_kind', NULL)",
            []
        )
        .is_err()
    );
    assert!(
        db.execute(
            "UPDATE persona SET active_version=99 WHERE id='persona'",
            []
        )
        .is_err()
    );
    assert!(
        db.execute(
            "DELETE FROM definition_version WHERE target_kind='workflow' AND target_id='wf'",
            []
        )
        .is_err()
    );
    assert!(
        db.execute("DELETE FROM workflow WHERE id='wf'", [])
            .is_err()
    );
    assert!(
        db.execute("DELETE FROM persona WHERE id='persona'", [])
            .is_err()
    );
    assert!(
        db.prepare("PRAGMA foreign_key_check")
            .unwrap()
            .query([])
            .unwrap()
            .next()
            .unwrap()
            .is_none()
    );
}

#[test]
fn grants_preserve_provenance_and_indexes() {
    let (_dir, db) = database();
    db.execute(
        "INSERT INTO definition_version VALUES ('workflow', 'wf', 1, 'hash', '{}')",
        [],
    )
    .unwrap();
    let sql = "INSERT INTO grant_right (id, holder_kind, holder_id, target_kind, target_id, right_name, provenance, definition_kind, definition_id, definition_version) VALUES ('g', 'workflow', 'wf', 'input', 'mail', 'read', 'definition', 'workflow', 'wf', 1)";
    db.execute(sql, []).unwrap();
    assert!(db.execute("INSERT INTO grant_right (id, holder_kind, holder_id, target_kind, target_id, right_name, provenance, definition_kind, definition_id, definition_version) VALUES ('bad', 'workflow', 'wf', 'input', 'mail', 'read', 'definition', 'workflow', 'wf', 2)", []).is_err());
    assert!(db.execute("INSERT INTO grant_right (id, holder_kind, holder_id, target_kind, target_id, right_name, provenance, card_id) VALUES ('no-expiry', 'persona', 'p', 'input', 'mail', 'read', 'card', 'card')", []).is_err());
    db.execute("INSERT INTO grant_right (id, holder_kind, holder_id, target_kind, target_id, right_name, provenance, card_id, task_id, expires_at) VALUES ('temporary', 'persona', 'p', 'input', 'mail', 'read', 'card', 'card', 'task', 1000)", []).unwrap();
    db.execute("INSERT INTO grant_right (id, holder_kind, holder_id, target_kind, target_id, right_name, provenance, card_id, expires_at) VALUES ('date-only', 'persona', 'p', 'input', 'mail', 'read', 'card', 'card2', 1000)", []).unwrap();
    assert!(db.execute("INSERT INTO grant_right (id, holder_kind, holder_id, target_kind, target_id, right_name, provenance, card_id, expires_at) VALUES ('bad-holder', 'workflow', 'wf', 'input', 'mail', 'read', 'card', 'card', 1000)", []).is_err());
    assert!(db.execute("INSERT INTO grant_right (id, holder_kind, holder_id, target_kind, target_id, right_name, provenance, definition_kind) VALUES ('partial', 'workflow', 'wf', 'input', 'mail', 'read', 'definition', 'workflow')", []).is_err());
    assert!(
        db.execute("UPDATE grant_right SET task_id='task' WHERE id='g'", [])
            .is_err()
    );
    assert!(
        db.execute("UPDATE grant_right SET card_id='card' WHERE id='g'", [])
            .is_err()
    );
    assert!(
        db.execute(
            "UPDATE grant_right SET definition_kind='workflow' WHERE id='temporary'",
            []
        )
        .is_err()
    );
    db.execute("UPDATE grant_right SET revoked_at=500 WHERE id='g'", [])
        .unwrap();
    let detail: String = db.query_row("EXPLAIN QUERY PLAN SELECT * FROM grant_right WHERE expires_at IS NOT NULL AND expires_at < 1000", [], |r| r.get(3)).unwrap();
    assert!(detail.contains("grant_by_expiry"), "{detail}");
    let holder: String = db.query_row("EXPLAIN QUERY PLAN SELECT * FROM grant_right WHERE holder_kind='workflow' AND holder_id='wf' AND target_kind='input' AND target_id='mail' AND right_name='read'", [], |r| r.get(3)).unwrap();
    assert!(holder.contains("grant_by_holder"), "{holder}");
}

#[test]
fn scoped_kv_and_settings_revision_audit() {
    let (_dir, mut db) = database();
    db.execute(
        "INSERT INTO kv_entry VALUES ('persona', 'a', 'key', 2, '{}')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO kv_entry VALUES ('persona', 'b', 'key', 2, '{}')",
        [],
    )
    .unwrap();
    assert!(
        db.execute(
            "INSERT INTO kv_entry VALUES ('persona', 'a', 'key', 2, '{}')",
            []
        )
        .is_err()
    );
    assert!(
        db.execute(
            "INSERT INTO kv_entry VALUES ('persona', 'a', 'negative', -1, '{}')",
            []
        )
        .is_err()
    );
    assert!(
        db.execute("INSERT INTO settings_revision VALUES (2, 0)", [])
            .is_err()
    );
    let tx = db.transaction().unwrap();
    tx.execute("INSERT INTO setting VALUES ('listen', 'localhost', 1)", [])
        .unwrap();
    tx.execute(
        "UPDATE settings_revision SET revision=1 WHERE singleton=1",
        [],
    )
    .unwrap();
    tx.execute("INSERT INTO settings_audit (revision, key, changed_at, actor, old_value, new_value) VALUES (1, 'listen', 10, 'owner', NULL, 'localhost')", []).unwrap();
    tx.commit().unwrap();
    assert_eq!(
        db.query_row(
            "SELECT new_value FROM settings_audit WHERE revision=1 AND key='listen'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "localhost"
    );
    assert!(db.execute("INSERT INTO settings_audit (revision, key, changed_at, actor) VALUES (1, 'listen', 11, 'owner')", []).is_err());
    assert_eq!(
        db.query_row(
            "SELECT revision FROM settings_revision WHERE singleton=1",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
}
