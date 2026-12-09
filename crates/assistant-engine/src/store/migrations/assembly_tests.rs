#![allow(clippy::disallowed_macros)] // SQL binding remains in store tests.

use super::{Migration, apply};
use crate::store::open_writer;
use rusqlite::{Connection, params};
use std::process::Command;

// This cross-branch test requires the locally available commit, not another
// checkout or a copied production schema. It never modifies the repository.
const INTEGRATION: &str = "b0071b16699171b44c033506a0ce1b05d0f8c60b";

fn committed(path: &str) -> String {
    let output = Command::new("git")
        .arg("show")
        .arg(format!("{INTEGRATION}:{path}"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("git must be available for the cross-branch assembly test");
    assert!(
        output.status.success(),
        "missing committed fixture {path}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("committed fixture is UTF-8")
}

fn check_assembly(
    db: &mut Connection,
    path: &std::path::Path,
    task_sql: &'static str,
    card_sql: Option<&'static str>,
) {
    // Local fixture numbers are not production migration registration.
    let mut sqls = vec![
        include_str!("definition_grant_settings.sql"),
        include_str!("event_workflow_run.sql"),
        task_sql,
        include_str!("node_effect_output.sql"),
        include_str!("effect_checkpoint.sql"),
    ];
    if let Some(card) = card_sql {
        sqls.push(card);
    }
    let schemas: Vec<Migration> = sqls
        .into_iter()
        .enumerate()
        .map(|(index, sql)| Migration {
            version: index as i64 + 1,
            sql,
        })
        .collect();
    apply(db, path, &schemas).unwrap();
    db.execute_batch(r#"
        INSERT INTO definition_version VALUES ('workflow','wf',1,'fixture','{}'), ('event_kind','mail.received',1,'fixture','{}');
        INSERT INTO workflow(id,mode,state,active_version) VALUES('wf','parallel','enabled',1);
        INSERT INTO source(id,kind) VALUES('source','webhook');
        INSERT INTO event(admission_id,source_id,event_id,kind,kind_version,trust,occurred,received,admission_sequence,content_hash) VALUES(1,'source','event','mail.received',1,'external','at',1,1,'fixture');
        INSERT INTO run(id,event_admission_id,workflow_id,definition_version,state,admission_sequence,remaining_allowance_ms) VALUES('run',1,'wf',1,'queued',1,100);
        INSERT INTO subscription(kind,kind_version,workflow_id) VALUES('mail.received',1,'wf');
        INSERT INTO task(id,title,description,kind,category,state,assignee_kind,creator_kind,required_rights,evidence) VALUES('task','title','description','task','test','todo','owner','owner','[]','[]');
        INSERT INTO effect(id,run_id,node_id,iteration,attempt,effect_class,state) VALUES('effect','run','step',0,0,'read','intent');
        INSERT INTO effect_checkpoint(effect_id,node_result,next_node,next_iteration,remaining_ms) VALUES('effect','{}','next',0,1);
        INSERT INTO definition_change(id,target_kind,target_id,base_version,proposed_hash,proposed_definition) VALUES('change','workflow','wf',1,'fixture','{}');
    "#).unwrap();
    if card_sql.is_some() {
        db.execute_batch("INSERT INTO card(id,request_id,change_id,binding,request,options,urgent,state,created_at,expires_at) VALUES('card','request','change','aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa','{}','[]',0,'pending',1,2)").unwrap();
    }
}

fn check_foreign_keys(db: &Connection) {
    let mut check = db.prepare("PRAGMA foreign_key_check").unwrap();
    let violations = check
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert!(
        violations.is_empty(),
        "foreign key violations: {violations:?}"
    );
    let mut tables = db
        .prepare("SELECT name FROM sqlite_schema WHERE type='table'")
        .unwrap();
    let tables = tables
        .query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    for table in tables {
        let quoted = table.replace('"', "\"\"");
        let mut fks = db
            .prepare(&format!("PRAGMA foreign_key_list(\"{quoted}\")"))
            .unwrap();
        let targets = fks
            .query_map([], |r| r.get::<_, String>(2))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        for target in targets {
            let exists: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?1 COLLATE NOCASE)", [&target], |r| r.get(0)).unwrap();
            assert!(exists, "{table} references absent table {target}");
        }
    }
}

#[test]
fn isolated_local_schema_assembly() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let mut db = open_writer(&path).unwrap();
    check_assembly(&mut db, &path, include_str!("task.sql"), None);
    check_foreign_keys(&db);
}

/// Requires local Git objects for both pinned commits; explicitly opt in when
/// they are available. Missing objects are an error, never a skipped success.
#[test]
#[ignore = "requires local integration and card Git objects"]
fn isolated_schema_variants_and_workflow_failure_incident() {
    let card = committed("crates/assistant-engine/src/store/migrations/card.sql");
    let original = Command::new("git").args(["show", "a250effdef3200908c92163d07a2c6698b1eeb0b:crates/assistant-engine/src/store/migrations/card.sql"]).current_dir(env!("CARGO_MANIFEST_DIR")).output().unwrap();
    assert!(original.status.success(), "missing original card source");
    assert_eq!(
        card.as_bytes(),
        original.stdout,
        "integration card differs from original committed card"
    );
    let integration_task = committed("crates/assistant-engine/src/store/migrations/task.sql");
    let integration_kanban = committed("crates/assistant-engine/src/store/kanban/mod.rs");
    let sql = integration_kanban
        .split_once("tx.execute(\"INSERT INTO task")
        .expect("committed incident insertion changed")
        .1
        .split_once('"')
        .expect("committed incident SQL is not a literal")
        .0;
    let incident_sql = format!("INSERT INTO task{sql}");
    let card: &'static str = Box::leak(card.into_boxed_str());
    let integration_task: &'static str = Box::leak(integration_task.into_boxed_str());
    for (integration, task) in [(false, include_str!("task.sql")), (true, integration_task)] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("engine.db");
        let mut db = open_writer(&path).unwrap();
        check_assembly(&mut db, &path, task, Some(card));
        assert_eq!(
            db.execute(
                &incident_sql,
                params![
                    "control",
                    "Control",
                    "Control",
                    "effect_recovery",
                    "coordinator",
                    "[\"run\"]"
                ]
            )
            .unwrap(),
            1
        );
        let inserted = db.execute(
            &incident_sql,
            params![
                "workflow-failure:wf:run",
                "Workflow invalidated",
                "Three consecutive runs failed or timed out.",
                "workflow_failure",
                "coordinator",
                "[\"workflow=wf run=run\"]"
            ],
        );
        if integration {
            assert_eq!(inserted.unwrap(), 1);
            let row: (String,String,String,String) = db.query_row("SELECT creator_kind,category,assignee_id,evidence FROM task WHERE id='workflow-failure:wf:run'", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
            assert_eq!(
                row,
                (
                    "workflow_failure".into(),
                    "workflow_failure".into(),
                    "coordinator".into(),
                    "[\"workflow=wf run=run\"]".into()
                )
            );
        } else {
            let error = inserted.unwrap_err();
            assert!(
                matches!(error, rusqlite::Error::SqliteFailure(ref e, _) if e.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_CHECK),
                "unexpected local-task error: {error}"
            );
        }
        check_foreign_keys(&db);
    }
}
