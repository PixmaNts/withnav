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

fn shopper(conversation: &str) -> ReminderCreator {
    ReminderCreator::Persona {
        id: "shopper".into(),
        conversation: Some(conversation.into()),
    }
}

// Given a one-shot reminder in 4 hours set by a persona in a conversation
// When the clock reaches 1 minute before, then the deadline, then fires again, and the owner
//   acknowledges twice
// Then nothing fires early; one firing appears with the persona and conversation, the reminder is
//   done and fires never again; acknowledging is idempotent
#[test]
fn a_one_shot_fires_once() {
    let (_dir, engine, clock) = engine();
    let rt = runtime();
    let reminder = rt
        .block_on(engine.create_reminder(
            shopper("conv-1"),
            NewReminder {
                label: "Rappeler le plombier".into(),
                in_minutes: Some(240),
                ..NewReminder::default()
            },
        ))
        .unwrap();
    assert_eq!(
        (reminder.kind.as_str(), reminder.state.as_str()),
        ("once", "active")
    );
    assert_eq!(reminder.conversation.as_deref(), Some("conv-1"));
    assert_eq!(reminder.created_by.id.as_deref(), Some("shopper"));
    clock.advance(Duration::from_secs(239 * 60));
    assert_eq!(rt.block_on(engine.fire_due_reminders()).unwrap(), 0);
    assert!(engine.firings(true, None).unwrap().is_empty());
    clock.advance(Duration::from_secs(60));
    assert_eq!(rt.block_on(engine.fire_due_reminders()).unwrap(), 1);
    assert_eq!(rt.block_on(engine.fire_due_reminders()).unwrap(), 0);
    clock.advance(Duration::from_secs(3600));
    assert_eq!(rt.block_on(engine.fire_due_reminders()).unwrap(), 0);
    let firings = engine.firings(true, None).unwrap();
    assert_eq!(firings.len(), 1);
    let firing = &firings[0];
    assert_eq!(firing.label, "Rappeler le plombier");
    assert_eq!(firing.occurrences, 1);
    assert_eq!(firing.conversation.as_deref(), Some("conv-1"));
    assert_eq!(engine.reminders(true, None).unwrap(), vec![]);
    assert_eq!(engine.reminders(false, None).unwrap()[0].state, "done");
    let id: i64 = firing.id.parse().unwrap();
    let read = rt.block_on(engine.acknowledge_firing(id)).unwrap().unwrap();
    let again = rt.block_on(engine.acknowledge_firing(id)).unwrap().unwrap();
    assert!(read.acknowledged_at.is_some());
    assert_eq!(read, again);
    assert!(engine.firings(true, None).unwrap().is_empty());
    assert!(
        rt.block_on(engine.acknowledge_firing(id + 100))
            .unwrap()
            .is_none()
    );
}

// Given a reminder every 15 minutes
// When it fires, then 50 minutes pass unseen, then the owner acknowledges, then it fires again
// Then the unread firing counts the missed occurrences instead of new firings, the reminder stays
//   one interval past now, a fresh firing follows the acknowledgement, and cancelling stops it
//   but keeps the unread firing
#[test]
fn a_recurring_reminder_coalesces_missed_occurrences() {
    let (_dir, engine, clock) = engine();
    let rt = runtime();
    let reminder = rt
        .block_on(engine.create_reminder(
            ReminderCreator::Owner,
            NewReminder {
                label: "Boire de l'eau".into(),
                every_minutes: Some(15),
                ..NewReminder::default()
            },
        ))
        .unwrap();
    assert_eq!(reminder.created_by.kind, "owner");
    assert_eq!(reminder.every_minutes, Some(15));
    clock.advance(Duration::from_secs(15 * 60));
    rt.block_on(engine.fire_due_reminders()).unwrap();
    clock.advance(Duration::from_secs(50 * 60));
    assert_eq!(rt.block_on(engine.fire_due_reminders()).unwrap(), 1);
    let firings = engine.firings(true, None).unwrap();
    assert_eq!(firings.len(), 1);
    assert_eq!(firings[0].occurrences, 4);
    let next = engine.reminders(true, None).unwrap()[0]
        .next_due_at
        .clone()
        .unwrap();
    // Due at +15, +30, +45, +60; now is +65, the next one is +75 = 11:15 Paris, 10:15 UTC.
    assert_eq!(next, "2026-12-09T10:15:00Z");
    let id: i64 = firings[0].id.parse().unwrap();
    rt.block_on(engine.acknowledge_firing(id)).unwrap();
    clock.advance(Duration::from_secs(10 * 60));
    rt.block_on(engine.fire_due_reminders()).unwrap();
    let unread = engine.firings(true, None).unwrap();
    assert_eq!(unread.len(), 1);
    assert_ne!(unread[0].id, firings[0].id);
    assert_eq!(unread[0].occurrences, 1);
    let CancelReminder::Cancelled(cancelled) = rt
        .block_on(engine.cancel_reminder(&reminder.id, None))
        .unwrap()
    else {
        panic!("not cancelled");
    };
    assert_eq!(cancelled.state, "cancelled");
    assert!(cancelled.next_due_at.is_none());
    assert!(matches!(
        rt.block_on(engine.cancel_reminder(&reminder.id, None))
            .unwrap(),
        CancelReminder::NotActive(_)
    ));
    clock.advance(Duration::from_secs(3600));
    assert_eq!(rt.block_on(engine.fire_due_reminders()).unwrap(), 0);
    assert_eq!(engine.firings(true, None).unwrap(), unread);
}

// Given a recurring and a one-shot reminder, and the engine closed past both deadlines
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
        for reminder in [
            NewReminder {
                label: "every".into(),
                every_minutes: Some(30),
                ..NewReminder::default()
            },
            NewReminder {
                label: "once".into(),
                in_minutes: Some(10),
                ..NewReminder::default()
            },
        ] {
            rt.block_on(engine.create_reminder(ReminderCreator::Owner, reminder))
                .unwrap();
        }
        engine.close();
    }
    clock.advance(Duration::from_secs(95 * 60));
    let engine = Engine::open_with_clock(&path, Arc::new(clock.clone())).unwrap();
    assert_eq!(rt.block_on(engine.fire_due_reminders()).unwrap(), 2);
    assert_eq!(rt.block_on(engine.fire_due_reminders()).unwrap(), 0);
    let mut firings: Vec<(String, u64)> = engine
        .firings(true, None)
        .unwrap()
        .into_iter()
        .map(|n| (n.label, n.occurrences))
        .collect();
    firings.sort();
    assert_eq!(firings, [("every".into(), 3), ("once".into(), 1)]);
}

// Given a persona's reminder and the owner's
// When the persona lists and cancels, and the requests are invalid
// Then a persona sees and cancels only its own; invalid fields are refused naming them
#[test]
fn personas_reach_only_their_own_reminders_and_fields_are_checked() {
    let (_dir, engine, _clock) = engine();
    let rt = runtime();
    let mine = rt
        .block_on(engine.create_reminder(
            shopper("c"),
            NewReminder {
                label: "a".into(),
                in_minutes: Some(5),
                ..NewReminder::default()
            },
        ))
        .unwrap();
    let owners = rt
        .block_on(engine.create_reminder(
            ReminderCreator::Owner,
            NewReminder {
                label: "b".into(),
                in_minutes: Some(5),
                ..NewReminder::default()
            },
        ))
        .unwrap();
    assert_eq!(
        engine.reminders(true, Some("shopper")).unwrap(),
        vec![mine.clone()]
    );
    assert_eq!(
        rt.block_on(engine.cancel_reminder(&owners.id, Some("shopper")))
            .unwrap(),
        CancelReminder::Missing
    );
    assert!(matches!(
        rt.block_on(engine.cancel_reminder(&mine.id, Some("shopper")))
            .unwrap(),
        CancelReminder::Cancelled(_)
    ));
    for (reminder, path) in [
        (
            NewReminder {
                label: " ".into(),
                in_minutes: Some(5),
                ..NewReminder::default()
            },
            "label",
        ),
        (
            NewReminder {
                label: "x".into(),
                ..NewReminder::default()
            },
            "in_minutes",
        ),
        (
            NewReminder {
                label: "x".into(),
                in_minutes: Some(0),
                ..NewReminder::default()
            },
            "in_minutes",
        ),
        (
            NewReminder {
                label: "x".into(),
                every_minutes: Some(MAX_MINUTES + 1),
                ..NewReminder::default()
            },
            "every_minutes",
        ),
        (
            NewReminder {
                label: "x".into(),
                at: Some("2020-01-01T00:00:00Z".into()),
                ..NewReminder::default()
            },
            "at",
        ),
        (
            NewReminder {
                label: "x".into(),
                at: Some("demain".into()),
                ..NewReminder::default()
            },
            "at",
        ),
        (
            NewReminder {
                label: "x".into(),
                in_minutes: Some(5),
                at: Some("2099-01-01T00:00:00Z".into()),
                ..NewReminder::default()
            },
            "at",
        ),
    ] {
        let Err(EngineError::Invalid(errors)) =
            rt.block_on(engine.create_reminder(ReminderCreator::Owner, reminder.clone()))
        else {
            panic!("{reminder:?} was accepted");
        };
        assert_eq!(errors[0].path, path, "{reminder:?}");
    }
}

// Given the reminder worker running on a controlled clock
// When a reminder is created while it sleeps and the clock reaches its deadline
// Then the worker fires it without anyone calling fire_due_reminders
#[test]
fn the_worker_fires_a_reminder_created_while_it_sleeps() {
    let (_dir, engine, clock) = engine();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let worker = tokio::spawn(engine.clone().run_reminders());
        tokio::time::sleep(Duration::from_millis(50)).await;
        engine
            .create_reminder(
                ReminderCreator::Owner,
                NewReminder {
                    label: "w".into(),
                    in_minutes: Some(2),
                    ..NewReminder::default()
                },
            )
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        clock.advance(Duration::from_secs(120));
        let mut fired = false;
        for _ in 0..200 {
            if !engine.firings(true, None).unwrap().is_empty() {
                fired = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        worker.abort();
        assert!(fired, "the worker did not fire the reminder");
    });
}
