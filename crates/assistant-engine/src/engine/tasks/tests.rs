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
        result_request: false,
    }
}

fn count(engine: &Engine) -> usize {
    engine.tasks(&TaskQuery::default()).unwrap().items.len()
}

fn seed_workflow_wait(engine: &Engine, rt: &tokio::runtime::Runtime) -> String {
    let id = rt
        .block_on(engine.create_owner_task(edf(), morning()))
        .unwrap()
        .item
        .id;
    rt.block_on(engine.store.execute_batch_for_test(format!(
        r#"UPDATE task SET state='waiting', waiting_for='{{"reference":"F-1"}}',
               creator_kind='workflow', creator_id='budget', revision=1 WHERE id='{id}';
           INSERT INTO waiting_task_key(task_id,key,value) VALUES ('{id}','reference','F-1');"#
    )));
    id
}

fn wait_rows(engine: &Engine, id: &str) -> i64 {
    engine
        .store
        .text_for_test(Box::leak(
            format!(
                "SELECT CAST((SELECT count(*) FROM waiting_task_key WHERE task_id='{id}') AS TEXT)"
            )
            .into_boxed_str(),
        ))
        .unwrap()
        .parse()
        .unwrap()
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

// Given an empty engine
// When the coordinator creates a task asking for its result to be sent on Telegram, then
//   another without the request
// Then only the first carries the stored mark, its view exposes it, and the second keeps no
//   mark and no field
#[test]
fn the_coordinator_requests_the_result_on_telegram_when_creating_a_task() {
    let (_dir, engine) = engine();
    let rt = runtime();
    let marked = rt
        .block_on(engine.create_task(
            "coordinator",
            NewTask {
                result_request: true,
                ..edf()
            },
            morning(),
        ))
        .unwrap();
    let detail = serde_json::to_value(&marked).unwrap();
    assert_eq!(
        detail["result_request"],
        serde_json::json!(true),
        "{detail}"
    );
    assert_eq!(
        engine
            .store
            .text_for_test("SELECT (SELECT count(*) FROM task) || ':' || (SELECT count(*) FROM task_result_request)")
            .as_deref(),
        Some("1:1")
    );
    let plain = rt
        .block_on(engine.create_task("coordinator", edf(), morning()))
        .unwrap();
    let detail = serde_json::to_value(&plain).unwrap();
    assert!(detail.get("result_request").is_none(), "{detail}");
    assert_eq!(
        engine
            .store
            .text_for_test("SELECT (SELECT count(*) FROM task) || ':' || (SELECT count(*) FROM task_result_request)")
            .as_deref(),
        Some("2:1")
    );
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
            "due_at",
            NewTask {
                due_at: Some("2026-+1-11".into()),
                ..edf()
            },
        ),
        (
            "due_at",
            NewTask {
                due_at: Some("+026-12-11".into()),
                ..edf()
            },
        ),
        (
            "due_at",
            NewTask {
                due_at: Some("2026-12-08".into()),
                ..edf()
            },
        ),
        (
            "due_at",
            NewTask {
                due_at: Some("2026-12-09T08:00:00Z".into()),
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
// Then today's local date in the owner's zone is given with its weekday
#[test]
fn today_is_the_local_date_in_the_owners_zone() {
    let paris = assistant_core::time::zone::OwnerZone::default();
    assert_eq!(
        local_today(morning(), &paris).unwrap(),
        "2026-12-09 (Wednesday)"
    );
    // 23:30 UTC on 2026-12-09 is already the 10th in Paris, still the 9th in New York.
    let late = morning() + Duration::from_secs(14 * 3600 + 30 * 60);
    assert_eq!(local_today(late, &paris).unwrap(), "2026-12-10 (Thursday)");
    assert!(paris.set("America/New_York"));
    assert_eq!(local_today(late, &paris).unwrap(), "2026-12-09 (Wednesday)");
}

// Given an owner in Pacific/Auckland, where it is already the 9th at 22:00
// When tasks are created due on a date, then on the day before in that zone
// Then a date is that day's 23:59 there, and yesterday there is refused as past
#[test]
fn a_due_date_is_read_in_the_owners_zone() {
    let (_dir, engine) = engine();
    let rt = runtime();
    rt.block_on(engine.set_owner_zone("Pacific/Auckland"))
        .unwrap();
    let due = |date: &str| NewTask {
        due_at: Some(date.into()),
        ..edf()
    };
    let task = rt
        .block_on(engine.create_task("coordinator", due("2026-12-09"), morning()))
        .unwrap();
    assert_eq!(task.item.due_at.as_deref(), Some("2026-12-09T10:59:00Z"));
    assert!(
        rt.block_on(engine.create_task("coordinator", due("2026-12-08"), morning()))
            .is_err()
    );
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

// Given an engine at 2026-12-09 10:00 in Paris
// When a task is due today (by its end), and another yesterday
// Then today's date is accepted and the past one is refused as in the past
#[test]
fn a_due_date_in_the_past_is_refused_today_is_not() {
    let (_dir, engine) = engine();
    let rt = runtime();
    let today = NewTask {
        due_at: Some("2026-12-09".into()),
        ..edf()
    };
    assert!(
        rt.block_on(engine.create_task("coordinator", today, morning()))
            .is_ok()
    );
    let past = NewTask {
        due_at: Some("2026-12-08".into()),
        ..edf()
    };
    let Err(EngineError::Invalid(errors)) =
        rt.block_on(engine.create_task("coordinator", past, morning()))
    else {
        panic!("a past date was accepted");
    };
    assert_eq!(errors[0].message, "in the past: give a date from today on");
    assert_eq!(count(&engine), 1);
    // In the last minute of the day, past its 23:59, today is still today.
    let late = morning() + Duration::from_secs(13 * 3600 + 59 * 60 + 30);
    let today = NewTask {
        due_at: Some("2026-12-09".into()),
        ..edf()
    };
    assert!(
        rt.block_on(engine.create_task("coordinator", today, late))
            .is_ok()
    );
    assert_eq!(count(&engine), 2);
}

// Given tasks in each state the owner cannot finish from (done, failure, cancelled, running,
//   waiting) and one blocked
// When the owner finishes each at its current revision
// Then only the blocked one becomes done; every other is refused and keeps its state and
//   revision
#[test]
fn the_owner_refuses_to_finish_an_automated_wait_or_a_closed_or_running_task() {
    let (_dir, engine) = engine();
    let rt = runtime();
    let mut ids = Vec::new();
    for state in [
        "done",
        "failure",
        "cancelled",
        "running",
        "waiting",
        "blocked",
    ] {
        let created = rt
            .block_on(engine.create_task("coordinator", edf(), morning()))
            .unwrap();
        let id = created.item.id;
        let waiting = if state == "waiting" { "'{}'" } else { "NULL" };
        rt.block_on(engine.store.execute_batch_for_test(format!(
            "UPDATE task SET state='{state}', waiting_for={waiting}, revision=4, \
             ever_terminal=CASE WHEN '{state}' IN ('done','failure','cancelled') THEN 1 ELSE 0 END \
             WHERE id='{id}'"
        )));
        ids.push((state, id));
    }
    for (state, id) in &ids {
        let before = engine.task(id).unwrap().unwrap();
        let outcome = rt.block_on(engine.finish_task_as_owner(id, 4)).unwrap();
        if *state == "blocked" {
            let Finish::Done(done) = outcome else {
                panic!("a blocked task was not finished: {outcome:?}");
            };
            assert_eq!((done.item.state.as_str(), done.item.revision), ("done", 5));
        } else {
            assert_eq!(outcome, Finish::Refused, "{state}");
            assert_eq!(engine.task(id).unwrap().unwrap(), before, "{state}");
        }
    }
}

#[test]
fn an_indexed_wait_with_an_owner_shaped_payload_still_belongs_to_automation() {
    let (_dir, engine) = engine();
    let rt = runtime();
    let id = rt
        .block_on(engine.create_owner_task(edf(), morning()))
        .unwrap()
        .item
        .id;
    rt.block_on(engine.store.execute_batch_for_test(format!(
        r#"UPDATE task SET state='waiting', waiting_for='{{"kind":"owner","reason":"Receipt"}}', revision=1 WHERE id='{id}';
           INSERT INTO waiting_task_key VALUES ('{id}', 'kind', 'owner');"#
    )));
    let before = engine.task(&id).unwrap().unwrap();
    assert!(before.item.wait_reason.is_none());
    assert_eq!(
        rt.block_on(engine.finish_task_as_owner(&id, 1)).unwrap(),
        Finish::Refused
    );
    let resume = TaskEdit {
        state: Some("todo".into()),
        ..TaskEdit::default()
    };
    assert!(matches!(
        rt.block_on(engine.edit_task_as_owner(&id, 1, resume, morning()))
            .unwrap(),
        Edit::Refused(_)
    ));
    assert_eq!(engine.task(&id).unwrap().unwrap(), before);
}

// Given a workflow's structured wait
// When the owner moves it to done, cancelled or todo
// Then the state and revision move once, its index rows are gone and the task list shows no
//   waiting pairs
#[test]
fn the_owner_moves_a_workflow_wait_to_done_cancelled_or_todo() {
    use std::collections::BTreeMap;
    let (_dir, engine) = engine();
    let rt = runtime();
    for target in ["done", "cancelled", "todo"] {
        let id = seed_workflow_wait(&engine, &rt);
        let waiting = engine
            .tasks(&TaskQuery {
                state: Some("waiting".into()),
                ..TaskQuery::default()
            })
            .unwrap()
            .items;
        let item = waiting.iter().find(|task| task.id == id).unwrap();
        assert_eq!(
            item.waiting_pairs,
            Some(BTreeMap::from([("reference".into(), "F-1".into())]))
        );
        let outcome = rt
            .block_on(engine.edit_task_as_owner(
                &id,
                1,
                TaskEdit {
                    state: Some(target.into()),
                    ..TaskEdit::default()
                },
                morning(),
            ))
            .unwrap();
        let Edit::Edited(detail) = outcome else {
            panic!("{target}: {outcome:?}");
        };
        assert_eq!(detail.item.state, target);
        assert_eq!(detail.item.revision, 2);
        assert_eq!(detail.item.waiting_pairs, None);
        assert_eq!(detail.item.wait_reason, None);
        assert_eq!(wait_rows(&engine, &id), 0);
        let all = engine.tasks(&TaskQuery::default()).unwrap().items;
        let item = all.iter().find(|task| task.id == id).unwrap();
        assert_eq!(item.state, target);
        assert_eq!(item.revision, 2);
        assert_eq!(item.waiting_pairs, None);
        assert_eq!(item.wait_reason, None);
        let waiting = engine
            .tasks(&TaskQuery {
                state: Some("waiting".into()),
                ..TaskQuery::default()
            })
            .unwrap()
            .items;
        assert!(!waiting.iter().any(|task| task.id == id));
    }
}

// Given a workflow's structured wait
// When the owner marks it done through the finish path
// Then it is done at the next revision, its index rows are gone and the list shows no pairs
#[test]
fn the_owner_finishes_a_workflow_wait_through_finish_task() {
    let (_dir, engine) = engine();
    let rt = runtime();
    let id = seed_workflow_wait(&engine, &rt);
    let outcome = rt.block_on(engine.finish_task_as_owner(&id, 1)).unwrap();
    let Finish::Done(done) = outcome else {
        panic!("the workflow wait was not finished: {outcome:?}");
    };
    assert_eq!(done.item.state, "done");
    assert_eq!(done.item.revision, 2);
    assert_eq!(done.item.waiting_pairs, None);
    assert_eq!(done.item.wait_reason, None);
    assert_eq!(wait_rows(&engine, &id), 0);
    let item = engine
        .tasks(&TaskQuery::default())
        .unwrap()
        .items
        .into_iter()
        .find(|task| task.id == id)
        .unwrap();
    assert_eq!(item.state, "done");
    assert_eq!(item.revision, 2);
    assert_eq!(item.waiting_pairs, None);
    let waiting = engine
        .tasks(&TaskQuery {
            state: Some("waiting".into()),
            ..TaskQuery::default()
        })
        .unwrap()
        .items;
    assert!(!waiting.iter().any(|task| task.id == id));
}

// Given a workflow's structured wait
// When the owner changes another field, turns it into a manual wait, moves it to running, or
//   quotes a stale revision
// Then it is refused and nothing is written
#[test]
fn a_workflow_wait_refuses_other_edits_and_a_stale_revision() {
    let (_dir, engine) = engine();
    let rt = runtime();
    let id = seed_workflow_wait(&engine, &rt);
    let before = engine.task(&id).unwrap().unwrap();
    for edit in [
        TaskEdit {
            title: Some("Autre titre".into()),
            ..TaskEdit::default()
        },
        TaskEdit {
            description: Some("Autre description".into()),
            ..TaskEdit::default()
        },
        TaskEdit {
            category: Some("maison".into()),
            ..TaskEdit::default()
        },
        TaskEdit {
            due_at: Some(None),
            ..TaskEdit::default()
        },
        TaskEdit {
            assignee: Some("persona:budget".into()),
            ..TaskEdit::default()
        },
        TaskEdit {
            state: Some("waiting".into()),
            waiting_for: Some("Raison manuelle".into()),
            ..TaskEdit::default()
        },
        TaskEdit {
            state: Some("waiting".into()),
            ..TaskEdit::default()
        },
        TaskEdit {
            state: Some("running".into()),
            ..TaskEdit::default()
        },
    ] {
        let outcome = rt
            .block_on(engine.edit_task_as_owner(&id, 1, edit.clone(), morning()))
            .unwrap();
        assert!(matches!(outcome, Edit::Refused(_)), "{edit:?}: {outcome:?}");
        assert_eq!(engine.task(&id).unwrap().unwrap(), before, "{edit:?}");
        assert_eq!(wait_rows(&engine, &id), 1, "{edit:?}");
    }
    let outcome = rt
        .block_on(engine.edit_task_as_owner(
            &id,
            0,
            TaskEdit {
                state: Some("done".into()),
                ..TaskEdit::default()
            },
            morning(),
        ))
        .unwrap();
    assert_eq!(outcome, Edit::Changed);
    assert_eq!(engine.task(&id).unwrap().unwrap(), before);
    assert_eq!(wait_rows(&engine, &id), 1);
}

// Given an engine whose host runs four personas
// When the owner creates a task, for itself and for a persona, and for an unknown persona
// Then the first two exist with the owner as creator, owner provenance, state todo; the
//   unknown persona is refused naming the assignee, nothing written
#[test]
fn the_owner_creates_tasks_for_itself_or_a_persona() {
    let (_dir, engine) = engine();
    engine.set_personas(["coordinator", "budget", "ops", "shopper"]);
    let rt = runtime();
    let mine = rt
        .block_on(engine.create_owner_task(edf(), morning()))
        .unwrap();
    assert_eq!(
        (
            mine.item.creator.kind.as_str(),
            mine.item.creator.id.as_deref()
        ),
        ("owner", None)
    );
    assert_eq!(serde_json::to_value(mine.item.provenance).unwrap(), "owner");
    let theirs = rt
        .block_on(engine.create_owner_task(
            NewTask {
                assignee: "persona:shopper".into(),
                ..edf()
            },
            morning(),
        ))
        .unwrap();
    assert_eq!(theirs.item.assignee.id.as_deref(), Some("shopper"));
    assert_eq!(theirs.item.state, "todo");
    let Err(EngineError::Invalid(errors)) = rt.block_on(engine.create_owner_task(
        NewTask {
            assignee: "persona:nobody".into(),
            ..edf()
        },
        morning(),
    )) else {
        panic!("an unknown persona was accepted");
    };
    assert_eq!(errors[0].path, "assignee");
    assert_eq!(count(&engine), 2);
}

// Given a task the owner created
// When the owner edits its fields, cancels it, reopens it, finishes it, and tries an edit on an
//   old revision, an invalid field, a move to running, an empty edit
// Then each applied edit bumps the revision once and is read back; the old revision is
//   Changed, an invalid field or empty edit is Invalid, running is not even a word, and a
//   running or waiting task, a suggestion or an incident is refused untouched
#[test]
fn the_owner_edits_and_moves_an_ordinary_task() {
    let (_dir, engine) = engine();
    engine.set_personas(["coordinator", "budget"]);
    let rt = runtime();
    let task = rt
        .block_on(engine.create_owner_task(edf(), morning()))
        .unwrap();
    let id = task.item.id.clone();
    let edit =
        |revision, edit| rt.block_on(engine.edit_task_as_owner(&id, revision, edit, morning()));
    let Edit::Edited(edited) = edit(
        0,
        TaskEdit {
            title: Some(" Payer EDF et Engie ".into()),
            category: Some("maison".into()),
            due_at: Some(None),
            assignee: Some("persona:budget".into()),
            ..TaskEdit::default()
        },
    )
    .unwrap() else {
        panic!("not edited");
    };
    assert_eq!(edited.item.title, "Payer EDF et Engie");
    assert_eq!(edited.item.category, "maison");
    assert_eq!(edited.item.due_at, None);
    assert_eq!(edited.item.assignee.id.as_deref(), Some("budget"));
    assert_eq!(edited.item.description, "La facture de décembre.");
    assert_eq!(edited.item.revision, 1);
    assert_eq!(
        edit(
            0,
            TaskEdit {
                title: Some("x".into()),
                ..TaskEdit::default()
            }
        )
        .unwrap(),
        Edit::Changed
    );
    for (bad, path) in [
        (
            TaskEdit {
                title: Some("  ".into()),
                ..TaskEdit::default()
            },
            "title",
        ),
        (
            TaskEdit {
                due_at: Some(Some("2020-01-01".into())),
                ..TaskEdit::default()
            },
            "due_at",
        ),
        (
            TaskEdit {
                assignee: Some("persona:nobody".into()),
                ..TaskEdit::default()
            },
            "assignee",
        ),
        (
            TaskEdit {
                state: Some("running".into()),
                ..TaskEdit::default()
            },
            "state",
        ),
        (TaskEdit::default(), ""),
    ] {
        let Err(EngineError::Invalid(errors)) = edit(1, bad.clone()) else {
            panic!("{bad:?} was accepted");
        };
        assert_eq!(errors[0].path, path, "{bad:?}");
    }
    let state = |revision, word: &str| match edit(
        revision,
        TaskEdit {
            state: Some(word.into()),
            ..TaskEdit::default()
        },
    )
    .unwrap()
    {
        Edit::Edited(task) => (task.item.state, task.item.revision),
        other => panic!("{word}: {other:?}"),
    };
    assert_eq!(state(1, "cancelled"), ("cancelled".into(), 2));
    assert_eq!(state(2, "todo"), ("todo".into(), 3));
    assert_eq!(state(3, "done"), ("done".into(), 4));
    assert_eq!(state(4, "todo"), ("todo".into(), 5));
    assert_eq!(
        engine.task(&id).unwrap().unwrap().item.title,
        "Payer EDF et Engie"
    );
    for state in ["running", "waiting"] {
        let other = rt
            .block_on(engine.create_owner_task(edf(), morning()))
            .unwrap()
            .item
            .id;
        let waiting = if state == "waiting" { "'{}'" } else { "NULL" };
        rt.block_on(engine.store.execute_batch_for_test(format!(
            "UPDATE task SET state='{state}', waiting_for={waiting}, revision=4 WHERE id='{other}'"
        )));
        let before = engine.task(&other).unwrap().unwrap();
        for change in [
            TaskEdit {
                title: Some("x".into()),
                ..TaskEdit::default()
            },
            TaskEdit {
                state: Some("cancelled".into()),
                ..TaskEdit::default()
            },
        ] {
            let outcome = rt
                .block_on(engine.edit_task_as_owner(&other, 4, change, morning()))
                .unwrap();
            assert!(matches!(outcome, Edit::Refused(_)), "{state}: {outcome:?}");
        }
        assert_eq!(engine.task(&other).unwrap().unwrap(), before, "{state}");
    }
}

// Given a task A and a task B that names A as its predecessor
// When the owner lists and edits them
// Then B exposes A's id, title and state; a missing predecessor, a self-reference and a cycle
//   are refused at `after` inside the write transaction without writing; removing the
//   dependency and naming a new one both work; more than eight or repeated ids are refused
#[test]
fn a_task_names_existing_predecessors_without_a_cycle() {
    use assistant_api::web::TaskDependencyItem;
    let (_dir, engine) = engine();
    let rt = runtime();
    let a = rt
        .block_on(engine.create_owner_task(edf(), morning()))
        .unwrap();
    let b = rt
        .block_on(engine.create_owner_task_after(
            NewTask {
                title: "Relire EDF".into(),
                ..edf()
            },
            vec![a.item.id.clone()],
            morning(),
        ))
        .unwrap();
    assert_eq!(
        b.item.after,
        [TaskDependencyItem {
            id: a.item.id.clone(),
            title: "Payer EDF".into(),
            state: "todo".into(),
        }]
    );
    let listed = engine.tasks(&TaskQuery::default()).unwrap();
    let listed_b = listed.items.iter().find(|t| t.id == b.item.id).unwrap();
    assert_eq!(listed_b.after, b.item.after);

    let Err(EngineError::Invalid(errors)) =
        rt.block_on(engine.create_owner_task_after(edf(), vec!["absent".into()], morning()))
    else {
        panic!("a missing predecessor was accepted");
    };
    assert_eq!(errors[0].path, "after");
    assert!(errors[0].message.contains("does not exist"), "{errors:?}");

    let cycle = TaskEdit {
        after: Some(vec![b.item.id.clone()]),
        ..TaskEdit::default()
    };
    let Err(EngineError::Invalid(errors)) =
        rt.block_on(engine.edit_task_as_owner(&a.item.id, 0, cycle, morning()))
    else {
        panic!("a cycle was accepted");
    };
    assert_eq!(errors[0].path, "after");
    assert!(errors[0].message.contains("cycle"), "{errors:?}");
    assert!(
        engine
            .task(&a.item.id)
            .unwrap()
            .unwrap()
            .item
            .after
            .is_empty()
    );

    let own = TaskEdit {
        after: Some(vec![b.item.id.clone()]),
        ..TaskEdit::default()
    };
    let Err(EngineError::Invalid(errors)) =
        rt.block_on(engine.edit_task_as_owner(&b.item.id, 0, own, morning()))
    else {
        panic!("a self-reference was accepted");
    };
    assert_eq!(errors[0].path, "after");
    assert!(errors[0].message.contains("itself"), "{errors:?}");

    let removed = TaskEdit {
        after: Some(vec![]),
        ..TaskEdit::default()
    };
    let Edit::Edited(removed) = rt
        .block_on(engine.edit_task_as_owner(&b.item.id, 0, removed, morning()))
        .unwrap()
    else {
        panic!("removing the dependency was refused");
    };
    assert!(removed.item.after.is_empty());
    assert_eq!(removed.item.revision, 1);

    let edited = TaskEdit {
        after: Some(vec![b.item.id.clone()]),
        ..TaskEdit::default()
    };
    let Edit::Edited(edited) = rt
        .block_on(engine.edit_task_as_owner(&a.item.id, 0, edited, morning()))
        .unwrap()
    else {
        panic!("a predecessor was refused once the cycle was gone");
    };
    assert_eq!(edited.item.after[0].id, b.item.id);

    let too_many: Vec<String> = (0..9).map(|i| format!("task-{i}")).collect();
    let Err(EngineError::Invalid(errors)) =
        rt.block_on(engine.create_owner_task_after(edf(), too_many, morning()))
    else {
        panic!("nine predecessors were accepted");
    };
    assert_eq!(errors[0].path, "after");
    let repeated = vec![a.item.id.clone(), a.item.id.clone()];
    let Err(EngineError::Invalid(errors)) =
        rt.block_on(engine.create_owner_task_after(edf(), repeated, morning()))
    else {
        panic!("a repeated predecessor was accepted");
    };
    assert_eq!(errors[0].path, "after");
}

// Given A, B waiting for A and C waiting for B
// When the owner makes A wait for C, or names a missing predecessor on edit
// Then the transitive cycle and the missing predecessor are refused at `after`, nothing written
#[test]
fn a_transitive_cycle_and_a_missing_predecessor_are_refused_on_edit() {
    let (_dir, engine) = engine();
    let rt = runtime();
    let a = rt
        .block_on(engine.create_owner_task(edf(), morning()))
        .unwrap()
        .item
        .id;
    let b = rt
        .block_on(engine.create_owner_task_after(edf(), vec![a.clone()], morning()))
        .unwrap()
        .item
        .id;
    let c = rt
        .block_on(engine.create_owner_task_after(edf(), vec![b.clone()], morning()))
        .unwrap()
        .item
        .id;
    let cycle = TaskEdit {
        after: Some(vec![c]),
        ..TaskEdit::default()
    };
    let Err(EngineError::Invalid(errors)) =
        rt.block_on(engine.edit_task_as_owner(&a, 0, cycle, morning()))
    else {
        panic!("a transitive cycle was accepted");
    };
    assert_eq!(errors[0].path, "after");
    assert!(errors[0].message.contains("cycle"), "{errors:?}");
    assert!(engine.task(&a).unwrap().unwrap().item.after.is_empty());
    let missing = TaskEdit {
        after: Some(vec!["absent".into()]),
        ..TaskEdit::default()
    };
    let Err(EngineError::Invalid(errors)) =
        rt.block_on(engine.edit_task_as_owner(&b, 0, missing, morning()))
    else {
        panic!("a missing predecessor was accepted on edit");
    };
    assert_eq!(errors[0].path, "after");
    assert!(errors[0].message.contains("does not exist"), "{errors:?}");
    assert_eq!(
        engine.task(&b).unwrap().unwrap().item.after[0].id,
        a,
        "the refused edit left the predecessor list unchanged"
    );
}

// Given a failed task assigned to a persona and one assigned to the owner
// When the owner moves each back to do, then gives the persona's to another persona, then to
//   himself
// Then his own reopens; the persona's is refused untouched, stays failed for the other persona,
//   where automatic tasks do not start it, and reopens once it is his
#[test]
fn a_failed_persona_task_is_relaunched_not_reopened_while_the_owners_reopens() {
    let (_dir, engine) = engine();
    engine.set_personas(["coordinator", "budget"]);
    let rt = runtime();
    let create = |assignee: &str| {
        let task = NewTask {
            assignee: assignee.into(),
            ..edf()
        };
        rt.block_on(engine.create_owner_task(task, morning()))
            .unwrap()
            .item
            .id
    };
    let (theirs, mine) = (create("persona:budget"), create("owner"));
    rt.block_on(engine.store.execute_batch_for_test(format!(
        "UPDATE task SET state='failure', ever_terminal=1, revision=1 WHERE id IN ('{theirs}','{mine}')"
    )));
    let edit = |id: &str, revision: u64, edit: TaskEdit| {
        rt.block_on(engine.edit_task_as_owner(id, revision, edit, morning()))
            .unwrap()
    };
    let reopen = || TaskEdit {
        state: Some("todo".into()),
        ..TaskEdit::default()
    };
    let give = |assignee: &str| TaskEdit {
        assignee: Some(assignee.into()),
        ..TaskEdit::default()
    };
    let seen = |id: &str| {
        let item = engine.task(id).unwrap().unwrap().item;
        (item.state, item.revision)
    };
    assert!(matches!(edit(&mine, 1, reopen()), Edit::Edited(_)));
    assert_eq!(seen(&mine), ("todo".into(), 2));

    assert!(matches!(edit(&theirs, 1, reopen()), Edit::Refused(_)));
    assert_eq!(seen(&theirs), ("failure".into(), 1));
    let given = edit(&theirs, 1, give("persona:coordinator"));
    assert!(matches!(given, Edit::Edited(_)), "{given:?}");
    assert_eq!(seen(&theirs), ("failure".into(), 2));
    let personas = ["coordinator".to_owned(), "budget".to_owned()];
    let started = rt
        .block_on(engine.claim_auto_task(&personas, 1, 4, 6, "auto", Duration::from_secs(60)))
        .unwrap();
    assert!(started.is_none(), "{started:?}");
    assert!(matches!(edit(&theirs, 2, reopen()), Edit::Refused(_)));

    assert!(matches!(edit(&theirs, 2, give("owner")), Edit::Edited(_)));
    assert!(matches!(edit(&theirs, 3, reopen()), Edit::Edited(_)));
    assert_eq!(seen(&theirs), ("todo".into(), 4));
}

// Given two blocked tasks with a recorded reason, a result and evidence
// When the owner finishes one and moves the other back to todo
// Then neither detail keeps the block reason, while its result and evidence stay
#[test]
fn leaving_blocked_or_failed_clears_the_recorded_reason() {
    let (_dir, engine) = engine();
    let rt = runtime();
    let finished = rt
        .block_on(engine.create_owner_task(edf(), morning()))
        .unwrap()
        .item
        .id;
    let reopened = rt
        .block_on(engine.create_owner_task(edf(), morning()))
        .unwrap()
        .item
        .id;
    rt.block_on(engine.store.execute_batch_for_test(format!(
        "UPDATE task SET state='blocked', block_reason='attend une pièce', revision=1, \
         result='{{\"note\":\"gardé\"}}', evidence='[\"mail:abc\"]' \
         WHERE id IN ('{finished}','{reopened}')"
    )));
    let outcome = rt
        .block_on(engine.finish_task_as_owner(&finished, 1))
        .unwrap();
    assert!(matches!(outcome, Finish::Done(_)), "{outcome:?}");
    let done = engine.task(&finished).unwrap().unwrap();
    assert_eq!(done.block_reason, None);
    assert!(done.result.is_some());
    assert_eq!(done.evidence, ["mail:abc"]);
    let edited = rt
        .block_on(engine.edit_task_as_owner(
            &reopened,
            1,
            TaskEdit {
                state: Some("todo".into()),
                ..TaskEdit::default()
            },
            morning(),
        ))
        .unwrap();
    assert!(matches!(edited, Edit::Edited(_)), "{edited:?}");
    let todo = engine.task(&reopened).unwrap().unwrap();
    assert_eq!(todo.block_reason, None);
    assert!(todo.result.is_some());
    assert_eq!(todo.evidence, ["mail:abc"]);
}
