use super::*;

// Given a database at version 31 holding a finished run with its content
// When it is upgraded by this build
// Then every earlier row is unchanged, no run is marked erased, no purge is recorded, and the
//   copy taken before the upgrade still holds the content
#[test]
fn version_32_adds_empty_retention_records_and_keeps_every_run_and_its_content() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let mut db = open_writer(&path).unwrap();
    apply(&mut db, &path, &MIGRATIONS[..31]).unwrap();
    db.execute_batch(
        "INSERT INTO workflow (id, mode, state) VALUES ('w','parallel','enabled');
         INSERT INTO run (id, workflow_id, state, admission_sequence, finished_at, finished_sequence)
           VALUES ('run','w','stopped',1,1000,1);
         INSERT INTO node_result (run_id, node_id, iteration, result) VALUES ('run','a',0,'{\"x\":1}');",
    )
    .unwrap();
    let kept = |db: &Connection| {
        [
            rows(db, "SELECT * FROM run"),
            rows(db, "SELECT * FROM node_result"),
        ]
    };
    let before = kept(&db);
    migrate(&mut db, &path).unwrap();
    assert_eq!(version(&db), 40);
    assert_eq!(kept(&db), before);
    assert!(rows(&db, "SELECT * FROM run_erasure").is_empty());
    assert!(rows(&db, "SELECT * FROM run_end_seen").is_empty());
    use rusqlite::types::Value::{Integer, Null};
    assert_eq!(
        rows(&db, "SELECT * FROM retention_pass"),
        [vec![Integer(1), Integer(0), Null, Null]]
    );
    // The most recent instant recorded: the run's end, there being no later one.
    assert_eq!(
        rows(&db, "SELECT * FROM retention_clock"),
        [vec![
            Integer(1),
            Integer(1000),
            Integer(1),
            Null,
            Null,
            Integer(0)
        ]]
    );
    assert!(
        db.execute("INSERT INTO run_erasure VALUES ('absent', 1)", [])
            .is_err()
    );
    let backup = Connection::open(sidecar(&path, ".pre-migration-31-to-40.db")).unwrap();
    assert_eq!(version(&backup), 31);
    assert_eq!(kept(&backup), before);
}

#[test]
fn version_31_preserves_existing_runs() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let mut db = open_writer(&path).unwrap();
    apply(&mut db, &path, &MIGRATIONS[..30]).unwrap();
    db.execute_batch("INSERT INTO workflow (id, mode, state) VALUES ('w','parallel','enabled'); INSERT INTO run (id, workflow_id, state, admission_sequence) VALUES ('run','w','stopped',1);").unwrap();
    let before = rows(&db, "SELECT * FROM run");
    apply(&mut db, &path, &MIGRATIONS[..31]).unwrap();
    assert_eq!(version(&db), 31);
    assert_eq!(rows(&db, "SELECT * FROM run"), before);
    assert!(rows(&db, "SELECT * FROM run_schedule").is_empty());
}

#[test]
fn version_29_preserves_existing_runs() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let mut db = open_writer(&path).unwrap();
    apply(&mut db, &path, &MIGRATIONS[..28]).unwrap();
    db.execute_batch("INSERT INTO workflow (id, mode, state) VALUES ('w','parallel','enabled'); INSERT INTO run (id, workflow_id, state, admission_sequence) VALUES ('run','w','stopped',1);").unwrap();
    let before = rows(&db, "SELECT * FROM run");
    apply(&mut db, &path, &MIGRATIONS[..29]).unwrap();
    assert_eq!(version(&db), 29);
    assert_eq!(rows(&db, "SELECT * FROM run"), before);
    assert!(rows(&db, "SELECT * FROM agent_call").is_empty());
}

#[test]
fn version_30_preserves_existing_settings() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let mut db = open_writer(&path).unwrap();
    apply(&mut db, &path, &MIGRATIONS[..29]).unwrap();
    db.execute_batch("INSERT INTO setting(key,value,revision) VALUES ('existing','{}',0)")
        .unwrap();
    let before = rows(&db, "SELECT * FROM setting");
    apply(&mut db, &path, &MIGRATIONS[..30]).unwrap();
    assert_eq!(version(&db), 30);
    assert_eq!(rows(&db, "SELECT * FROM setting"), before);
    assert!(rows(&db, "SELECT * FROM admin_discovery").is_empty());
}

#[test]
fn version_28_preserves_tasks_and_adds_empty_attempt_journal() {
    // Given a version 27 database with a task.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let mut db = open_writer(&path).unwrap();
    apply(&mut db, &path, &MIGRATIONS[..27]).unwrap();
    db.execute_batch("INSERT INTO task(id,title,description,kind,category,state,assignee_kind,creator_kind,required_rights,evidence) VALUES ('task','title','description','task','general','todo','owner','owner','[]','[]')").unwrap();
    let before = rows(&db, "SELECT * FROM task");
    // When upgraded, then the task is unchanged and no attempt is invented.
    apply(&mut db, &path, &MIGRATIONS[..28]).unwrap();
    assert_eq!(version(&db), 28);
    assert_eq!(rows(&db, "SELECT * FROM task"), before);
    assert!(rows(&db, "SELECT * FROM delegation_attempt").is_empty());
    assert!(rows(&db, "SELECT * FROM delegation_attempt_call").is_empty());
}

#[test]
fn version_27_keeps_existing_nested_calls() {
    // Given a version 26 database containing an admitted nested call.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let mut db = open_writer(&path).unwrap();
    apply(&mut db, &path, &MIGRATIONS[..26]).unwrap();
    db.execute_batch(
        "INSERT INTO workflow (id, mode, state) VALUES ('w','parallel','enabled');
         INSERT INTO run (id, workflow_id, state, admission_sequence)
         VALUES ('parent','w','stopped',1), ('child','w','stopped',2);
         INSERT INTO nested_call VALUES ('parent','invoke','child',1,1);",
    )
    .unwrap();
    let before = rows(&db, "SELECT * FROM nested_call");
    // When upgraded, then older links survive and have no fabricated output snapshot.
    apply(&mut db, &path, &MIGRATIONS[..27]).unwrap();
    assert_eq!(version(&db), 27);
    assert_eq!(rows(&db, "SELECT * FROM nested_call"), before);
    assert!(rows(&db, "SELECT * FROM workflow_call_output_contract").is_empty());
}

#[test]
fn version_26_preserves_admitted_calls_and_adds_nested_links() {
    // Given a version 25 database with a workflow, runs and a call identity.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let mut db = open_writer(&path).unwrap();
    apply(&mut db, &path, &MIGRATIONS[..25]).unwrap();
    db.execute_batch(
        "INSERT INTO workflow (id, mode, state) VALUES ('w','parallel','enabled');
        INSERT INTO run (id, workflow_id, state, admission_sequence)
        VALUES ('parent','w','stopped',1), ('child','w','stopped',2);
        INSERT INTO workflow_call VALUES ('budget','request','child','hash',1);",
    )
    .unwrap();
    let before = rows(&db, "SELECT * FROM workflow_call");
    let runs = rows(&db, "SELECT * FROM run ORDER BY id");
    // When the registered upgrade runs, then existing rows are untouched and links enforce depth.
    apply(&mut db, &path, &MIGRATIONS[..26]).unwrap();
    assert_eq!(version(&db), 26);
    assert_eq!(rows(&db, "SELECT * FROM workflow_call"), before);
    assert_eq!(rows(&db, "SELECT * FROM run ORDER BY id"), runs);
    assert!(rows(&db, "SELECT * FROM nested_call").is_empty());
    assert!(
        db.execute(
            "INSERT INTO nested_call VALUES ('parent','invoke','child',6,1)",
            []
        )
        .is_err()
    );
    db.execute(
        "INSERT INTO nested_call VALUES ('parent','invoke','child',5,1)",
        [],
    )
    .unwrap();
    assert_eq!(rows(&db, "SELECT * FROM nested_call").len(), 1);
}

// Given a database at version 24 holding a workflow and two stopped runs
// When the registered upgrade runs, then runs again after a reopen
// Then version 25 adds only the empty call identity table, every earlier row is byte-identical,
//   the backup reads as version 24, the new table refuses an absent run, empty identifiers and
//   duplicates of the caller/request key or run id, and two callers may share a request id
#[test]
fn version_25_adds_callable_call_identity_and_keeps_every_earlier_row() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let mut db = open_writer(&path).unwrap();
    let twenty_four = MIGRATIONS
        .iter()
        .position(|m| m.version == 24)
        .expect("migration 24 is registered");
    apply(&mut db, &path, &MIGRATIONS[..=twenty_four]).unwrap();
    db.execute_batch(
        "INSERT INTO definition_version VALUES ('workflow', 'classeur', 1, 'hash', '{}');
         INSERT INTO workflow (id, mode, state, active_version)
           VALUES ('classeur', 'parallel', 'enabled', 1);
         INSERT INTO run (id, workflow_id, state, admission_sequence)
           VALUES ('run-a', 'classeur', 'stopped', 1), ('run-b', 'classeur', 'stopped', 2);",
    )
    .unwrap();
    let snapshot = |db: &Connection| {
        [
            rows(
                db,
                "SELECT * FROM definition_version ORDER BY target_kind, target_id, version",
            ),
            rows(db, "SELECT * FROM workflow ORDER BY id"),
            rows(db, "SELECT * FROM run ORDER BY id"),
        ]
    };
    let before = snapshot(&db);
    let twenty_five = MIGRATIONS
        .iter()
        .position(|m| m.version == 25)
        .expect("migration 25 is registered");
    assert_eq!(MIGRATIONS[twenty_five].version, 25);
    apply(&mut db, &path, &MIGRATIONS[..=twenty_five]).unwrap();
    assert_eq!(version(&db), 25);
    assert_eq!(snapshot(&db), before);
    assert_eq!(
        db.query_row("SELECT count(*) FROM workflow_call", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    let backup_path = sidecar(&path, ".pre-migration-24-to-25.db");
    let backup =
        Connection::open_with_flags(&backup_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    assert_eq!(version(&backup), 24);
    assert_eq!(snapshot(&backup), before);
    assert!(backup.prepare("SELECT 1 FROM workflow_call").is_err());
    assert!(!sidecar(&path, ".migration-in-progress").exists());

    drop(db);
    let mut reopened = open_writer(&path).unwrap();
    apply(&mut reopened, &path, &MIGRATIONS[..=twenty_five]).unwrap();
    assert_eq!(version(&reopened), 25);
    assert_eq!(snapshot(&reopened), before);
    assert!(!sidecar(&path, ".migration-in-progress").exists());
    let violations: Vec<String> = reopened
        .prepare("PRAGMA foreign_key_check")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert!(violations.is_empty(), "{violations:?}");
    for refused in [
        "INSERT INTO workflow_call(caller_persona,request_id,run_id,arguments_hash,created_at) VALUES ('coordinator','r','absent','hash',1)",
        "INSERT INTO workflow_call(caller_persona,request_id,run_id,arguments_hash,created_at) VALUES ('','r','run-a','hash',1)",
        "INSERT INTO workflow_call(caller_persona,request_id,run_id,arguments_hash,created_at) VALUES ('coordinator','','run-a','hash',1)",
        "INSERT INTO workflow_call(caller_persona,request_id,run_id,arguments_hash,created_at) VALUES ('coordinator','r','run-a','',1)",
    ] {
        assert!(reopened.execute(refused, []).is_err(), "{refused}");
    }
    reopened
        .execute(
            "INSERT INTO workflow_call(caller_persona,request_id,run_id,arguments_hash,created_at) VALUES ('coordinator','r','run-a','hash',1)",
            [],
        )
        .unwrap();
    for refused in [
        "INSERT INTO workflow_call(caller_persona,request_id,run_id,arguments_hash,created_at) VALUES ('coordinator','r','run-b','hash',2)",
        "INSERT INTO workflow_call(caller_persona,request_id,run_id,arguments_hash,created_at) VALUES ('coordinator','r2','run-a','hash',2)",
    ] {
        assert!(reopened.execute(refused, []).is_err(), "{refused}");
    }
    reopened
        .execute(
            "INSERT INTO workflow_call(caller_persona,request_id,run_id,arguments_hash,created_at) VALUES ('budget','r','run-b','hash',2)",
            [],
        )
        .unwrap();
}

// Given a database at version 38 holding agent calls settled, interrupted and outstanding
// When it is upgraded by this build
// Then every call is kept as it was, references and integrity hold, and an unknown outcome is
//   accepted from then on
#[test]
fn version_39_keeps_every_agent_call_and_accepts_an_unknown_outcome() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let mut db = open_writer(&path).unwrap();
    apply(&mut db, &path, &MIGRATIONS[..38]).unwrap();
    db.execute_batch(
        "INSERT INTO workflow (id, mode, state) VALUES ('w','parallel','enabled');
         INSERT INTO run (id, workflow_id, state, admission_sequence) VALUES ('r','w','stopped',1);
         INSERT INTO agent_call VALUES ('r','a',1,0,'read',1,10,11,'ok');
         INSERT INTO agent_call VALUES ('r','a',2,0,'bash',0,12,13,'error');
         INSERT INTO agent_call VALUES ('r','a',3,0,'write',0,14,15,'denied');
         INSERT INTO agent_call VALUES ('r','a',4,0,'bash',0,16,17,'interrupted');
         INSERT INTO agent_call VALUES ('r','a',5,0,'bash',0,18,NULL,NULL);",
    )
    .unwrap();
    let before = rows(&db, "SELECT * FROM agent_call ORDER BY seq");
    assert!(
        db.execute(
            "INSERT INTO agent_call VALUES ('r','a',6,0,'x',0,1,2,'unknown')",
            []
        )
        .is_err()
    );
    migrate(&mut db, &path).unwrap();
    assert_eq!(version(&db), 40);
    assert_eq!(rows(&db, "SELECT * FROM agent_call ORDER BY seq"), before);
    assert!(rows(&db, "PRAGMA foreign_key_check").is_empty());
    assert_eq!(
        rows(&db, "PRAGMA integrity_check"),
        [vec![rusqlite::types::Value::Text("ok".into())]]
    );
    db.execute(
        "INSERT INTO agent_call VALUES ('r','a',6,0,'x',0,1,2,'unknown')",
        [],
    )
    .unwrap();
    db.pragma_update(None, "foreign_keys", true).unwrap();
    assert!(
        db.execute(
            "INSERT INTO agent_call VALUES ('absent','a',1,0,'x',0,1,NULL,NULL)",
            []
        )
        .is_err()
    );
}
