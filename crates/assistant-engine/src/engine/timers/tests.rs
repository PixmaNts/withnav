use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::*;
use crate::test_support::clock::ControlledClock;

/// 2026-12-09 10:00 in Paris.
fn morning() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_796_806_800)
}

fn engine() -> (tempfile::TempDir, Engine, ControlledClock) {
    let dir = tempfile::tempdir().unwrap();
    let clock = ControlledClock::new(morning());
    let engine =
        Engine::open_with_clock(dir.path().join("engine.db"), Arc::new(clock.clone())).unwrap();
    (dir, engine, clock)
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn shopper(conversation: &str) -> TimerCreator {
    TimerCreator::Persona {
        id: "shopper".into(),
        conversation: Some(conversation.into()),
    }
}

// Given a one-shot timer in 4 hours set by a persona in a conversation
// When the clock reaches 1 minute before, then the deadline, then fires again, and the owner
//   acknowledges twice
// Then nothing fires early; one notice appears with the persona and conversation, the timer is
//   done and fires never again; acknowledging is idempotent
#[test]
fn a_one_shot_fires_once() {
    let (_dir, engine, clock) = engine();
    let rt = runtime();
    let timer = rt
        .block_on(engine.create_timer(
            shopper("conv-1"),
            NewTimer {
                label: "Rappeler le plombier".into(),
                in_minutes: Some(240),
                ..NewTimer::default()
            },
        ))
        .unwrap();
    assert_eq!(
        (timer.kind.as_str(), timer.state.as_str()),
        ("once", "active")
    );
    assert_eq!(timer.conversation.as_deref(), Some("conv-1"));
    assert_eq!(timer.created_by.id.as_deref(), Some("shopper"));
    clock.advance(Duration::from_secs(239 * 60));
    assert_eq!(rt.block_on(engine.fire_due_timers()).unwrap(), 0);
    assert!(engine.notices(true, None).unwrap().is_empty());
    clock.advance(Duration::from_secs(60));
    assert_eq!(rt.block_on(engine.fire_due_timers()).unwrap(), 1);
    assert_eq!(rt.block_on(engine.fire_due_timers()).unwrap(), 0);
    clock.advance(Duration::from_secs(3600));
    assert_eq!(rt.block_on(engine.fire_due_timers()).unwrap(), 0);
    let notices = engine.notices(true, None).unwrap();
    assert_eq!(notices.len(), 1);
    let notice = &notices[0];
    assert_eq!(notice.label, "Rappeler le plombier");
    assert_eq!(notice.occurrences, 1);
    assert_eq!(notice.conversation.as_deref(), Some("conv-1"));
    assert_eq!(engine.timers(true, None).unwrap(), vec![]);
    assert_eq!(engine.timers(false, None).unwrap()[0].state, "done");
    let id: i64 = notice.id.parse().unwrap();
    let read = rt.block_on(engine.acknowledge_notice(id)).unwrap().unwrap();
    let again = rt.block_on(engine.acknowledge_notice(id)).unwrap().unwrap();
    assert!(read.acknowledged_at.is_some());
    assert_eq!(read, again);
    assert!(engine.notices(true, None).unwrap().is_empty());
    assert!(
        rt.block_on(engine.acknowledge_notice(id + 100))
            .unwrap()
            .is_none()
    );
}

// Given a timer every 15 minutes
// When it fires, then 50 minutes pass unseen, then the owner acknowledges, then it fires again
// Then the unread notice counts the missed occurrences instead of new notices, the timer stays
//   one interval past now, a fresh notice follows the acknowledgement, and cancelling stops it
//   but keeps the unread notice
#[test]
fn a_recurring_timer_coalesces_missed_occurrences() {
    let (_dir, engine, clock) = engine();
    let rt = runtime();
    let timer = rt
        .block_on(engine.create_timer(
            TimerCreator::Owner,
            NewTimer {
                label: "Boire de l'eau".into(),
                every_minutes: Some(15),
                ..NewTimer::default()
            },
        ))
        .unwrap();
    assert_eq!(timer.created_by.kind, "owner");
    assert_eq!(timer.every_minutes, Some(15));
    clock.advance(Duration::from_secs(15 * 60));
    rt.block_on(engine.fire_due_timers()).unwrap();
    clock.advance(Duration::from_secs(50 * 60));
    assert_eq!(rt.block_on(engine.fire_due_timers()).unwrap(), 1);
    let notices = engine.notices(true, None).unwrap();
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].occurrences, 4);
    let next = engine.timers(true, None).unwrap()[0]
        .next_due_at
        .clone()
        .unwrap();
    // Due at +15, +30, +45, +60; now is +65, the next one is +75 = 11:15 Paris, 10:15 UTC.
    assert_eq!(next, "2026-12-09T10:15:00Z");
    let id: i64 = notices[0].id.parse().unwrap();
    rt.block_on(engine.acknowledge_notice(id)).unwrap();
    clock.advance(Duration::from_secs(10 * 60));
    rt.block_on(engine.fire_due_timers()).unwrap();
    let unread = engine.notices(true, None).unwrap();
    assert_eq!(unread.len(), 1);
    assert_ne!(unread[0].id, notices[0].id);
    assert_eq!(unread[0].occurrences, 1);
    let CancelTimer::Cancelled(cancelled) =
        rt.block_on(engine.cancel_timer(&timer.id, None)).unwrap()
    else {
        panic!("not cancelled");
    };
    assert_eq!(cancelled.state, "cancelled");
    assert!(cancelled.next_due_at.is_none());
    assert!(matches!(
        rt.block_on(engine.cancel_timer(&timer.id, None)).unwrap(),
        CancelTimer::NotActive(_)
    ));
    clock.advance(Duration::from_secs(3600));
    assert_eq!(rt.block_on(engine.fire_due_timers()).unwrap(), 0);
    assert_eq!(engine.notices(true, None).unwrap(), unread);
}

// Given a recurring and a one-shot timer, and the engine closed past both deadlines
// When it is opened again an hour and a half later and fires
// Then each fires once on reopening, the recurring one counting its missed occurrences, and a
//   second firing after the reopening adds nothing
#[test]
fn a_reopened_engine_catches_up_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let clock = ControlledClock::new(morning());
    let rt = runtime();
    {
        let engine = Engine::open_with_clock(&path, Arc::new(clock.clone())).unwrap();
        for timer in [
            NewTimer {
                label: "every".into(),
                every_minutes: Some(30),
                ..NewTimer::default()
            },
            NewTimer {
                label: "once".into(),
                in_minutes: Some(10),
                ..NewTimer::default()
            },
        ] {
            rt.block_on(engine.create_timer(TimerCreator::Owner, timer))
                .unwrap();
        }
        engine.close();
    }
    clock.advance(Duration::from_secs(95 * 60));
    let engine = Engine::open_with_clock(&path, Arc::new(clock.clone())).unwrap();
    assert_eq!(rt.block_on(engine.fire_due_timers()).unwrap(), 2);
    assert_eq!(rt.block_on(engine.fire_due_timers()).unwrap(), 0);
    let mut notices: Vec<(String, u64)> = engine
        .notices(true, None)
        .unwrap()
        .into_iter()
        .map(|n| (n.label, n.occurrences))
        .collect();
    notices.sort();
    assert_eq!(notices, [("every".into(), 3), ("once".into(), 1)]);
}

// Given a persona's timer and the owner's
// When the persona lists and cancels, and the requests are invalid
// Then a persona sees and cancels only its own; invalid fields are refused naming them
#[test]
fn personas_reach_only_their_own_timers_and_fields_are_checked() {
    let (_dir, engine, _clock) = engine();
    let rt = runtime();
    let mine = rt
        .block_on(engine.create_timer(
            shopper("c"),
            NewTimer {
                label: "a".into(),
                in_minutes: Some(5),
                ..NewTimer::default()
            },
        ))
        .unwrap();
    let owners = rt
        .block_on(engine.create_timer(
            TimerCreator::Owner,
            NewTimer {
                label: "b".into(),
                in_minutes: Some(5),
                ..NewTimer::default()
            },
        ))
        .unwrap();
    assert_eq!(
        engine.timers(true, Some("shopper")).unwrap(),
        vec![mine.clone()]
    );
    assert_eq!(
        rt.block_on(engine.cancel_timer(&owners.id, Some("shopper")))
            .unwrap(),
        CancelTimer::Missing
    );
    assert!(matches!(
        rt.block_on(engine.cancel_timer(&mine.id, Some("shopper")))
            .unwrap(),
        CancelTimer::Cancelled(_)
    ));
    for (timer, path) in [
        (
            NewTimer {
                label: " ".into(),
                in_minutes: Some(5),
                ..NewTimer::default()
            },
            "label",
        ),
        (
            NewTimer {
                label: "x".into(),
                ..NewTimer::default()
            },
            "in_minutes",
        ),
        (
            NewTimer {
                label: "x".into(),
                in_minutes: Some(0),
                ..NewTimer::default()
            },
            "in_minutes",
        ),
        (
            NewTimer {
                label: "x".into(),
                every_minutes: Some(MAX_MINUTES + 1),
                ..NewTimer::default()
            },
            "every_minutes",
        ),
        (
            NewTimer {
                label: "x".into(),
                at: Some("2020-01-01T00:00:00Z".into()),
                ..NewTimer::default()
            },
            "at",
        ),
        (
            NewTimer {
                label: "x".into(),
                at: Some("demain".into()),
                ..NewTimer::default()
            },
            "at",
        ),
        (
            NewTimer {
                label: "x".into(),
                in_minutes: Some(5),
                at: Some("2099-01-01T00:00:00Z".into()),
                ..NewTimer::default()
            },
            "at",
        ),
    ] {
        let Err(EngineError::Invalid(errors)) =
            rt.block_on(engine.create_timer(TimerCreator::Owner, timer.clone()))
        else {
            panic!("{timer:?} was accepted");
        };
        assert_eq!(errors[0].path, path, "{timer:?}");
    }
}

// Given the timer worker running on a controlled clock
// When a timer is created while it sleeps and the clock reaches its deadline
// Then the worker fires it without anyone calling fire_due_timers
#[test]
fn the_worker_fires_a_timer_created_while_it_sleeps() {
    let (_dir, engine, clock) = engine();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let worker = tokio::spawn(engine.clone().run_timers());
        tokio::time::sleep(Duration::from_millis(50)).await;
        engine
            .create_timer(
                TimerCreator::Owner,
                NewTimer {
                    label: "w".into(),
                    in_minutes: Some(2),
                    ..NewTimer::default()
                },
            )
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        clock.advance(Duration::from_secs(120));
        let mut fired = false;
        for _ in 0..200 {
            if !engine.notices(true, None).unwrap().is_empty() {
                fired = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        worker.abort();
        assert!(fired, "the worker did not fire the timer");
    });
}
