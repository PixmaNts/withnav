use super::*;
use crate::store::open_writer;

#[test]
fn isolated_unregistered_schema_assembly_checks_foreign_keys() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let mut db = open_writer(&path).unwrap();
    // Fixture version numbers are local to this test, not migration registration.
    let schemas = [
        Migration {
            version: 1,
            sql: include_str!("definition_grant_settings.sql"),
        },
        Migration {
            version: 2,
            sql: include_str!("event_workflow_run.sql"),
        },
        Migration {
            version: 3,
            sql: include_str!("task.sql"),
        },
        Migration {
            version: 4,
            sql: include_str!("node_effect_output.sql"),
        },
        Migration {
            version: 5,
            sql: include_str!("effect_checkpoint.sql"),
        },
        // Byte-identical snapshot of card.sql from commit a250effd, not a registered migration.
        Migration {
            version: 6,
            sql: include_str!("fixtures/card_from_a250effd.sql"),
        },
    ];
    apply(&mut db, &path, &schemas).unwrap();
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
        INSERT INTO card(id,request_id,change_id,binding,request,options,urgent,state,created_at,expires_at) VALUES('card','request','change','aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa','{}','[]',0,'pending',1,2);
    "#).unwrap();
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
            let exists: bool = db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?1 COLLATE NOCASE)",
                    [&target],
                    |r| r.get(0),
                )
                .unwrap();
            assert!(exists, "{table} references absent table {target}");
        }
    }
}
