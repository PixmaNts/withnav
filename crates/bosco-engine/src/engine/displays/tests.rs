use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::*;
use crate::ports::clock::Clock;
use crate::test_support::clock::ControlledClock;
use crate::{DelegationEnd, StopScheduledTask};
use serde_json::json;

const LEASE: Duration = Duration::from_secs(660);

fn at(text: &str) -> SystemTime {
    let at =
        time::OffsetDateTime::parse(text, &time::format_description::well_known::Rfc3339).unwrap();
    UNIX_EPOCH + Duration::from_secs(at.unix_timestamp().unsigned_abs())
}

fn engine(now: &str) -> (tempfile::TempDir, Engine, ControlledClock) {
    let dir = tempfile::tempdir().unwrap();
    let clock = ControlledClock::new(at(now));
    let engine =
        Engine::open_with_clock(dir.path().join("engine.db"), Arc::new(clock.clone())).unwrap();
    engine.set_personas(["coordinator", "budget"]);
    (dir, engine, clock)
}

fn answer(summary: &str) -> Answer {
    serde_json::from_value(json!({"display": {"title": "Courses", "summary": summary, "blocks": [{"type": "text", "text": "x"}]},
        "reads": [null], "author": "coordinator", "model": "m", "at": "2026-12-23T10:00:00Z"})).unwrap()
}

fn keep(mode: &str, rhythm: Option<Rhythm>) -> KeepDisplay {
    KeepDisplay {
        name: " Mes courses ".into(),
        place: "today".into(),
        mode: mode.into(),
        answer: answer("En hausse."),
        recipe: (mode != "as_is").then(|| json!({"reads": []})),
        source: AnswerRef {
            persona: "coordinator".into(),
            conversation: "c".into(),
            call: "call-1".into(),
        },
        question: "Montre mes courses".into(),
        rhythm,
    }
}

fn refused(result: Result<KeptDisplay, EngineError>) -> Vec<String> {
    match result {
        Err(EngineError::Invalid(errors)) => errors.into_iter().map(|e| e.path).collect(),
        other => panic!("refused, not {other:?}"),
    }
}

// Given a copy the owner keeps
// When he renames it, moves it to its own page, then removes it
// Then each is what the list shows, in the order kept, and a removed one cannot be changed
#[tokio::test]
async fn a_copy_is_kept_renamed_moved_and_removed() {
    let (_dir, engine, clock) = engine("2026-12-23T10:00:00Z");
    let copy = engine.keep_display(keep("as_is", None)).await.unwrap();
    assert_eq!(
        (copy.name.as_str(), copy.place.as_str(), copy.mode.as_str()),
        ("Mes courses", "today", "as_is")
    );
    assert_eq!(
        (copy.read_at.as_str(), &copy.scheduled_task, &copy.failure),
        ("2026-12-23T10:00:00Z", &None, &None)
    );
    clock.advance(Duration::from_secs(60));
    let second = engine.keep_display(keep("recomputed", None)).await.unwrap();
    let change = ChangeKept {
        name: Some("Courses".into()),
        place: Some("page".into()),
    };
    let changed = engine
        .change_kept_display(&copy.id, change)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (changed.name.as_str(), changed.place.as_str()),
        ("Courses", "page")
    );
    assert_eq!(
        engine
            .kept_displays()
            .unwrap()
            .iter()
            .map(|k| k.id.clone())
            .collect::<Vec<_>>(),
        [copy.id.clone(), second.id]
    );
    assert!(engine.remove_kept_display(&copy.id).await.unwrap());
    assert!(!engine.remove_kept_display(&copy.id).await.unwrap());
    assert!(
        engine
            .change_kept_display(&copy.id, ChangeKept::default())
            .await
            .unwrap()
            .is_none()
    );
}

// Given what a page could send wrong
// When it keeps or changes a display with it
// Then each refused field is named and nothing is kept
#[tokio::test]
async fn a_refused_display_writes_nothing() {
    let (_dir, engine, _) = engine("2026-12-23T10:00:00Z");
    let bad = KeepDisplay {
        name: "  ".into(),
        place: "wall".into(),
        mode: "live".into(),
        ..keep("as_is", None)
    };
    assert_eq!(
        refused(engine.keep_display(bad).await),
        ["name", "place", "mode"]
    );
    assert_eq!(
        refused(
            engine
                .keep_display(keep("recomputed", Some(Rhythm::Hourly)))
                .await
        ),
        ["rhythm"]
    );
    assert_eq!(
        refused(
            engine
                .keep_display(keep(
                    "asked",
                    Some(Rhythm::Daily {
                        hour: 24,
                        minute: 0
                    })
                ))
                .await
        ),
        ["rhythm"]
    );
    assert_eq!(
        refused(
            engine
                .keep_display(KeepDisplay {
                    recipe: None,
                    ..keep("asked", None)
                })
                .await
        ),
        ["mode"]
    );
    assert_eq!(
        refused(
            engine
                .keep_display(KeepDisplay {
                    question: " ".into(),
                    ..keep("asked", None)
                })
                .await
        ),
        ["question"]
    );
    assert!(engine.kept_displays().unwrap().is_empty());
    assert!(engine.scheduled_tasks(false).unwrap().is_empty());
}

// Given a question asked again every day at 07:30 in Paris, kept the week the clocks change
// When it comes due day after day
// Then it stays at 07:30 for the owner, each firing is one task of the persona, and removing the
//   display ends it
#[tokio::test]
async fn a_question_asked_again_keeps_its_hour_when_the_clocks_change() {
    let (_dir, engine, clock) = engine("2026-03-27T10:00:00Z");
    let kept = engine
        .keep_display(keep(
            "asked",
            Some(Rhythm::Daily {
                hour: 7,
                minute: 30,
            }),
        ))
        .await
        .unwrap();
    let scheduled_task = kept.scheduled_task.unwrap();
    assert_eq!(
        (
            scheduled_task.every_minutes,
            scheduled_task.next_due_at.as_deref()
        ),
        (Some(1440), Some("2026-03-28T06:30:00Z"))
    );
    assert_eq!(
        (scheduled_task.title.as_str(), scheduled_task.goal.as_str()),
        ("Mes courses", "Montre mes courses")
    );
    for (now, next) in [
        ("2026-03-28T06:30:00Z", "2026-03-29T05:30:00Z"),
        ("2026-03-29T05:30:00Z", "2026-03-30T05:30:00Z"),
    ] {
        clock.advance(at(now).duration_since(clock.now()).unwrap());
        let claimed = engine
            .claim_due_scheduled_task(LEASE)
            .await
            .unwrap()
            .expect("due");
        assert_eq!(
            claimed.scheduled_task.display_id.as_deref(),
            Some(kept.id.as_str())
        );
        assert_eq!(claimed.scheduled_task.next_due_at.as_deref(), Some(next));
        let end = DelegationEnd::Done {
            answer: "ok".into(),
            evidence: vec![],
        };
        engine
            .close_delegated_task(&claimed.task_id, &claimed.lock, claimed.generation, end)
            .await
            .unwrap()
            .unwrap();
    }
    assert!(engine.remove_kept_display(&kept.id).await.unwrap());
    clock.advance(Duration::from_secs(3 * 86400));
    assert!(
        engine
            .claim_due_scheduled_task(LEASE)
            .await
            .unwrap()
            .is_none()
    );
}

// Given a display read again
// When a refresh fails, then one succeeds, then one ends after the display was removed
// Then the failure leaves the old figures and their date and says why, the success replaces the
//   whole answer and forgets the failure, and the late one brings nothing back
#[tokio::test]
async fn a_failed_refresh_never_touches_what_is_shown() {
    let (_dir, engine, clock) = engine("2026-12-23T10:00:00Z");
    let kept = engine.keep_display(keep("recomputed", None)).await.unwrap();
    clock.advance(Duration::from_secs(3600));
    engine
        .kept_display_failed(&kept.id, "le serveur ne répond pas")
        .await
        .unwrap();
    let (shown, recipe) = engine.kept_display(&kept.id).unwrap().unwrap();
    assert_eq!(
        (&shown.answer, shown.read_at.as_str(), recipe),
        (
            &answer("En hausse."),
            "2026-12-23T10:00:00Z",
            Some(json!({"reads": []}))
        )
    );
    let failure = shown.failure.unwrap();
    assert_eq!(
        (failure.at.as_str(), failure.reason.as_str()),
        ("2026-12-23T11:00:00Z", "le serveur ne répond pas")
    );
    let shown = engine
        .refresh_kept_display(&kept.id, answer(""))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (shown.answer, shown.read_at.as_str(), shown.failure),
        (answer(""), "2026-12-23T11:00:00Z", None)
    );
    engine.remove_kept_display(&kept.id).await.unwrap();
    assert!(
        engine
            .refresh_kept_display(&kept.id, answer(""))
            .await
            .unwrap()
            .is_none()
    );
    assert!(engine.kept_displays().unwrap().is_empty());
}

// Given a question asked again every week that the owner stops among his scheduled tasks
// When he looks at the display
// Then it stays, and its scheduled task says it is stopped
#[tokio::test]
async fn stopping_its_scheduled_task_keeps_the_display() {
    let (_dir, engine, _) = engine("2026-12-23T10:00:00Z");
    let kept = engine
        .keep_display(keep(
            "asked",
            Some(Rhythm::Weekly {
                day: 1,
                hour: 8,
                minute: 0,
            }),
        ))
        .await
        .unwrap();
    let scheduled_task = kept.scheduled_task.unwrap();
    assert_eq!(
        scheduled_task.next_due_at.as_deref(),
        Some("2026-12-28T07:00:00Z")
    );
    assert!(matches!(
        engine
            .stop_scheduled_task(&scheduled_task.id)
            .await
            .unwrap(),
        StopScheduledTask::Stopped(_)
    ));
    assert_eq!(
        engine.kept_displays().unwrap()[0]
            .scheduled_task
            .as_ref()
            .unwrap()
            .state,
        "stopped"
    );
}

// Given an answer read on 1 December
// When it is kept on 23 December, in each of the three ways
// Then each says it was read on the 1st and kept on the 23rd, until a real new reading
#[tokio::test]
async fn keeping_later_does_not_redate_the_answer() {
    let (_dir, engine, clock) = engine("2026-12-23T10:00:00Z");
    for mode in ["as_is", "recomputed", "asked"] {
        let mut of = keep(mode, None);
        of.answer.at = "2026-12-01T09:30:00Z".into();
        let kept = engine.keep_display(of).await.unwrap();
        assert_eq!(
            (kept.read_at.as_str(), kept.created_at.as_str()),
            ("2026-12-01T09:30:00Z", "2026-12-23T10:00:00Z"),
            "{mode}"
        );
        engine
            .kept_display_failed(&kept.id, "Le modèle n’a pas répondu.")
            .await
            .unwrap();
        let (failed, _) = engine.kept_display(&kept.id).unwrap().unwrap();
        assert_eq!(failed.read_at, "2026-12-01T09:30:00Z", "{mode}");
        clock.advance(Duration::from_secs(60));
        let fresh = engine
            .refresh_kept_display(&kept.id, answer("Relu."))
            .await
            .unwrap()
            .unwrap();
        assert!(fresh.read_at.starts_with("2026-12-23T10:0"), "{fresh:?}");
        clock.set_wall(at("2026-12-23T10:00:00Z"));
    }
    let mut undated = keep("as_is", None);
    undated.answer.at = "hier".into();
    assert_eq!(refused(engine.keep_display(undated).await), ["answer.at"]);
}

// Given two kept answers, the first of which is damaged in the database, answer and recipe
// When Bosco starts again and lists them
// Then the damaged one is named and says so, the other is whole, and it can be renamed, read again
//   and removed
#[tokio::test]
#[allow(clippy::disallowed_types)] // Only outside of the store can a row be damaged.
async fn a_damaged_answer_is_named_and_takes_nothing_with_it() {
    let (dir, engine, _) = engine("2026-12-23T10:00:00Z");
    let damaged = engine
        .keep_display(keep("recomputed", None))
        .await
        .unwrap()
        .id;
    let whole = engine.keep_display(keep("as_is", None)).await.unwrap();
    engine.close();
    let path = dir.path().join("engine.db");
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute(
            "UPDATE kept_display SET answer='{\"display\": 1}', recipe='[]' WHERE id=?1",
            [&damaged],
        )
        .unwrap();
    let engine = Engine::open(&path).unwrap();
    let listed = engine.kept_displays().unwrap();
    let shown: Vec<_> = listed
        .iter()
        .map(|k| (k.id.clone(), k.name.as_str(), k.unreadable))
        .collect();
    assert!(shown.contains(&(damaged.clone(), "Mes courses", true)));
    assert!(listed.contains(&whole));
    let change = ChangeKept {
        name: Some("Courses".into()),
        place: None,
    };
    let renamed = engine.change_kept_display(&damaged, change).await.unwrap();
    assert_eq!(renamed.unwrap().name, "Courses");
    assert!(engine.kept_display(&damaged).unwrap().is_some());
    let fresh = engine.refresh_kept_display(&damaged, answer("Relu.")).await;
    assert!(!fresh.unwrap().unwrap().unreadable);
    assert!(engine.remove_kept_display(&damaged).await.unwrap());
    assert_eq!(engine.kept_displays().unwrap(), [whole]);
}
