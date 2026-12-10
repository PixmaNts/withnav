use super::*;
use crate::demo;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// 2026-12-09 10:00 in Paris (UTC+1), outside quiet hours.
fn morning() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_796_806_800)
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

/// A demo home seeded once, then opened for reading.
fn seeded() -> (tempfile::TempDir, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    std::fs::write(demo::marker(&path), "demo\n").unwrap();
    let report = runtime().block_on(demo::seed(&path, morning())).unwrap();
    assert_eq!(report.tasks_created, 3);
    assert_eq!(report.cards_created, 1);
    (dir, Engine::open(&path).unwrap())
}

fn counts(engine: &Engine) -> (usize, usize) {
    (
        engine.tasks(&TaskQuery::default()).unwrap().items.len(),
        engine.cards(&CardQuery::default()).unwrap().items.len(),
    )
}

fn ids(page: &Page<TaskItem>) -> Vec<&str> {
    page.items.iter().map(|t| t.id.as_str()).collect()
}

fn query(f: impl FnOnce(&mut TaskQuery)) -> TaskQuery {
    let mut query = TaskQuery::default();
    f(&mut query);
    query
}

#[test]
fn a_fresh_engine_lists_nothing_at_watermark_zero() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::open(dir.path().join("engine.db")).unwrap();
    let tasks = engine.tasks(&TaskQuery::default()).unwrap();
    assert!(tasks.items.is_empty());
    assert_eq!(tasks.next_cursor, None);
    assert_eq!(tasks.watermark, 0);
    let cards = engine.cards(&CardQuery::default()).unwrap();
    assert!(cards.items.is_empty());
    assert_eq!(engine.task("missing").unwrap(), None);
    assert_eq!(engine.card("missing").unwrap(), None);
}

#[test]
fn demo_seed_lists_its_tasks_newest_first_and_one_pending_card_once() {
    let (dir, engine) = seeded();
    engine.close();
    let path = dir.path().join("engine.db");
    let again = runtime().block_on(demo::seed(&path, morning())).unwrap();
    assert_eq!(again, demo::DemoReport::default());
    let engine = Engine::open(&path).unwrap();
    let tasks = engine.tasks(&TaskQuery::default()).unwrap();
    assert_eq!(
        ids(&tasks),
        ["demo-task-parcel", "demo-task-insurance", "demo-task-edf"]
    );
    let edf = &tasks.items[2];
    assert_eq!(edf.state, "todo");
    assert_eq!(edf.revision, 0);
    assert_eq!(edf.source_label.as_deref(), Some(demo::DEMO_LABEL));
    assert_eq!(edf.provenance, assistant_api::web::Provenance::Workflow);
    assert_eq!(edf.due_at.as_deref(), Some("2026-12-12T09:00:00Z"));
    assert_eq!(
        tasks.items[1].provenance,
        assistant_api::web::Provenance::Owner
    );
    assert_eq!(
        tasks.items[0].assignee,
        assistant_api::web::Party {
            kind: "persona".into(),
            id: Some("shopper".into())
        }
    );
    let cards = engine.cards(&CardQuery::default()).unwrap();
    assert_eq!(cards.items.len(), 1);
    let card = &cards.items[0];
    assert_eq!(card.id, "demo-card-edf");
    assert_eq!(card.state, "pending");
    assert_eq!(
        card.subject,
        assistant_api::web::CardSubject::Change {
            change_id: "demo-change-edf".into()
        }
    );
    assert_eq!(card.request["demo"], true);
    assert_eq!(card.options, ["Activer"]);
    assert_eq!(card.binding.len(), 64);
    assert_eq!(card.created_at, "2026-12-09T09:00:00Z");
    assert_eq!(card.expires_at, "2026-12-09T10:00:00Z");
    assert_eq!(card.answered_at, None);
    assert_eq!(engine.card("demo-card-edf").unwrap().as_ref(), Some(card));
    let detail = engine.task("demo-task-edf").unwrap().unwrap();
    assert_eq!(&detail.item, edf);
    assert_eq!(detail.data, Some(serde_json::json!({"demo": true})));
    assert!(detail.required_rights.is_empty() && detail.evidence.is_empty());
}

#[test]
fn filters_are_equality_on_list_fields() {
    let (_dir, engine) = seeded();
    let list = |q: TaskQuery| engine.tasks(&q).unwrap();
    assert_eq!(
        list(query(|q| q.state = Some("todo".into()))).items.len(),
        3
    );
    assert!(
        list(query(|q| q.state = Some("done".into())))
            .items
            .is_empty()
    );
    assert_eq!(
        ids(&list(query(|q| q.assignee = Some("owner".into())))),
        ["demo-task-insurance", "demo-task-edf"]
    );
    assert_eq!(
        ids(&list(
            query(|q| q.assignee = Some("persona:shopper".into()))
        )),
        ["demo-task-parcel"]
    );
    assert!(
        list(query(|q| q.assignee = Some("unassigned".into())))
            .items
            .is_empty()
    );
    assert_eq!(
        ids(&list(query(|q| q.category = Some("maison".into())))),
        ["demo-task-insurance"]
    );
    let pending = CardQuery {
        state: Some("pending".into()),
        ..CardQuery::default()
    };
    assert_eq!(engine.cards(&pending).unwrap().items.len(), 1);
    let expired = CardQuery {
        state: Some("expired".into()),
        ..CardQuery::default()
    };
    assert!(engine.cards(&expired).unwrap().items.is_empty());
}

#[test]
fn invalid_queries_name_every_bad_parameter() {
    let (_dir, engine) = seeded();
    let bad = query(|q| {
        q.state = Some("open".into());
        q.assignee = Some("persona:".into());
        q.category = Some(String::new());
        q.cursor = Some("01".into());
        q.limit = Some(201);
    });
    let Err(EngineError::Invalid(errors)) = engine.tasks(&bad) else {
        panic!("expected invalid");
    };
    let paths: Vec<_> = errors.iter().map(|e| e.path.as_str()).collect();
    assert_eq!(paths, ["state", "assignee", "category", "cursor", "limit"]);
    assert!(errors.iter().all(|e| e.code == "invalid_query"));
    for cursor in ["0", "-3", "x"] {
        let bad = CardQuery {
            cursor: Some(cursor.into()),
            limit: Some(0),
            ..CardQuery::default()
        };
        let Err(EngineError::Invalid(errors)) = engine.cards(&bad) else {
            panic!("expected invalid");
        };
        assert_eq!(errors.len(), 2);
    }
}

#[test]
fn keyset_pages_follow_the_creation_order_without_gaps() {
    let (_dir, engine) = seeded();
    let first = engine.tasks(&query(|q| q.limit = Some(2))).unwrap();
    assert_eq!(ids(&first), ["demo-task-parcel", "demo-task-insurance"]);
    let cursor = first.next_cursor.clone().expect("a second page");
    let second = engine
        .tasks(&query(|q| {
            q.limit = Some(2);
            q.cursor = Some(cursor);
        }))
        .unwrap();
    assert_eq!(ids(&second), ["demo-task-edf"]);
    assert_eq!(second.next_cursor, None);
    let exact = engine.tasks(&query(|q| q.limit = Some(3))).unwrap();
    assert_eq!(exact.next_cursor, None);
}

#[test]
fn reopening_shows_the_same_ids_and_revisions() {
    let (dir, engine) = seeded();
    let before = engine.tasks(&TaskQuery::default()).unwrap();
    let cards = engine.cards(&CardQuery::default()).unwrap();
    engine.close();
    let reopened = Engine::open(dir.path().join("engine.db")).unwrap();
    assert_eq!(reopened.tasks(&TaskQuery::default()).unwrap(), before);
    assert_eq!(reopened.cards(&CardQuery::default()).unwrap(), cards);
}

#[test]
fn seeding_an_unmarked_engine_is_refused_before_anything_is_opened_or_written() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let refused = runtime().block_on(demo::seed(&path, morning()));
    assert!(
        matches!(refused, Err(EngineError::NotDemo(_))),
        "{refused:?}"
    );
    assert!(!path.exists());
    // An existing engine without the marker keeps exactly its rows.
    Engine::open(&path).unwrap().close();
    let refused = runtime().block_on(demo::seed(&path, morning()));
    assert!(
        matches!(refused, Err(EngineError::NotDemo(_))),
        "{refused:?}"
    );
    let engine = Engine::open(&path).unwrap();
    assert_eq!(counts(&engine), (0, 0));
}

#[test]
fn an_open_engine_holds_its_file_against_seeding_and_a_second_open() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    std::fs::write(demo::marker(&path), "demo\n").unwrap();
    let engine = Engine::open(&path).unwrap();
    let refused = runtime().block_on(demo::seed(&path, morning()));
    assert!(matches!(refused, Err(EngineError::InUse(_))), "{refused:?}");
    assert!(
        refused
            .unwrap_err()
            .to_string()
            .contains("stop `assistant serve`")
    );
    assert!(matches!(Engine::open(&path), Err(EngineError::InUse(_))));
    assert_eq!(counts(&engine), (0, 0));
    // A clone keeps the file held; closing the last handle releases it at once.
    let clone = engine.clone();
    engine.close();
    assert!(matches!(Engine::open(&path), Err(EngineError::InUse(_))));
    clone.close();
    let report = runtime().block_on(demo::seed(&path, morning())).unwrap();
    assert_eq!((report.tasks_created, report.cards_created), (3, 1));
}
