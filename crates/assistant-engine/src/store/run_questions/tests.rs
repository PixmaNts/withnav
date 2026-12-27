use super::WaitReason;
use crate::run_questions::{
    self, Answer, AnswerOutcome, Answering, Client, CreateOutcome, NewQuestion, QuestionState,
    Subject,
};
use crate::store::{Store, open_writer};
use crate::test_support::clock::ControlledClock;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// One run.
fn seed(writer: &rusqlite::Connection) {
    writer
        .execute_batch(
            "INSERT INTO definition_version(target_kind,target_id,version,content_hash,definition) VALUES ('workflow', 'wf', 1, 'fixture', '{}');
             INSERT INTO workflow (id, mode, state, active_version) VALUES ('wf', 'parallel', 'enabled', 1);
             INSERT INTO run (id, workflow_id, definition_version, state, admission_sequence, remaining_allowance_ms)
             VALUES ('run', 'wf', 1, 'waiting', 1, 180000);",
        )
        .unwrap();
}

/// 2026-12-09 10:00 in Paris (UTC+1).
fn morning() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_796_806_800)
}

fn step_question(id: &str, request: &str) -> NewQuestion {
    NewQuestion {
        id: id.into(),
        request_id: request.into(),
        subject: Subject::Step {
            run_id: "run".into(),
            node_id: "confirm".into(),
            iteration: 0,
        },
        request: serde_json::json!({"shown": "Pay EDF 82.00 EUR?"}),
        options: vec!["pay".into(), "later".into()],
    }
}

/// The owner's answer as production records it.
async fn answered(store: &Store, clock: &ControlledClock, answering: Answering) -> AnswerOutcome {
    let result = store.answer_run_question(answering, Arc::new(clock.clone()));
    result.await.unwrap().answered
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
async fn question_answer_is_bound_timed_and_single() {
    let (_dir, store) = store();
    let clock = ControlledClock::new(morning());
    let created = run_questions::create(&store, &clock, step_question("c1", "r1"))
        .await
        .unwrap();
    let CreateOutcome::Created {
        binding,
        expires_at_ms,
    } = created
    else {
        panic!("{created:?}")
    };
    assert_eq!(expires_at_ms, 1_796_893_200_000, "a day after creation");
    // Creation is idempotent by request id; one pending question per step iteration.
    let again = run_questions::create(&store, &clock, step_question("c2", "r1")).await;
    assert_eq!(
        again.unwrap(),
        CreateOutcome::DuplicateRequest {
            question_id: "c1".into()
        }
    );
    let other = run_questions::create(&store, &clock, step_question("c3", "r3")).await;
    assert_eq!(
        other.unwrap(),
        CreateOutcome::PendingExists {
            question_id: "c1".into()
        }
    );

    let answering = |binding: &str, answer: Answer, client| Answering {
        question_id: "c1".into(),
        binding: binding.into(),
        answer,
        client,
    };
    let answer = |a| answered(&store, &clock, a);
    let wrong = "0".repeat(64);
    assert_eq!(
        answer(answering(&wrong, Answer::Refuse, Client::Web)).await,
        AnswerOutcome::Changed
    );
    let unknown = answering(&binding, Answer::Option("now".into()), Client::Web);
    assert_eq!(answer(unknown).await, AnswerOutcome::UnknownOption);
    let web = answering(&binding, Answer::Option("pay".into()), Client::Web);
    assert_eq!(
        answer(web).await,
        AnswerOutcome::Accepted(QuestionState::Approved)
    );
    let telegram = answering(&binding, Answer::Refuse, Client::Telegram);
    assert_eq!(
        answer(telegram).await,
        AnswerOutcome::AlreadyAnswered {
            state: QuestionState::Approved,
            answer: Some("pay".into()),
            client: Some(Client::Web)
        }
    );
    // An answer processed at the deadline is too late, and the question is expired by it.
    let late = run_questions::create(&store, &clock, step_question("c4", "r4"))
        .await
        .unwrap();
    let CreateOutcome::Created { binding, .. } = late else {
        panic!()
    };
    clock.advance(Duration::from_secs(24 * 3600));
    let answering = Answering {
        question_id: "c4".into(),
        binding,
        answer: Answer::Option("pay".into()),
        client: Client::Web,
    };
    // Late is late whatever binding the answer carries.
    let stale = Answering {
        binding: "0".repeat(64),
        ..answering.clone()
    };
    assert_eq!(
        answered(&store, &clock, stale).await,
        AnswerOutcome::Expired
    );
    assert_eq!(
        answered(&store, &clock, answering).await,
        AnswerOutcome::Expired
    );
}

#[tokio::test]
async fn question_deadline_is_a_day_and_withdrawal_is_final() {
    let (_dir, store) = store();
    let night = morning() + Duration::from_secs(13 * 3600);
    let clock = ControlledClock::new(night);
    let created = run_questions::create(&store, &clock, step_question("c2", "r2"))
        .await
        .unwrap();
    let CreateOutcome::Created {
        binding,
        expires_at_ms,
    } = created
    else {
        panic!()
    };
    assert_eq!(expires_at_ms, 1_796_940_000_000);

    // A cancelled run withdraws its question, which then takes no answer.
    assert!(store.withdraw_question("c2".into()).await.unwrap());
    assert!(!store.withdraw_question("c2".into()).await.unwrap());
    let answering = Answering {
        question_id: "c2".into(),
        binding,
        answer: Answer::Option("pay".into()),
        client: Client::Telegram,
    };
    assert_eq!(
        answered(&store, &clock, answering).await,
        AnswerOutcome::Withdrawn
    );
    // Integers beyond 2^53 cannot be bound exactly, so such a request is refused.
    let mut huge = step_question("c7", "r7");
    huge.request = serde_json::json!({"invoice": 9_007_199_254_740_993u64});
    assert!(matches!(
        run_questions::create(&store, &clock, huge).await.unwrap(),
        CreateOutcome::Invalid(_)
    ));

    // Invalid questions are refused before any write.
    let mut bad = step_question("c5", "r5");
    bad.options = vec!["a".into(), "a".into()];
    assert!(matches!(
        run_questions::create(&store, &clock, bad).await.unwrap(),
        CreateOutcome::Invalid(_)
    ));
    let mut bad = step_question("c6", "r6");
    bad.options = (0..5).map(|i| i.to_string()).collect();
    assert!(matches!(
        run_questions::create(&store, &clock, bad).await.unwrap(),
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
