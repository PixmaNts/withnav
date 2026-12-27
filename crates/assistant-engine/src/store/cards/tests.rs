use super::WaitReason;
use crate::cards::{
    self, Answer, AnswerOutcome, Answering, CardRules, CardState, CreateOutcome, NewCard, Subject,
    Surface,
};
use crate::store::{Store, open_writer};
use crate::test_support::clock::ControlledClock;
use assistant_core::time::{quiet::DEFAULT, zone::PARIS};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// One run and one proposed change.
fn seed(writer: &rusqlite::Connection) {
    writer
        .execute_batch(
            "INSERT INTO definition_version VALUES ('workflow', 'wf', 1, 'fixture', '{}');
             INSERT INTO workflow (id, mode, state, active_version) VALUES ('wf', 'parallel', 'enabled', 1);
             INSERT INTO run (id, workflow_id, definition_version, state, admission_sequence, remaining_allowance_ms)
             VALUES ('run', 'wf', 1, 'waiting', 1, 180000);
             INSERT INTO definition_change (id, target_kind, target_id, base_version, proposed_version, proposed_hash)
             VALUES ('change', 'workflow', 'wf', NULL, 1, '0000000000000000000000000000000000000000000000000000000000000000');",
        )
        .unwrap();
}

/// 2026-12-09 10:00 in Paris (UTC+1), outside quiet hours.
fn morning() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_796_806_800)
}

fn step_card(id: &str, request: &str) -> NewCard {
    NewCard {
        id: id.into(),
        request_id: request.into(),
        subject: Subject::Step {
            run_id: "run".into(),
            node_id: "confirm".into(),
            iteration: 0,
        },
        request: serde_json::json!({"shown": "Pay EDF 82.00 EUR?"}),
        options: vec!["pay".into(), "later".into()],
        urgent: false,
    }
}

fn rules() -> CardRules {
    CardRules {
        quiet: DEFAULT,
        zone: Arc::new(PARIS),
    }
}

fn store() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.db");
    let writer = open_writer(&path).unwrap();
    seed(&writer);
    let store = Store::start_writer(path, writer, 4).unwrap();
    (dir, store)
}

#[tokio::test]
async fn card_answer_is_bound_timed_and_single() {
    let (_dir, store) = store();
    let clock = ControlledClock::new(morning());
    let created = cards::create(&store, &clock, &rules(), step_card("c1", "r1"))
        .await
        .unwrap();
    let CreateOutcome::Created {
        binding,
        expires_at_ms,
    } = created
    else {
        panic!("{created:?}")
    };
    assert_eq!(
        expires_at_ms, 1_796_810_400_000,
        "one hour after creation, outside quiet hours"
    );
    // Creation is idempotent by request id; one pending card per step iteration.
    let again = cards::create(&store, &clock, &rules(), step_card("c2", "r1")).await;
    assert_eq!(
        again.unwrap(),
        CreateOutcome::DuplicateRequest {
            card_id: "c1".into()
        }
    );
    let other = cards::create(&store, &clock, &rules(), step_card("c3", "r3")).await;
    assert_eq!(
        other.unwrap(),
        CreateOutcome::PendingExists {
            card_id: "c1".into()
        }
    );

    let answering = |binding: &str, answer: Answer, surface| Answering {
        card_id: "c1".into(),
        binding: binding.into(),
        answer,
        surface,
    };
    let answer = |a| cards::answer(&store, Arc::new(clock.clone()), a);
    let wrong = "0".repeat(64);
    assert_eq!(
        answer(answering(&wrong, Answer::Refuse, Surface::Web))
            .await
            .unwrap(),
        AnswerOutcome::Changed
    );
    let unknown = answering(&binding, Answer::Option("now".into()), Surface::Web);
    assert_eq!(answer(unknown).await.unwrap(), AnswerOutcome::UnknownOption);
    let web = answering(&binding, Answer::Option("pay".into()), Surface::Web);
    assert_eq!(
        answer(web).await.unwrap(),
        AnswerOutcome::Accepted(CardState::Approved)
    );
    let telegram = answering(&binding, Answer::Refuse, Surface::Telegram);
    assert_eq!(
        answer(telegram).await.unwrap(),
        AnswerOutcome::AlreadyAnswered {
            state: CardState::Approved,
            answer: Some("pay".into()),
            surface: Some(Surface::Web)
        }
    );
    // The approval is applied once.
    assert!(store.claim_card_application("c1".into(), 1).await.unwrap());
    assert!(!store.claim_card_application("c1".into(), 2).await.unwrap());

    // An answer processed at the deadline is too late, and the card is expired by it.
    let late = cards::create(&store, &clock, &rules(), step_card("c4", "r4"))
        .await
        .unwrap();
    let CreateOutcome::Created { binding, .. } = late else {
        panic!()
    };
    clock.advance(Duration::from_secs(3600));
    let answering = Answering {
        card_id: "c4".into(),
        binding,
        answer: Answer::Option("pay".into()),
        surface: Surface::Web,
    };
    // Late is late whatever binding the answer carries.
    let stale = Answering {
        binding: "0".repeat(64),
        ..answering.clone()
    };
    assert_eq!(
        cards::answer(&store, Arc::new(clock.clone()), stale)
            .await
            .unwrap(),
        AnswerOutcome::Expired
    );
    assert_eq!(
        cards::answer(&store, Arc::new(clock.clone()), answering)
            .await
            .unwrap(),
        AnswerOutcome::Expired
    );
    assert!(!store.claim_card_application("c4".into(), 3).await.unwrap());
}

#[tokio::test]
async fn card_deadline_follows_quiet_hours_and_withdrawal_is_final() {
    let (_dir, store) = store();
    // 23:00 in Paris: a non-urgent card expires at 09:00, an urgent one at 00:00.
    let night = morning() + Duration::from_secs(13 * 3600);
    let clock = ControlledClock::new(night);
    let mut change = step_card("c1", "r1");
    change.subject = Subject::Change {
        change_id: "change".into(),
    };
    let created = cards::create(&store, &clock, &rules(), change)
        .await
        .unwrap();
    assert!(
        matches!(created, CreateOutcome::Created { expires_at_ms, .. }
        if expires_at_ms == 1_796_889_600_000)
    );
    let mut urgent = step_card("c2", "r2");
    urgent.urgent = true;
    let created = cards::create(&store, &clock, &rules(), urgent)
        .await
        .unwrap();
    let CreateOutcome::Created {
        binding,
        expires_at_ms,
    } = created
    else {
        panic!()
    };
    assert_eq!(expires_at_ms, 1_796_857_200_000);

    // An edited request replaces the pending card in one transaction; the old one then refuses
    // answers and names its replacement, and cannot be replaced twice.
    let mut edited = step_card("c3", "r3");
    edited.request = serde_json::json!({"shown": "Pay EDF 90.00 EUR?"});
    let (created_ms, expires_ms) = cards::deadline_ms(night, false, &DEFAULT, &PARIS).unwrap();
    let replaced = store
        .create_card(edited.clone(), Some("c2".into()), created_ms, expires_ms)
        .await;
    assert!(matches!(replaced.unwrap(), CreateOutcome::Created { .. }));
    let answering = Answering {
        card_id: "c2".into(),
        binding,
        answer: Answer::Option("pay".into()),
        surface: Surface::Telegram,
    };
    assert_eq!(
        cards::answer(&store, Arc::new(clock.clone()), answering)
            .await
            .unwrap(),
        AnswerOutcome::Withdrawn {
            replaced_by: Some("c3".into())
        }
    );
    edited.request_id = "r4".into();
    edited.id = "c4".into();
    let twice = store
        .create_card(edited, Some("c2".into()), created_ms, expires_ms)
        .await;
    assert_eq!(twice.unwrap(), CreateOutcome::NotReplaceable);
    // A cancelled run withdraws its card, with no replacement.
    assert!(store.withdraw_card("c3".into()).await.unwrap());
    assert!(!store.withdraw_card("c3".into()).await.unwrap());
    // The sweep expires due pending cards only.
    let at_nine = 1_796_889_600_000;
    assert!(store.expire_cards(at_nine - 1).await.unwrap().is_empty());
    assert_eq!(
        store.expire_cards(at_nine).await.unwrap(),
        vec!["c1".to_owned()]
    );

    // Integers beyond 2^53 cannot be bound exactly, so such a request is refused.
    let mut huge = step_card("c7", "r7");
    huge.request = serde_json::json!({"invoice": 9_007_199_254_740_993u64});
    assert!(matches!(
        cards::create(&store, &clock, &rules(), huge).await.unwrap(),
        CreateOutcome::Invalid(_)
    ));

    // Invalid cards are refused before any write.
    let mut bad = step_card("c5", "r5");
    bad.options = vec!["a".into(), "a".into()];
    assert!(matches!(
        cards::create(&store, &clock, &rules(), bad).await.unwrap(),
        CreateOutcome::Invalid(_)
    ));
    let mut bad = step_card("c6", "r6");
    bad.options = (0..5).map(|i| i.to_string()).collect();
    assert!(matches!(
        cards::create(&store, &clock, &rules(), bad).await.unwrap(),
        CreateOutcome::Invalid(_)
    ));
}

// Given the three things a run can wait for
// When each is written to `run.wait_reason`
// Then the stored word is the one the wake queries match, and the one older homes hold
#[test]
fn a_wait_reason_is_stored_under_the_word_the_wake_queries_match() {
    for (reason, word) in [
        (WaitReason::Ask, "ask"),
        (WaitReason::Call, "call"),
        (WaitReason::Schedule, "schedule"),
    ] {
        assert_eq!(reason.as_str(), word);
    }
}
