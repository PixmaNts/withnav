use super::*;
use crate::Engine;
use assistant_api::web::TaskQuery;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// 2026-12-09 10:00 in Paris (UTC+1), a Wednesday.
fn morning() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_796_806_800)
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn engine() -> (tempfile::TempDir, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::open(dir.path().join("engine.db")).unwrap();
    (dir, engine)
}

fn edf() -> NewTask {
    NewTask {
        title: "Payer EDF".into(),
        description: "La facture de décembre.".into(),
        category: "factures".into(),
        due_at: Some("2026-12-11".into()),
        assignee: "owner".into(),
    }
}

fn count(engine: &Engine) -> usize {
    engine.tasks(&TaskQuery::default()).unwrap().items.len()
}

// Given an empty engine
// When the coordinator creates a task for the owner due on a local date
// Then one todo task exists with an engine id, the coordinator as creator, the owner as
//   assignee, and a due instant at the end of that day in Paris
#[test]
fn a_persona_creates_a_task_for_the_owner() {
    let (_dir, engine) = engine();
    let created = runtime()
        .block_on(engine.create_task("coordinator", edf(), morning()))
        .unwrap();
    let item = &created.item;
    assert!(item.id.starts_with("task-"), "{}", item.id);
    assert_eq!(item.title, "Payer EDF");
    assert_eq!(item.description, "La facture de décembre.");
    assert_eq!(item.category, "factures");
    assert_eq!((item.kind.as_str(), item.state.as_str()), ("task", "todo"));
    assert_eq!(
        (item.creator.kind.as_str(), item.creator.id.as_deref()),
        ("persona", Some("coordinator"))
    );
    assert_eq!(
        (item.assignee.kind.as_str(), item.assignee.id.as_deref()),
        ("owner", None)
    );
    // 23:59 in Paris, UTC+1 in December.
    assert_eq!(item.due_at.as_deref(), Some("2026-12-11T22:59:00Z"));
    assert_eq!(item.revision, 0);
    let listed = engine.tasks(&TaskQuery::default()).unwrap();
    assert_eq!(listed.items.len(), 1);
    assert_eq!(listed.items[0], created.item);
    assert_eq!(engine.task(&item.id).unwrap().unwrap(), created);
}

// Given an engine
// When tasks are created with an RFC 3339 due instant, with none, and for another persona
// Then each keeps exactly what was given, and every id is distinct
#[test]
fn due_instants_assignees_and_ids() {
    let (_dir, engine) = engine();
    let rt = runtime();
    let exact = NewTask {
        due_at: Some("2026-12-12T09:00:00+01:00".into()),
        ..edf()
    };
    let exact = rt
        .block_on(engine.create_task("coordinator", exact, morning()))
        .unwrap();
    assert_eq!(exact.item.due_at.as_deref(), Some("2026-12-12T08:00:00Z"));
    let none = NewTask {
        due_at: None,
        assignee: "persona:shopper".into(),
        ..edf()
    };
    let none = rt
        .block_on(engine.create_task("coordinator", none, morning()))
        .unwrap();
    assert_eq!(none.item.due_at, None);
    assert_eq!(
        (
            none.item.assignee.kind.as_str(),
            none.item.assignee.id.as_deref()
        ),
        ("persona", Some("shopper"))
    );
    let again = rt
        .block_on(engine.create_task("coordinator", edf(), morning()))
        .unwrap();
    assert_ne!(exact.item.id, none.item.id);
    assert_ne!(exact.item.id, again.item.id);
    assert_ne!(none.item.id, again.item.id);
    assert_eq!(count(&engine), 3);
}

// Given an engine holding one task
// When a creation is refused for each invalid field
// Then each refusal names the field, and no row is added
#[test]
fn invalid_fields_are_refused_without_a_row() {
    let (_dir, engine) = engine();
    let rt = runtime();
    rt.block_on(engine.create_task("coordinator", edf(), morning()))
        .unwrap();
    let cases: Vec<(&str, NewTask)> = vec![
        (
            "title",
            NewTask {
                title: "  ".into(),
                ..edf()
            },
        ),
        (
            "title",
            NewTask {
                title: "x".repeat(MAX_TITLE + 1),
                ..edf()
            },
        ),
        (
            "description",
            NewTask {
                description: "x".repeat(MAX_DESCRIPTION + 1),
                ..edf()
            },
        ),
        (
            "category",
            NewTask {
                category: String::new(),
                ..edf()
            },
        ),
        (
            "due_at",
            NewTask {
                due_at: Some("vendredi".into()),
                ..edf()
            },
        ),
        (
            "due_at",
            NewTask {
                due_at: Some("2026-02-30".into()),
                ..edf()
            },
        ),
        (
            "assignee",
            NewTask {
                assignee: "unassigned".into(),
                ..edf()
            },
        ),
        (
            "assignee",
            NewTask {
                assignee: "persona:".into(),
                ..edf()
            },
        ),
    ];
    for (path, task) in cases {
        let Err(EngineError::Invalid(errors)) =
            rt.block_on(engine.create_task("coordinator", task, morning()))
        else {
            panic!("{path} was accepted");
        };
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(errors[0].path, path, "{errors:?}");
        assert_eq!(errors[0].code, "invalid_task");
    }
    let Err(EngineError::Invalid(errors)) = rt.block_on(engine.create_task("", edf(), morning()))
    else {
        panic!("an empty creator was accepted");
    };
    assert_eq!(errors[0].path, "creator");
    assert_eq!(count(&engine), 1);
}

// Given an instant
// Then today's local date in Paris is given with its weekday
#[test]
fn today_is_the_local_date_in_paris() {
    assert_eq!(local_today(morning()).unwrap(), "2026-12-09 (Wednesday)");
    // 23:30 UTC on 2026-12-09 is already the 10th in Paris.
    let late = morning() + Duration::from_secs(14 * 3600 + 30 * 60);
    assert_eq!(local_today(late).unwrap(), "2026-12-10 (Thursday)");
}

// Given a task the coordinator created for the owner
// When the owner finishes it with a stale revision, then with the current one, then again,
//   and finishes a task that does not exist
// Then only the current revision closes it, once, as done with the next revision; the stale
//   and repeated attempts and the missing task change nothing
#[test]
fn the_owner_finishes_a_task_at_its_revision() {
    let (_dir, engine) = engine();
    let rt = runtime();
    let created = rt
        .block_on(engine.create_task("coordinator", edf(), morning()))
        .unwrap();
    let id = created.item.id.clone();
    assert_eq!(
        rt.block_on(engine.finish_task_as_owner(&id, 7)).unwrap(),
        Finish::Changed
    );
    assert_eq!(engine.task(&id).unwrap().unwrap(), created);
    let Finish::Done(done) = rt.block_on(engine.finish_task_as_owner(&id, 0)).unwrap() else {
        panic!("the current revision did not finish the task");
    };
    assert_eq!((done.item.state.as_str(), done.item.revision), ("done", 1));
    assert_eq!(engine.task(&id).unwrap().unwrap(), *done);
    assert_eq!(
        rt.block_on(engine.finish_task_as_owner(&id, 1)).unwrap(),
        Finish::Refused
    );
    assert_eq!(engine.task(&id).unwrap().unwrap(), *done);
    assert_eq!(
        rt.block_on(engine.finish_task_as_owner("task-missing", 0))
            .unwrap(),
        Finish::Missing
    );
    assert_eq!(count(&engine), 1);
}
