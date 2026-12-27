use super::*;
use crate::engine::{Edit, TaskEdit};
use std::sync::Arc;

fn engine() -> (tempfile::TempDir, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::open(dir.path().join("engine.db")).unwrap();
    engine.set_personas(["coordinator", "shopper"]);
    (dir, engine)
}

fn goal() -> NewTask {
    NewTask {
        title: "Compare chairs".into(),
        description: "Compare two chairs".into(),
        category: "delegation".into(),
        due_at: None,
        assignee: "persona:shopper".into(),
        result_request: false,
    }
}

fn answered(answer: &str) -> DelegationEnd {
    DelegationEnd::Done {
        answer: answer.into(),
        evidence: vec![],
    }
}

#[tokio::test]
async fn recovery_classifies_unsettled_calls_and_creates_only_write_incidents() {
    for (read_only, classification) in [(true, "stopped"), (false, "outcome_unknown")] {
        // Given a running attempt with an unsettled call.
        let (_dir, engine) = engine();
        let started = engine
            .start_delegated_task(
                "coordinator",
                goal(),
                "session",
                Duration::from_secs(60),
                SystemTime::now(),
            )
            .await
            .unwrap();
        let id = &started.task.item.id;
        assert!(
            engine
                .open_delegation_attempt(id, started.generation, "session", "conversation")
                .await
                .unwrap()
        );
        assert!(
            engine
                .record_attempt_call_dispatched(
                    id,
                    started.generation,
                    "call-1",
                    "mcp_tool",
                    read_only
                )
                .await
                .unwrap()
        );

        // When recovery runs twice.
        assert_eq!(engine.fail_interrupted_delegations().await.unwrap(), 1);
        assert_eq!(engine.fail_interrupted_delegations().await.unwrap(), 0);

        // Then the task stays failed and only uncertain writes produce incidents.
        let task = engine.task(id).unwrap().unwrap();
        assert_eq!(task.item.state, "failure");
        assert!(
            task.evidence.iter().any(|e| e.contains(classification)),
            "missing {classification}: {:?}",
            task.evidence
        );
        let interruption = task.interruption.clone().expect("interrupted attempt");
        assert_eq!(interruption.attempt, started.generation);
        assert_eq!(interruption.outcome, classification);
        let incidents = engine
            .tasks(&assistant_api::web::TaskQuery {
                category: Some("persona_attempt".into()),
                ..Default::default()
            })
            .unwrap()
            .items;
        assert_eq!(incidents.len(), usize::from(!read_only));
        assert_eq!(
            interruption.incident_id.as_deref(),
            incidents.first().map(|incident| incident.id.as_str())
        );
        assert_eq!(
            interruption.uncertain_calls,
            if read_only {
                vec![]
            } else {
                vec![assistant_api::web::UncertainCall {
                    tool: "mcp_tool".into(),
                    call_id: "call-1".into(),
                }]
            }
        );
        if let Some(incident) = incidents.first() {
            assert_eq!(incident.assignee.id.as_deref(), Some("coordinator"));
            let detail = engine.task(&incident.id).unwrap().unwrap();
            assert!(detail.item.description.contains("mcp_tool (call-1)"));
            assert!(
                detail
                    .item
                    .description
                    .contains("conversation:shopper/conversation")
            );
        }
    }
}

#[tokio::test]
async fn recovery_and_expiry_close_the_same_attempt_only_once() {
    // Given a dispatched write and an expired delegation.
    let (_dir, clock, engine) = auto_engine();
    let started = engine
        .start_delegated_task(
            "coordinator",
            goal(),
            "session",
            Duration::from_secs(60),
            auto_now(),
        )
        .await
        .unwrap();
    let id = &started.task.item.id;
    assert!(
        engine
            .open_delegation_attempt(id, started.generation, "session", "conversation")
            .await
            .unwrap()
    );
    assert!(
        engine
            .record_attempt_call_dispatched(id, started.generation, "write-1", "order", false)
            .await
            .unwrap()
    );
    clock.advance(Duration::from_secs(61));

    // When the two workers race, then only one applies the failure.
    let (restart, sweep) = tokio::join!(
        engine.fail_interrupted_delegations(),
        engine.fail_expired_delegations(Duration::ZERO)
    );
    assert_eq!(restart.unwrap() + sweep.unwrap(), 1);
    assert!(
        engine
            .close_delegated_task(id, "session", started.generation, answered("late"))
            .await
            .unwrap()
            .is_none()
    );
    let task = engine.task(id).unwrap().unwrap();
    assert_eq!(
        (task.item.state.as_str(), task.item.revision),
        ("failure", 2)
    );
    assert_eq!(
        task.evidence
            .iter()
            .filter(|entry| entry.contains("outcome_unknown"))
            .count(),
        1
    );
    let incident = engine
        .task(&format!("persona-attempt:{id}:{}", started.generation))
        .unwrap()
        .unwrap();
    assert_eq!(incident.item.assignee.id.as_deref(), Some("coordinator"));
}

#[tokio::test]
async fn live_ends_keep_terminal_state_and_classify_external_calls() {
    for (end, expected_state, classification) in [
        (
            DelegationEnd::Failed {
                reason: "timeout".into(),
                evidence: vec![],
            },
            "failure",
            "outcome_unknown",
        ),
        (
            DelegationEnd::Failed {
                reason: "provider error".into(),
                evidence: vec![],
            },
            "failure",
            "outcome_unknown",
        ),
        (
            DelegationEnd::Cancelled {
                reason: "owner stop".into(),
                evidence: vec![],
            },
            "cancelled",
            "outcome_unknown",
        ),
        (answered("answer"), "done", "completed"),
    ] {
        // Given a delegated turn with an outside call, when the host reports its end.
        let (_dir, engine) = engine();
        let started = engine
            .start_delegated_task(
                "coordinator",
                goal(),
                "session",
                Duration::from_secs(60),
                SystemTime::now(),
            )
            .await
            .unwrap();
        let id = &started.task.item.id;
        assert!(
            engine
                .open_delegation_attempt(id, started.generation, "session", "conversation")
                .await
                .unwrap()
        );
        assert!(
            engine
                .record_attempt_call_dispatched(id, started.generation, "write-1", "order", false)
                .await
                .unwrap()
        );
        let task = engine
            .close_delegated_task(id, "session", started.generation, end)
            .await
            .unwrap()
            .unwrap();

        // Then only interrupted turns have an incident and the conversation remains visible.
        assert_eq!(task.item.state, expected_state);
        let (outcome, ended) = engine
            .store
            .delegation_attempt_outcome(id.clone(), started.generation)
            .await
            .unwrap();
        assert_eq!(outcome, classification);
        assert!(ended > 0);
        assert!(
            task.evidence
                .iter()
                .any(|entry| entry == "conversation:shopper/conversation")
        );
        let incident = engine
            .task(&format!("persona-attempt:{id}:{}", started.generation))
            .unwrap();
        assert_eq!(incident.is_some(), expected_state != "done");
    }
}

#[tokio::test]
async fn attempt_open_keeps_the_conversation_after_recovery_and_relaunch() {
    // Given a running task claimed by the owner.
    let (_dir, engine) = engine();
    let task = engine
        .create_owner_task(goal(), SystemTime::now())
        .await
        .unwrap();
    let id = task.item.id;
    let lease = Duration::from_secs(60);
    let (lock, started) = engine
        .claim_owner_task(&id, 0, "shopper", "first", lease)
        .await
        .unwrap()
        .unwrap();

    // When the turn is about to start, its conversation is already visible.
    assert!(
        engine
            .open_delegation_attempt(&id, started.generation, &lock, "first-session")
            .await
            .unwrap()
    );
    assert_eq!(
        engine.task(&id).unwrap().unwrap().evidence,
        ["conversation:shopper/first-session"]
    );
    engine
        .close_delegated_task(
            &id,
            &lock,
            started.generation,
            DelegationEnd::Failed {
                reason: "stopped".into(),
                evidence: vec![],
            },
        )
        .await
        .unwrap()
        .unwrap();

    // Then the question reads it as stopped, with nothing in doubt.
    let stopped = engine.task(&id).unwrap().unwrap();
    assert_eq!(
        stopped.interruption,
        Some(assistant_api::web::TaskInterruption {
            attempt: started.generation,
            outcome: "stopped".into(),
            uncertain_calls: vec![],
            incident_id: None,
        })
    );

    // And a manual relaunch opens a distinct attempt, retains the prior evidence and no longer
    // shows the earlier interruption.
    let revision = stopped.item.revision;
    let (lock, next) = engine
        .relaunch_owner_task(&id, revision, "shopper", "second", lease)
        .await
        .unwrap()
        .unwrap();
    assert!(next.generation > started.generation);
    assert!(
        engine
            .open_delegation_attempt(&id, next.generation, &lock, "second-session")
            .await
            .unwrap()
    );
    assert_eq!(
        engine.task(&id).unwrap().unwrap().evidence,
        [
            "conversation:shopper/first-session",
            &format!("attempt:{}:stopped", started.generation),
            "conversation:shopper/second-session"
        ]
    );
    assert_eq!(engine.task(&id).unwrap().unwrap().interruption, None);
}

#[tokio::test]
async fn owner_task_claim_checks_its_assignee_and_recovers_without_erasing_prior_work() {
    let (_dir, engine) = engine();
    let task = engine
        .create_owner_task(goal(), SystemTime::now())
        .await
        .unwrap();
    let id = task.item.id;
    engine
        .store
        .execute_batch_for_test(format!(
            r#"UPDATE task SET result='{{"answer":"previous"}}', data='{{"reference":"sample"}}',
               evidence='["previous-source"]' WHERE id='{id}'"#
        ))
        .await;
    let lease = Duration::from_secs(60);
    engine
        .store
        .execute_batch_for_test("INSERT INTO persona(id,state) VALUES ('shopper','paused')".into())
        .await;
    assert!(
        engine
            .claim_owner_task(&id, 0, "shopper", "paused", lease)
            .await
            .unwrap()
            .is_none()
    );
    engine
        .store
        .execute_batch_for_test("UPDATE persona SET state='enabled' WHERE id='shopper'".into())
        .await;
    assert!(
        engine
            .claim_owner_task(&id, 0, "coordinator", "wrong", lease)
            .await
            .unwrap()
            .is_none()
    );
    let (lock, claimed) = engine
        .claim_owner_task(&id, 0, "shopper", "first", lease)
        .await
        .unwrap()
        .unwrap();
    let blocked = engine
        .close_delegated_task(
            &id,
            &lock,
            claimed.generation,
            DelegationEnd::Blocked {
                reason: "Owner approval required".into(),
                evidence: vec!["conversation:shopper/example".into()],
            },
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(blocked.item.state, "blocked");
    assert_eq!(blocked.result, Some(json!({"answer":"previous"})));
    assert_eq!(blocked.data, Some(json!({"reference":"sample"})));
    assert_eq!(
        blocked.evidence,
        ["previous-source", "conversation:shopper/example"]
    );
    let resume = super::super::TaskEdit {
        state: Some("todo".into()),
        ..Default::default()
    };
    engine
        .edit_task_as_owner(&id, 2, resume, SystemTime::now())
        .await
        .unwrap();
    let (lock, claimed) = engine
        .claim_owner_task(&id, 3, "shopper", "retry", lease)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(engine.fail_interrupted_delegations().await.unwrap(), 1);
    assert_eq!(engine.fail_interrupted_delegations().await.unwrap(), 0);
    let failed = engine.task(&id).unwrap().unwrap();
    assert_eq!(
        (failed.item.state.as_str(), failed.item.revision),
        ("failure", 5)
    );
    assert_eq!(failed.result, blocked.result);
    assert_eq!(failed.evidence, blocked.evidence);
    assert!(
        engine
            .close_delegated_task(
                &id,
                &lock,
                claimed.generation,
                DelegationEnd::Done {
                    answer: "late".into(),
                    evidence: vec![]
                }
            )
            .await
            .unwrap()
            .is_none()
    );
}

// Given a failed task for Shopper with a prior result and evidence, and a failed predecessor
// When a relaunch is asked with a wrong state, revision, persona, rights, failed predecessor
//   or paused persona, then two confirmations race with an automatic claim at the current
//   failure revision
// Then every refusal leaves the stored task unchanged and unclaimed; only one manual
//   confirmation claims from failure to running at the next generation, preserving the prior
//   result and evidence without board evidence or usage, and its turn closes done
#[tokio::test]
async fn relaunch_owner_task_claims_only_failed_eligible_tasks_once() {
    let (_dir, _clock, engine) = auto_engine();
    let id = owner_todo(&engine, "shopper", "Relaunch").await;
    let lease = Duration::from_secs(60);
    assert!(
        engine
            .relaunch_owner_task(&id, 0, "shopper", "todo", lease)
            .await
            .unwrap()
            .is_none(),
        "a todo task is not relaunched"
    );
    engine
        .store
        .execute_batch_for_test(format!(
            r#"UPDATE task SET state='failure', ever_terminal=1, revision=1,
                     result='{{"error":"earlier failure"}}', evidence='["prior-evidence"]'
                   WHERE id='{id}'"#
        ))
        .await;
    for (revision, persona) in [(0, "shopper"), (1, "budget")] {
        assert!(
            engine
                .relaunch_owner_task(&id, revision, persona, "wrong", lease)
                .await
                .unwrap()
                .is_none(),
            "{revision} {persona}"
        );
    }
    engine
        .store
        .execute_batch_for_test(format!(
            r#"UPDATE task SET required_rights='["read"]' WHERE id='{id}'"#
        ))
        .await;
    assert!(
        engine
            .relaunch_owner_task(&id, 1, "shopper", "rights", lease)
            .await
            .unwrap()
            .is_none()
    );
    engine
        .store
        .execute_batch_for_test(format!(
            r#"UPDATE task SET required_rights='[]' WHERE id='{id}';
                   INSERT INTO persona(id,state) VALUES ('shopper','paused')
                     ON CONFLICT(id) DO UPDATE SET state='paused';"#
        ))
        .await;
    assert!(
        engine
            .relaunch_owner_task(&id, 1, "shopper", "paused", lease)
            .await
            .unwrap()
            .is_none()
    );
    engine
        .store
        .execute_batch_for_test("UPDATE persona SET state='enabled' WHERE id='shopper'".into())
        .await;
    let predecessor = owner_todo(&engine, "shopper", "Predecessor").await;
    engine
        .store
        .execute_batch_for_test(format!(
            r#"UPDATE task SET state='failure', ever_terminal=1, revision=1,
                     result='{{"error":"predecessor failed"}}' WHERE id='{predecessor}';
                   INSERT INTO task_dependency(task_id,depends_on) VALUES ('{id}','{predecessor}');"#
        ))
        .await;
    let before_dependency = engine.task(&id).unwrap().unwrap();
    assert!(
        engine
            .relaunch_owner_task(&id, 1, "shopper", "dependency", lease)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        engine.task(&id).unwrap().unwrap(),
        before_dependency,
        "a rejected predecessor claim preserves the failed task details and revision"
    );
    assert!(
        auto_claim(&engine, &["shopper"], 4, 4, 20, "auto-dependent")
            .await
            .is_none()
    );
    assert_eq!(engine.task(&id).unwrap().unwrap(), before_dependency);
    assert_eq!(usage_rows(&engine, "shopper"), "");
    engine
        .store
        .execute_batch_for_test(format!("DELETE FROM task_dependency WHERE task_id='{id}'"))
        .await;
    let before_race = engine.task(&id).unwrap().unwrap();
    assert!(
        auto_claim(&engine, &["shopper"], 4, 4, 20, "before-open")
            .await
            .is_none()
    );
    assert!(
        engine
            .claim_owner_task(&id, 1, "shopper", "legacy", lease)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(engine.task(&id).unwrap().unwrap(), before_race);
    assert_eq!(usage_rows(&engine, "shopper"), "");
    let (first, second, automatic) = tokio::join!(
        engine.relaunch_owner_task(&id, 1, "shopper", "first", lease),
        engine.relaunch_owner_task(&id, 1, "shopper", "second", lease),
        auto_claim(&engine, &["shopper"], 4, 4, 20, "automatic"),
    );
    let started: Vec<_> = [first.unwrap(), second.unwrap()]
        .into_iter()
        .flatten()
        .collect();
    assert_eq!(started.len(), 1, "{started:?}");
    assert!(
        automatic.is_none(),
        "the automatic dispatcher claimed a failure: {automatic:?}"
    );
    let (lock, claimed) = &started[0];
    assert!(
        lock == "owner-task:first" || lock == "owner-task:second",
        "{lock}"
    );
    assert_eq!(claimed.generation, 1);
    assert_eq!(claimed.task.item.state, "running");
    assert_eq!(claimed.task.item.revision, 2);
    assert_eq!(claimed.task.item.started_by.as_deref(), Some("owner"));
    assert_eq!(
        claimed.task.result,
        Some(json!({"error": "earlier failure"}))
    );
    assert!(
        claimed
            .task
            .evidence
            .iter()
            .any(|entry| entry == "prior-evidence")
    );
    assert!(
        !claimed
            .task
            .evidence
            .iter()
            .any(|entry| entry.starts_with("start:board:"))
    );
    assert_eq!(usage_rows(&engine, "shopper"), "");
    assert_eq!(
        task_row(&engine, &id),
        ("running".to_owned(), format!("delegation:{lock}"), 2)
    );
    let closed = engine
        .close_delegated_task(
            &id,
            lock,
            claimed.generation,
            DelegationEnd::Done {
                answer: "relaunched".into(),
                evidence: vec!["conversation:shopper/again".into()],
            },
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(closed.item.state, "done");
    assert_eq!(closed.item.revision, 3);
    assert_eq!(closed.result, Some(json!({"answer": "relaunched"})));
    assert_eq!(
        closed.evidence,
        ["prior-evidence", "conversation:shopper/again"]
    );
}

// Given a task delegated to Shopper under a session's lock
// When another session, then a stale generation, then the holder closes it
// Then only the holder at its generation closes it: done, by Shopper, with its answer
#[tokio::test]
async fn only_the_turn_holding_the_lock_closes_its_task() {
    let (_dir, engine) = engine();
    let started = engine
        .start_delegated_task(
            "coordinator",
            goal(),
            "s1",
            Duration::from_secs(60),
            SystemTime::now(),
        )
        .await
        .unwrap();
    assert_eq!(started.task.item.state, "running");
    assert_eq!(started.task.item.creator.id.as_deref(), Some("coordinator"));
    let id = started.task.item.id.clone();
    let done = |evidence: &str| DelegationEnd::Done {
        answer: "two chairs".into(),
        evidence: vec![evidence.into()],
    };
    for (session, generation) in [("s2", started.generation), ("s1", started.generation + 1)] {
        let closed = engine
            .close_delegated_task(&id, session, generation, done("x"))
            .await
            .unwrap();
        assert_eq!(closed, None);
    }
    let closed = engine
        .close_delegated_task(&id, "s1", started.generation, done("tool:search"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(closed.item.state, "done");
    assert_eq!(closed.result, Some(json!({"answer": "two chairs"})));
    assert_eq!(closed.evidence, ["tool:search"]);
    let again = engine
        .close_delegated_task(&id, "s1", started.generation, done("x"))
        .await
        .unwrap();
    assert_eq!(again, None, "a closed task is never closed twice");
}

// Given delegated tasks blocked, failed and cancelled, and an owner's own todo task
//   assigned to Shopper
// When each is closed
// Then each ends in its kanban state with its reason; the owner's task is untouched
#[tokio::test]
async fn each_end_takes_its_kanban_transition() {
    let (_dir, engine) = engine();
    let owners = engine
        .create_owner_task(goal(), SystemTime::now())
        .await
        .unwrap();
    let ends = [
        (
            DelegationEnd::Blocked {
                reason: "allow search".into(),
                evidence: vec![],
            },
            "blocked",
        ),
        (
            DelegationEnd::Failed {
                reason: "timeout".into(),
                evidence: vec![],
            },
            "failure",
        ),
        (
            DelegationEnd::Cancelled {
                reason: "stopped".into(),
                evidence: vec![],
            },
            "cancelled",
        ),
    ];
    for (end, state) in ends {
        let started = engine
            .start_delegated_task(
                "coordinator",
                goal(),
                "s",
                Duration::from_secs(60),
                SystemTime::now(),
            )
            .await
            .unwrap();
        let closed = engine
            .close_delegated_task(&started.task.item.id, "s", started.generation, end)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(closed.item.state, state);
        if state == "blocked" {
            assert_eq!(closed.block_reason.as_deref(), Some("allow search"));
        }
    }
    let untouched = engine.task(&owners.item.id).unwrap().unwrap();
    assert_eq!(untouched, owners);
}

/// The engine at `path` once the one before it let go of the file.
async fn reopen(path: &std::path::Path) -> Engine {
    for _ in 0..100 {
        match Engine::open(path) {
            Err(EngineError::InUse(_)) => tokio::time::sleep(Duration::from_millis(50)).await,
            opened => {
                let engine = opened.unwrap();
                engine.set_personas(["coordinator", "shopper"]);
                return engine;
            }
        }
    }
    panic!("engine.db stayed in use");
}

// Given a host that stopped with one delegation within its lease and one past it still
//   running, an owner's todo task and a task left running under a bare session id
// When the engine is reopened and the interrupted delegations are failed, twice
// Then both delegations fail, as the system, with the reason; the late close of the first
//   is refused; the second pass changes nothing; the owner's and the bare-lock tasks are
//   untouched; a delegation started afterwards runs and closes as usual
#[tokio::test]
async fn a_restart_fails_the_delegations_it_interrupted_only() {
    let (dir, engine) = engine();
    let path = dir.path().join("engine.db");
    let pending = engine
        .create_owner_task(goal(), SystemTime::now())
        .await
        .unwrap();
    let dispatched = engine
        .create_owner_task(goal(), SystemTime::now())
        .await
        .unwrap();
    let start = |session: &'static str, lease| {
        let engine = engine.clone();
        async move {
            engine
                .start_delegated_task("coordinator", goal(), session, lease, SystemTime::now())
                .await
                .unwrap()
        }
    };
    let live = start("s-live", Duration::from_secs(3600)).await;
    let lapsed = start("s-lapsed", Duration::from_millis(1)).await;
    engine
        .store
        .run_under_bare_session_lock(dispatched.item.id.clone(), "01JDISPATCHED".into())
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(20)).await;
    engine.close();

    let engine = reopen(&path).await;
    let dispatched = engine.task(&dispatched.item.id).unwrap().unwrap();
    assert_eq!(engine.fail_interrupted_delegations().await.unwrap(), 2);
    for started in [&live, &lapsed] {
        let failed = engine.task(&started.task.item.id).unwrap().unwrap();
        assert_eq!(failed.item.state, "failure");
        assert_eq!(failed.result, Some(json!({"error": INTERRUPTED})));
        assert_eq!(failed.item.revision, started.task.item.revision + 1);
    }
    let late = engine
        .close_delegated_task(
            &live.task.item.id,
            "s-live",
            live.generation,
            DelegationEnd::Done {
                answer: "late".into(),
                evidence: vec![],
            },
        )
        .await
        .unwrap();
    assert_eq!(late, None, "a failed delegation is never closed again");
    let revisions = |engine: &Engine| {
        [&live, &lapsed].map(|s| engine.task(&s.task.item.id).unwrap().unwrap().item.revision)
    };
    let before = revisions(&engine);
    assert_eq!(engine.fail_interrupted_delegations().await.unwrap(), 0);
    assert_eq!(revisions(&engine), before);
    assert_eq!(engine.task(&pending.item.id).unwrap().unwrap(), pending);
    assert_eq!(
        engine.task(&dispatched.item.id).unwrap().unwrap(),
        dispatched
    );
    assert_eq!(dispatched.item.state, "running");

    let next = engine
        .start_delegated_task(
            "coordinator",
            goal(),
            "s-next",
            Duration::from_secs(60),
            SystemTime::now(),
        )
        .await
        .unwrap();
    let closed = engine
        .close_delegated_task(
            &next.task.item.id,
            "s-next",
            next.generation,
            DelegationEnd::Done {
                answer: "ok".into(),
                evidence: vec![],
            },
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(closed.item.state, "done");
}

// Given a delegation naming the owner as its assignee
// When it starts
// Then it is refused and nothing is written
#[tokio::test]
async fn a_delegation_is_assigned_to_a_persona() {
    let (_dir, engine) = engine();
    let task = NewTask {
        assignee: "owner".into(),
        ..goal()
    };
    let refused = engine
        .start_delegated_task(
            "coordinator",
            task,
            "s",
            Duration::from_secs(60),
            SystemTime::now(),
        )
        .await;
    assert!(matches!(refused, Err(EngineError::Invalid(_))));
    let all = engine
        .tasks(&assistant_api::web::TaskQuery::default())
        .unwrap();
    assert!(all.items.is_empty());
}

// Given an empty engine
// When a delegation cannot take its lock because its lease is zero
// Then it is refused and no task was written, not even as to do
#[tokio::test]
async fn an_unstartable_delegation_writes_no_task() {
    let (_dir, engine) = engine();
    let refused = engine
        .start_delegated_task(
            "coordinator",
            goal(),
            "s",
            Duration::ZERO,
            SystemTime::now(),
        )
        .await;
    match refused {
        Err(EngineError::Store(_)) => {}
        other => panic!("a delegation without a usable lease was accepted: {other:?}"),
    }
    let all = engine
        .tasks(&assistant_api::web::TaskQuery::default())
        .unwrap();
    assert!(all.items.is_empty(), "{:?}", all.items);
}

// Given an empty engine
// When a delegation has a blank title
// Then it is refused naming the field and nothing is written
#[tokio::test]
async fn a_delegation_with_a_refused_field_writes_no_task() {
    let (_dir, engine) = engine();
    let task = NewTask {
        title: "  ".into(),
        ..goal()
    };
    let refused = engine
        .start_delegated_task(
            "coordinator",
            task,
            "s",
            Duration::from_secs(60),
            SystemTime::now(),
        )
        .await;
    let Err(EngineError::Invalid(errors)) = refused else {
        panic!("a blank title was accepted: {refused:?}");
    };
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0].path, "title");
    assert_eq!(errors[0].code, "invalid_task");
    let all = engine
        .tasks(&assistant_api::web::TaskQuery::default())
        .unwrap();
    assert!(all.items.is_empty(), "{:?}", all.items);
}

// Given an empty engine
// When a delegation starts under its session's lock
// Then the task is running at the lock's generation from the start, and a competing claim
//   at revision zero gets nothing
#[tokio::test]
async fn a_delegated_task_is_running_from_its_first_committed_state() {
    let (_dir, engine) = engine();
    let started = engine
        .start_delegated_task(
            "coordinator",
            goal(),
            "s",
            Duration::from_secs(60),
            SystemTime::now(),
        )
        .await
        .unwrap();
    let id = started.task.item.id.clone();
    assert_eq!(started.task.item.state, "running");
    assert_eq!(started.task.item.revision, 1);
    assert_eq!(started.generation, 1);
    assert!(
        engine
            .claim_owner_task(&id, 0, "shopper", "competing", Duration::from_secs(60))
            .await
            .unwrap()
            .is_none()
    );
    let all = engine
        .tasks(&assistant_api::web::TaskQuery::default())
        .unwrap();
    assert_eq!(all.items.len(), 1, "{:?}", all.items);
    assert_eq!(
        (all.items[0].id.as_str(), all.items[0].state.as_str()),
        (id.as_str(), "running")
    );
}

use crate::test_support::clock::ControlledClock;

const HOUR_MS: i64 = 3_600_000;
const TEST_HOUR: i64 = 10;

fn auto_now() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_millis((TEST_HOUR * HOUR_MS) as u64 + 123_456)
}

fn auto_engine() -> (tempfile::TempDir, ControlledClock, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let clock = ControlledClock::new(auto_now());
    let engine =
        Engine::open_with_clock(dir.path().join("engine.db"), Arc::new(clock.clone())).unwrap();
    engine.set_personas(["coordinator", "budget", "ops", "shopper"]);
    (dir, clock, engine)
}

async fn owner_todo(engine: &Engine, assignee: &str, title: &str) -> String {
    engine
        .create_owner_task(
            NewTask {
                title: title.into(),
                description: "Do it".into(),
                category: "test".into(),
                due_at: None,
                assignee: format!("persona:{assignee}"),
                result_request: false,
            },
            SystemTime::now(),
        )
        .await
        .unwrap()
        .item
        .id
}

async fn workflow_task(engine: &Engine, id: &str, persona: &str, state: &str, marked: bool) {
    let mark = if marked {
        format!("INSERT INTO task_auto_start(task_id) VALUES ('{id}');")
    } else {
        String::new()
    };
    engine
        .store
        .execute_batch_for_test(format!(
            "INSERT INTO task(id,title,description,kind,category,state,assignee_kind,assignee_id,creator_kind,creator_id,required_rights,evidence) VALUES ('{id}','Workflow task','D','task','test','{state}','persona','{persona}','workflow','budget','[]','[]');{mark}"
        ))
        .await;
}

async fn auto_claim(
    engine: &Engine,
    personas: &[&str],
    per_persona: usize,
    total: usize,
    per_hour: usize,
    attempt: &str,
) -> Option<(String, DelegatedTask)> {
    let personas: Vec<String> = personas.iter().map(|p| (*p).to_owned()).collect();
    engine
        .claim_auto_task(
            &personas,
            per_persona,
            total,
            per_hour,
            attempt,
            Duration::from_secs(60),
        )
        .await
        .unwrap()
}

fn task_row(engine: &Engine, id: &str) -> (String, String, u64) {
    let sql: &'static str = Box::leak(
        format!(
            "SELECT state || '|' || coalesce(lock_owner,'') || '|' || revision FROM task WHERE id='{id}'"
        )
        .into_boxed_str(),
    );
    let text = engine.store.text_for_test(sql).unwrap();
    let mut parts = text.split('|');
    let state = parts.next().unwrap().to_owned();
    let lock = parts.next().unwrap().to_owned();
    let revision = parts.next().unwrap().parse().unwrap();
    (state, lock, revision)
}

fn usage(engine: &Engine, persona: &str, hour: i64) -> Option<i64> {
    let sql: &'static str = Box::leak(
        format!(
            "SELECT CAST(coalesce((SELECT deliveries FROM dispatcher_usage WHERE persona_id='{persona}' AND bucket='hour:{hour}'), -1) AS TEXT)"
        )
        .into_boxed_str(),
    );
    engine
        .store
        .text_for_test(sql)
        .and_then(|text| text.parse().ok())
        .filter(|value| *value >= 0)
}

fn usage_rows(engine: &Engine, persona: &str) -> String {
    let sql: &'static str = Box::leak(
        format!(
            "SELECT coalesce(group_concat(bucket || '=' || deliveries, ','), '') FROM dispatcher_usage WHERE persona_id='{persona}'"
        )
        .into_boxed_str(),
    );
    engine.store.text_for_test(sql).unwrap_or_default()
}

// Given one todo task the owner assigned to Shopper
// When an automatic claim starts it
// Then it is running at revision 1 under the automatic lock, generation 1, and the hour's
//   usage is 1
#[tokio::test]
async fn an_automatic_claim_starts_an_eligible_task_and_counts_it() {
    let (_dir, _clock, engine) = auto_engine();
    let id = owner_todo(&engine, "shopper", "Auto task").await;
    let (lock, started) = auto_claim(&engine, &["shopper"], 1, 4, 6, "one")
        .await
        .expect("an eligible task starts");
    assert_eq!(lock, "owner-task:auto:one");
    assert_eq!(started.task.item.id, id);
    assert_eq!(started.generation, 1);
    assert_eq!(started.task.item.state, "running");
    assert_eq!(started.task.item.revision, 1);
    assert_eq!(
        task_row(&engine, &id),
        (
            "running".to_owned(),
            "delegation:owner-task:auto:one".to_owned(),
            1
        )
    );
    assert_eq!(usage(&engine, "shopper", TEST_HOUR), Some(1));
}

// Given one todo task for Shopper and an automatic claim
// When the claim starts it, then its turn closes done with its own evidence
// Then the claim wrote start:board:1 in the task's evidence, the view exposes board_start 1,
//   and the close kept the mark before the turn's evidence
#[tokio::test]
async fn an_automatic_claim_marks_its_generation_and_the_turn_close_keeps_it() {
    let (_dir, _clock, engine) = auto_engine();
    let id = owner_todo(&engine, "shopper", "Marked automatic").await;
    let (lock, started) = auto_claim(&engine, &["shopper"], 1, 4, 6, "one")
        .await
        .unwrap();
    assert_eq!(started.task.item.id, id);
    assert_eq!(started.task.evidence, ["start:board:1"]);
    let claimed = serde_json::to_value(&started.task).unwrap();
    assert_eq!(claimed["board_start"], json!(1), "{claimed}");
    let closed = engine
        .close_delegated_task(
            &id,
            &lock,
            started.generation,
            DelegationEnd::Done {
                answer: "done".into(),
                evidence: vec!["conversation:shopper/one".into(), "tool:search".into()],
            },
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(closed.item.state, "done");
    assert_eq!(
        closed.evidence,
        ["start:board:1", "conversation:shopper/one", "tool:search"]
    );
    let closed = serde_json::to_value(&closed).unwrap();
    assert_eq!(closed["board_start"], json!(1), "{closed}");
}

// Given a running automatic task for Shopper
// When its turn is cancelled
// Then the cancelled task keeps its board-start mark and still reads as started by the board
#[tokio::test]
async fn cancelling_a_running_automatic_task_keeps_its_board_start_mark() {
    let (_dir, _clock, engine) = auto_engine();
    let id = owner_todo(&engine, "shopper", "Cancelled automatic").await;
    let (lock, started) = auto_claim(&engine, &["shopper"], 1, 4, 6, "one")
        .await
        .unwrap();
    let cancelled = engine
        .close_delegated_task(
            &id,
            &lock,
            started.generation,
            DelegationEnd::Cancelled {
                reason: "stopped".into(),
                evidence: vec!["conversation:shopper/one".into()],
            },
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(cancelled.item.state, "cancelled");
    assert_eq!(
        cancelled.evidence,
        ["start:board:1", "conversation:shopper/one"]
    );
    let cancelled = serde_json::to_value(&cancelled).unwrap();
    assert_eq!(cancelled["board_start"], json!(1), "{cancelled}");
}

// Given a running automatic task for Shopper
// When the restart recovery fails the interrupted delegation
// Then the failed task keeps its board-start mark and still reads as started by the board
#[tokio::test]
async fn the_restart_recovery_keeps_the_board_start_mark() {
    let (_dir, _clock, engine) = auto_engine();
    let id = owner_todo(&engine, "shopper", "Recovered automatic").await;
    let (_, started) = auto_claim(&engine, &["shopper"], 1, 4, 6, "one")
        .await
        .unwrap();
    assert_eq!(engine.fail_interrupted_delegations().await.unwrap(), 1);
    let failed = engine.task(&id).unwrap().unwrap();
    assert_eq!(failed.item.state, "failure");
    assert_eq!(failed.item.revision, started.task.item.revision + 1);
    assert_eq!(failed.evidence, ["start:board:1"]);
    let failed = serde_json::to_value(&failed).unwrap();
    assert_eq!(failed["board_start"], json!(1), "{failed}");
}

// Given a running automatic task for Shopper whose lease expires past the sweep margin
// When the sweep fails it
// Then the failed task keeps its board-start mark and still reads as started by the board
#[tokio::test]
async fn the_sweep_keeps_the_board_start_mark() {
    let (_dir, clock, engine) = auto_engine();
    let id = owner_todo(&engine, "shopper", "Swept automatic").await;
    let (_, started) = auto_claim(&engine, &["shopper"], 1, 4, 6, "one")
        .await
        .unwrap();
    clock.advance(Duration::from_secs(121));
    assert_eq!(
        engine
            .fail_expired_delegations(Duration::from_secs(60))
            .await
            .unwrap(),
        1
    );
    let failed = engine.task(&id).unwrap().unwrap();
    assert_eq!(failed.item.state, "failure");
    assert_eq!(failed.item.revision, started.task.item.revision + 1);
    assert_eq!(failed.evidence, ["start:board:1"]);
    let failed = serde_json::to_value(&failed).unwrap();
    assert_eq!(failed["board_start"], json!(1), "{failed}");
}

// Given a todo task for Shopper that the owner starts by hand
// When the manual claim starts it and its turn closes done
// Then no board-start mark is written, the view has no board_start field, and the evidence
//   holds only the turn's own entries
#[tokio::test]
async fn the_owners_manual_start_writes_no_board_start_mark() {
    let (_dir, _clock, engine) = auto_engine();
    let id = owner_todo(&engine, "shopper", "Manual start").await;
    let (lock, manual) = engine
        .claim_owner_task(&id, 0, "shopper", "manual", Duration::from_secs(60))
        .await
        .unwrap()
        .unwrap();
    assert!(
        manual.task.evidence.is_empty(),
        "{:?}",
        manual.task.evidence
    );
    let claimed = serde_json::to_value(&manual.task).unwrap();
    assert!(claimed.get("board_start").is_none(), "{claimed}");
    let closed = engine
        .close_delegated_task(
            &id,
            &lock,
            manual.generation,
            DelegationEnd::Done {
                answer: "done".into(),
                evidence: vec!["conversation:shopper/manual".into()],
            },
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(closed.evidence, ["conversation:shopper/manual"]);
    let closed = serde_json::to_value(&closed).unwrap();
    assert!(closed.get("board_start").is_none(), "{closed}");
}

// Given a task started by the board at generation 1, ended, reopened by the owner and started
//   by hand at generation 2, then ended again
// When the last attempt is read
// Then the read says the last attempt was not started by the board, although the old mark
//   stays among the evidence entries
#[tokio::test]
async fn a_later_manual_attempt_of_a_reopened_board_task_is_not_read_as_board_started() {
    let (_dir, _clock, engine) = auto_engine();
    let id = owner_todo(&engine, "shopper", "Reopened task").await;
    let (lock, started) = auto_claim(&engine, &["shopper"], 1, 4, 6, "first")
        .await
        .unwrap();
    let closed = engine
        .close_delegated_task(
            &id,
            &lock,
            started.generation,
            DelegationEnd::Done {
                answer: "first".into(),
                evidence: vec!["conversation:shopper/first".into()],
            },
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(closed.item.state, "done");
    assert_eq!(
        serde_json::to_value(&closed).unwrap()["board_start"],
        json!(1)
    );
    let edit = super::super::TaskEdit {
        state: Some("todo".into()),
        ..Default::default()
    };
    let _ = engine
        .edit_task_as_owner(&id, closed.item.revision, edit, SystemTime::now())
        .await
        .unwrap();
    let (lock, manual) = engine
        .claim_owner_task(
            &id,
            closed.item.revision + 1,
            "shopper",
            "manual",
            Duration::from_secs(60),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(manual.generation, 2);
    assert_eq!(
        manual.task.evidence,
        ["start:board:1", "conversation:shopper/first"]
    );
    assert!(
        serde_json::to_value(&manual.task)
            .unwrap()
            .get("board_start")
            .is_none()
    );
    let ended = engine
        .close_delegated_task(
            &id,
            &lock,
            manual.generation,
            DelegationEnd::Done {
                answer: "second".into(),
                evidence: vec!["conversation:shopper/second".into()],
            },
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ended.item.state, "done");
    assert_eq!(
        ended.evidence,
        [
            "start:board:1",
            "conversation:shopper/first",
            "conversation:shopper/second"
        ]
    );
    let ended = serde_json::to_value(&ended).unwrap();
    assert!(ended.get("board_start").is_none(), "{ended}");
}

// Given one todo task assigned to Shopper
// When two automatic claims race with different attempt ids
// Then exactly one starts it, its row is running under that attempt's lock at revision 1,
//   and the hour's usage is 1
#[tokio::test]
async fn racing_automatic_claims_start_one_task_and_count_once() {
    let (_dir, _clock, engine) = auto_engine();
    let id = owner_todo(&engine, "shopper", "Race").await;
    let personas = vec!["shopper".to_owned()];
    let lease = Duration::from_secs(60);
    let (first, second) = tokio::join!(
        engine.claim_auto_task(&personas, 1, 4, 6, "race-a", lease),
        engine.claim_auto_task(&personas, 1, 4, 6, "race-b", lease),
    );
    let started: Vec<_> = [first.unwrap(), second.unwrap()]
        .into_iter()
        .flatten()
        .collect();
    assert_eq!(started.len(), 1, "{started:?}");
    let (lock, task) = &started[0];
    assert_eq!(task.task.item.id, id);
    assert_eq!(task.generation, 1);
    assert_eq!(task.task.item.state, "running");
    assert_eq!(task.task.item.revision, 1);
    let attempt = lock.strip_prefix("owner-task:auto:").unwrap();
    assert!(matches!(attempt, "race-a" | "race-b"), "{lock}");
    assert_eq!(
        task_row(&engine, &id),
        (
            "running".to_owned(),
            format!("delegation:owner-task:auto:{attempt}"),
            1
        )
    );
    assert_eq!(usage(&engine, "shopper", TEST_HOUR), Some(1));
}

// Given two todo tasks assigned to Shopper and the per-persona bound of 1
// When the first is claimed, a second claim is made while it runs, then the first closes,
//   then a third claim is made
// Then the second claim starts nothing; after the close the next claim starts the other
//   task; the hour counts both starts
#[tokio::test]
async fn the_per_persona_bound_holds_until_the_running_task_closes() {
    let (_dir, _clock, engine) = auto_engine();
    let first = owner_todo(&engine, "shopper", "First").await;
    let second = owner_todo(&engine, "shopper", "Second").await;
    let (lock, started) = auto_claim(&engine, &["shopper"], 1, 4, 6, "one")
        .await
        .unwrap();
    assert_eq!(started.task.item.id, first);
    assert!(
        auto_claim(&engine, &["shopper"], 1, 4, 6, "blocked")
            .await
            .is_none()
    );
    assert_eq!(
        task_row(&engine, &second),
        ("todo".to_owned(), String::new(), 0)
    );
    assert_eq!(usage(&engine, "shopper", TEST_HOUR), Some(1));
    let closed = engine
        .close_delegated_task(
            &first,
            &lock,
            started.generation,
            DelegationEnd::Done {
                answer: "done".into(),
                evidence: vec![],
            },
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(closed.item.state, "done");
    let (next_lock, next) = auto_claim(&engine, &["shopper"], 1, 4, 6, "two")
        .await
        .unwrap();
    assert_eq!(next.task.item.id, second);
    assert_eq!(next_lock, "owner-task:auto:two");
    assert_eq!(
        task_row(&engine, &second),
        (
            "running".to_owned(),
            "delegation:owner-task:auto:two".to_owned(),
            1
        )
    );
    assert_eq!(usage(&engine, "shopper", TEST_HOUR), Some(2));
}

// Given three personas each holding one todo task, and the total bound of 2
// When three automatic claims are made
// Then the first two start the older tasks, the third starts nothing, and only the two
//   started personas have usage this hour
#[tokio::test]
async fn the_total_bound_holds_across_personas() {
    let (_dir, _clock, engine) = auto_engine();
    let first = owner_todo(&engine, "budget", "Budget task").await;
    let second = owner_todo(&engine, "shopper", "Shopper task").await;
    let third = owner_todo(&engine, "ops", "Ops task").await;
    let list = ["budget", "shopper", "ops"];
    let (_, started) = auto_claim(&engine, &list, 1, 2, 6, "one").await.unwrap();
    assert_eq!(started.task.item.id, first);
    let (_, started) = auto_claim(&engine, &list, 1, 2, 6, "two").await.unwrap();
    assert_eq!(started.task.item.id, second);
    assert!(auto_claim(&engine, &list, 1, 2, 6, "three").await.is_none());
    assert_eq!(
        task_row(&engine, &third),
        ("todo".to_owned(), String::new(), 0)
    );
    assert_eq!(usage(&engine, "budget", TEST_HOUR), Some(1));
    assert_eq!(usage(&engine, "shopper", TEST_HOUR), Some(1));
    assert_eq!(usage(&engine, "ops", TEST_HOUR), None);
}

// Given three todo tasks assigned to Shopper and the per-hour bound of 2
// When two are started and closed in one hour, a third claim is made, the clock passes
//   the hour, and another claim is made
// Then the third is not started in the first hour; after the hour it starts, the new
//   hour's usage is 1 and the old hour's row is gone
#[tokio::test]
async fn the_per_hour_bound_holds_until_the_clock_passes_the_hour() {
    let (_dir, clock, engine) = auto_engine();
    let first = owner_todo(&engine, "shopper", "First").await;
    let second = owner_todo(&engine, "shopper", "Second").await;
    let third = owner_todo(&engine, "shopper", "Third").await;
    for (at, task, attempt) in [(0, &first, "one"), (1, &second, "two")] {
        let (lock, started) = auto_claim(&engine, &["shopper"], 1, 4, 2, attempt)
            .await
            .unwrap();
        assert_eq!(&started.task.item.id, task);
        assert_eq!(
            task_row(&engine, task),
            (
                "running".to_owned(),
                format!("delegation:owner-task:auto:{attempt}"),
                1
            )
        );
        assert_eq!(
            usage(&engine, "shopper", TEST_HOUR),
            Some(i64::from(at + 1))
        );
        engine
            .close_delegated_task(
                task,
                &lock,
                started.generation,
                DelegationEnd::Done {
                    answer: "done".into(),
                    evidence: vec![],
                },
            )
            .await
            .unwrap()
            .unwrap();
    }
    assert!(
        auto_claim(&engine, &["shopper"], 1, 4, 2, "three")
            .await
            .is_none()
    );
    assert_eq!(
        task_row(&engine, &third),
        ("todo".to_owned(), String::new(), 0)
    );
    assert_eq!(usage(&engine, "shopper", TEST_HOUR), Some(2));
    clock.advance(Duration::from_millis(3_600_000));
    let (_, started) = auto_claim(&engine, &["shopper"], 1, 4, 2, "next")
        .await
        .unwrap();
    assert_eq!(started.task.item.id, third);
    assert_eq!(
        task_row(&engine, &third),
        (
            "running".to_owned(),
            "delegation:owner-task:auto:next".to_owned(),
            1
        )
    );
    assert_eq!(usage(&engine, "shopper", TEST_HOUR + 1), Some(1));
    assert_eq!(usage(&engine, "shopper", TEST_HOUR), None);
    assert_eq!(
        usage_rows(&engine, "shopper"),
        format!("hour:{}={}", TEST_HOUR + 1, 1)
    );
}

// Given an older todo task for Budget and a newer one for Shopper
// When one automatic claim is made listing Shopper before Budget
// Then the older Budget task starts and only Budget has usage this hour
#[tokio::test]
async fn the_oldest_task_across_personas_starts_first() {
    let (_dir, _clock, engine) = auto_engine();
    let older = owner_todo(&engine, "budget", "Older").await;
    let newer = owner_todo(&engine, "shopper", "Newer").await;
    let (_, started) = auto_claim(&engine, &["shopper", "budget"], 1, 4, 6, "one")
        .await
        .unwrap();
    assert_eq!(started.task.item.id, older);
    assert_eq!(
        task_row(&engine, &older),
        (
            "running".to_owned(),
            "delegation:owner-task:auto:one".to_owned(),
            1
        )
    );
    assert_eq!(
        task_row(&engine, &newer),
        ("todo".to_owned(), String::new(), 0)
    );
    assert_eq!(usage(&engine, "budget", TEST_HOUR), Some(1));
    assert_eq!(usage(&engine, "shopper", TEST_HOUR), None);
}

// Given workflow-created, rights-required, owner-assigned, unassigned, unlisted-persona,
//   paused-persona, non-todo and locked tasks older than one eligible Shopper task
// When one automatic claim is made for Shopper and Budget
// Then only the eligible Shopper task starts, every other row is untouched, and only
//   Shopper has usage this hour
#[tokio::test]
async fn an_automatic_claim_never_takes_an_ineligible_task() {
    let (_dir, _clock, engine) = auto_engine();
    engine
        .store
        .execute_batch_for_test(
            r#"INSERT INTO persona(id,state) VALUES ('budget','paused')
                       ON CONFLICT(id) DO UPDATE SET state='paused';
                   INSERT INTO task(id,title,description,kind,category,state,assignee_kind,assignee_id,creator_kind,creator_id,required_rights,evidence) VALUES
                     ('bad-wf','Workflow task','D','task','test','todo','persona','shopper','workflow','budget','[]','[]'),
                     ('bad-rights','Rights task','D','task','test','todo','persona','shopper','owner',NULL,'["read"]','[]'),
                     ('bad-owner','Owner task','D','task','test','todo','owner',NULL,'owner',NULL,'[]','[]'),
                     ('bad-unassigned','Nobody task','D','task','test','todo','unassigned',NULL,'owner',NULL,'[]','[]'),
                     ('bad-unlisted','Ops task','D','task','test','todo','persona','ops','owner',NULL,'[]','[]'),
                     ('bad-paused','Paused task','D','task','test','todo','persona','budget','owner',NULL,'[]','[]'),
                     ('bad-blocked','Blocked task','D','task','test','blocked','persona','shopper','owner',NULL,'[]','[]');
                   INSERT INTO task(id,title,description,kind,category,state,assignee_kind,assignee_id,creator_kind,required_rights,evidence,lock_owner,lock_expiry,last_lock_generation,revision) VALUES
                     ('bad-locked','Locked task','D','task','test','running','persona','shopper','owner','[]','[]','delegation:owner-task:manual',9999999999999,1,1);"#
                .into(),
        )
        .await;
    let good = owner_todo(&engine, "shopper", "Eligible task").await;
    let (_, started) = auto_claim(&engine, &["shopper", "budget"], 1, 10, 10, "one")
        .await
        .unwrap();
    assert_eq!(started.task.item.id, good);
    assert_eq!(
        task_row(&engine, &good),
        (
            "running".to_owned(),
            "delegation:owner-task:auto:one".to_owned(),
            1
        )
    );
    for id in [
        "bad-wf",
        "bad-rights",
        "bad-owner",
        "bad-unassigned",
        "bad-unlisted",
        "bad-paused",
    ] {
        assert_eq!(
            task_row(&engine, id),
            ("todo".to_owned(), String::new(), 0),
            "{id}"
        );
    }
    assert_eq!(
        task_row(&engine, "bad-blocked"),
        ("blocked".to_owned(), String::new(), 0)
    );
    assert_eq!(
        task_row(&engine, "bad-locked"),
        (
            "running".to_owned(),
            "delegation:owner-task:manual".to_owned(),
            1
        )
    );
    assert_eq!(usage(&engine, "shopper", TEST_HOUR), Some(1));
    assert_eq!(usage(&engine, "budget", TEST_HOUR), None);
    assert_eq!(usage(&engine, "ops", TEST_HOUR), None);
}

// Given an unmarked workflow task and a newer marked workflow task, both todo for Shopper
// When one automatic claim is made
// Then the marked task starts and the unmarked one stays to do
#[tokio::test]
async fn an_automatic_claim_takes_a_marked_workflow_task_and_not_an_unmarked_one() {
    let (_dir, _clock, engine) = auto_engine();
    workflow_task(&engine, "wf-unmarked", "shopper", "todo", false).await;
    workflow_task(&engine, "wf-marked", "shopper", "todo", true).await;
    let (_, started) = auto_claim(&engine, &["shopper"], 1, 4, 6, "one")
        .await
        .expect("a marked workflow task starts");
    assert_eq!(started.task.item.id, "wf-marked");
    assert_eq!(
        task_row(&engine, "wf-marked"),
        (
            "running".to_owned(),
            "delegation:owner-task:auto:one".to_owned(),
            1
        )
    );
    assert_eq!(
        task_row(&engine, "wf-unmarked"),
        ("todo".to_owned(), String::new(), 0)
    );
    assert_eq!(usage(&engine, "shopper", TEST_HOUR), Some(1));
}

// Given a marked waiting workflow task for Shopper, a marked todo workflow task for paused
//   Budget and a marked todo workflow task for served Shopper
// When one automatic claim is made for Budget and Shopper
// Then only the ready Shopper task starts; the waiting and paused tasks stay untouched
#[tokio::test]
async fn an_automatic_claim_skips_a_marked_waiting_task_and_a_paused_persona() {
    let (_dir, _clock, engine) = auto_engine();
    engine
        .store
        .execute_batch_for_test(
            "INSERT INTO persona(id,state) VALUES ('budget','paused')
                 ON CONFLICT(id) DO UPDATE SET state='paused';"
                .into(),
        )
        .await;
    workflow_task(&engine, "wf-waiting", "shopper", "waiting", true).await;
    workflow_task(&engine, "wf-paused", "budget", "todo", true).await;
    workflow_task(&engine, "wf-ready", "shopper", "todo", true).await;
    let (_, started) = auto_claim(&engine, &["budget", "shopper"], 1, 4, 6, "one")
        .await
        .expect("the ready marked task starts");
    assert_eq!(started.task.item.id, "wf-ready");
    assert_eq!(
        task_row(&engine, "wf-ready"),
        (
            "running".to_owned(),
            "delegation:owner-task:auto:one".to_owned(),
            1
        )
    );
    assert_eq!(
        task_row(&engine, "wf-waiting"),
        ("waiting".to_owned(), String::new(), 0)
    );
    assert_eq!(
        task_row(&engine, "wf-paused"),
        ("todo".to_owned(), String::new(), 0)
    );
    assert_eq!(usage(&engine, "shopper", TEST_HOUR), Some(1));
    assert_eq!(usage(&engine, "budget", TEST_HOUR), None);
}

// Given an older marked workflow task and a newer owner task, both todo for Shopper
// When one automatic claim is made, the first task closes, and another claim is made
// Then the older marked workflow task starts first, the owner task stays to do, and it
//   starts after the close
#[tokio::test]
async fn the_oldest_task_starts_first_between_a_marked_workflow_task_and_an_owner_task() {
    let (_dir, _clock, engine) = auto_engine();
    workflow_task(&engine, "wf-older", "shopper", "todo", true).await;
    let owner = owner_todo(&engine, "shopper", "Owner newer").await;
    let (lock, started) = auto_claim(&engine, &["shopper"], 1, 4, 6, "one")
        .await
        .expect("the older marked task starts");
    assert_eq!(started.task.item.id, "wf-older");
    assert_eq!(
        task_row(&engine, &owner),
        ("todo".to_owned(), String::new(), 0)
    );
    let closed = engine
        .close_delegated_task(
            "wf-older",
            &lock,
            started.generation,
            DelegationEnd::Done {
                answer: "done".into(),
                evidence: vec![],
            },
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(closed.item.state, "done");
    let (_, next) = auto_claim(&engine, &["shopper"], 1, 4, 6, "two")
        .await
        .expect("the owner task starts after the close");
    assert_eq!(next.task.item.id, owner);
}

// Given a manual claim running for Shopper and another todo task for it
// When an automatic claim with both bounds 1 runs, then a manual claim of another task
// Then the manual start does not count against the automatic bounds, the automatic start
//   does not stop the manual claim, and only the automatic start uses the hour
#[tokio::test]
async fn manual_and_automatic_starts_do_not_count_each_other() {
    let (_dir, _clock, engine) = auto_engine();
    let manual_task = owner_todo(&engine, "shopper", "Manual task").await;
    let auto_task = owner_todo(&engine, "shopper", "Auto task").await;
    let manual_other = owner_todo(&engine, "shopper", "Manual other").await;
    let (manual_lock, manual_started) = engine
        .claim_owner_task(
            &manual_task,
            0,
            "shopper",
            "manual-1",
            Duration::from_secs(60),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(manual_lock, "owner-task:manual-1");
    assert_eq!(manual_started.task.item.id, manual_task);
    assert_eq!(
        task_row(&engine, &manual_task),
        (
            "running".to_owned(),
            "delegation:owner-task:manual-1".to_owned(),
            1
        )
    );
    let (_, started) = auto_claim(&engine, &["shopper"], 1, 1, 1, "auto-1")
        .await
        .expect("the manual start does not count");
    assert_eq!(started.task.item.id, auto_task);
    assert_eq!(
        task_row(&engine, &auto_task),
        (
            "running".to_owned(),
            "delegation:owner-task:auto:auto-1".to_owned(),
            1
        )
    );
    assert_eq!(usage(&engine, "shopper", TEST_HOUR), Some(1));
    let (other_lock, other_started) = engine
        .claim_owner_task(
            &manual_other,
            0,
            "shopper",
            "manual-2",
            Duration::from_secs(60),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(other_lock, "owner-task:manual-2");
    assert_eq!(other_started.task.item.id, manual_other);
    assert_eq!(
        task_row(&engine, &manual_other),
        (
            "running".to_owned(),
            "delegation:owner-task:manual-2".to_owned(),
            1
        )
    );
    assert_eq!(usage(&engine, "shopper", TEST_HOUR), Some(1));
}

// Given one task whose lock expired past the margin, one expired within the margin, one
//   still live, one to do, and one running under a bare session-id lock
// When the sweep runs with LEASE_MARGIN
// Then only the past-margin task fails with the unrecorded-outcome error, at the next
//   revision, its lock cleared; every other row is unchanged
#[tokio::test]
async fn the_sweep_fails_only_locks_expired_past_the_margin() {
    let (_dir, clock, engine) = auto_engine();
    let expired = owner_todo(&engine, "shopper", "Expired").await;
    let within = owner_todo(&engine, "shopper", "Within").await;
    let live = owner_todo(&engine, "shopper", "Live").await;
    let todo = owner_todo(&engine, "shopper", "To do").await;
    let dispatched = owner_todo(&engine, "shopper", "Dispatched").await;
    let (_, expired_start) = engine
        .claim_owner_task(&expired, 0, "shopper", "expired", Duration::from_secs(1))
        .await
        .unwrap()
        .unwrap();
    let (_, within_start) = engine
        .claim_owner_task(&within, 0, "shopper", "within", Duration::from_secs(60))
        .await
        .unwrap()
        .unwrap();
    clock.advance(Duration::from_millis(61_001));
    let (_, live_start) = engine
        .claim_owner_task(&live, 0, "shopper", "live", Duration::from_secs(600))
        .await
        .unwrap()
        .unwrap();
    engine
        .store
        .run_under_bare_session_lock(dispatched.clone(), "01JDISPATCHED".into())
        .await
        .unwrap();
    assert_eq!(
        engine
            .fail_expired_delegations(Duration::from_secs(60))
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        engine
            .fail_expired_delegations(Duration::from_secs(60))
            .await
            .unwrap(),
        0
    );
    let failed = engine.task(&expired).unwrap().unwrap();
    assert_eq!(failed.item.state, "failure");
    assert_eq!(
        failed.result,
        Some(json!({"error": "the task's turn ended without recording an outcome"}))
    );
    assert_eq!(failed.item.revision, expired_start.task.item.revision + 1);
    assert_eq!(failed.evidence, expired_start.task.evidence);
    assert_eq!(
        task_row(&engine, &within),
        (
            "running".to_owned(),
            "delegation:owner-task:within".to_owned(),
            within_start.task.item.revision
        )
    );
    assert_eq!(
        task_row(&engine, &live),
        (
            "running".to_owned(),
            "delegation:owner-task:live".to_owned(),
            live_start.task.item.revision
        )
    );
    assert_eq!(
        task_row(&engine, &todo),
        ("todo".to_owned(), String::new(), 0)
    );
    assert_eq!(
        task_row(&engine, &dispatched),
        ("running".to_owned(), "01JDISPATCHED".to_owned(), 1)
    );
}

// Given Shopper tasks, one started automatically, one manually, one left to do, and a
//   Coordinator delegation, and a scheduled task firing
// When the tasks are read as details and as a list
// Then started_by is board, owner, coordinator and scheduled task while running, and absent for
//   the todo task and the closed automatic task
#[tokio::test]
async fn the_task_view_names_who_started_a_running_turn() {
    let (_dir, clock, engine) = auto_engine();
    let auto_id = owner_todo(&engine, "shopper", "Automatic view task").await;
    let manual_id = owner_todo(&engine, "shopper", "Manual view task").await;
    let todo_id = owner_todo(&engine, "shopper", "Waiting view task").await;
    assert_eq!(
        engine.task(&todo_id).unwrap().unwrap().item.started_by,
        None
    );
    let (lock, started) = auto_claim(&engine, &["shopper"], 1, 4, 6, "view-auto")
        .await
        .unwrap();
    assert_eq!(started.task.item.id, auto_id);
    let detail = engine.task(&auto_id).unwrap().unwrap();
    assert_eq!(detail.item.started_by.as_deref(), Some("board"));
    let listed = engine
        .tasks(&assistant_api::web::TaskQuery::default())
        .unwrap();
    assert_eq!(
        listed
            .items
            .iter()
            .find(|item| item.id == auto_id)
            .unwrap()
            .started_by
            .as_deref(),
        Some("board")
    );
    let (_manual_lock, manual) = engine
        .claim_owner_task(
            &manual_id,
            0,
            "shopper",
            "view-manual",
            Duration::from_secs(60),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(manual.task.item.id, manual_id);
    assert_eq!(
        engine
            .task(&manual_id)
            .unwrap()
            .unwrap()
            .item
            .started_by
            .as_deref(),
        Some("owner")
    );
    let closed = engine
        .close_delegated_task(
            &auto_id,
            &lock,
            started.generation,
            DelegationEnd::Done {
                answer: "done".into(),
                evidence: vec![],
            },
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(closed.item.started_by, None);
    assert_eq!(
        engine.task(&todo_id).unwrap().unwrap().item.started_by,
        None
    );
    let delegated = engine
        .start_delegated_task(
            "coordinator",
            goal(),
            "conversation-1",
            Duration::from_secs(60),
            SystemTime::now(),
        )
        .await
        .unwrap();
    assert_eq!(
        engine
            .task(&delegated.task.item.id)
            .unwrap()
            .unwrap()
            .item
            .started_by
            .as_deref(),
        Some("coordinator")
    );
    engine
        .create_scheduled_task(crate::NewScheduledTask {
            persona: "shopper".into(),
            title: None,
            goal: "Check the board".into(),
            in_minutes: Some(1),
            at: None,
            every_minutes: None,
        })
        .await
        .unwrap();
    clock.advance(Duration::from_secs(61));
    let claimed = engine
        .claim_due_scheduled_task(Duration::from_secs(60))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        engine
            .task(&claimed.task_id)
            .unwrap()
            .unwrap()
            .item
            .started_by
            .as_deref(),
        Some("scheduled_task")
    );
}

// Given two automatic claims for Shopper and Budget, one manual claim for Shopper, and a
//   paused Ops persona
// When the engine reads the automatic-task counts
// Then the automatic running tasks and their hourly starts are counted per persona and in
//   total, the manual claim is not counted, and the paused persona is reported
#[tokio::test]
async fn automatic_task_counts_report_running_and_hourly_usage_by_persona() {
    let (_dir, _clock, engine) = auto_engine();
    let shopper_task = owner_todo(&engine, "shopper", "Shopper automatic").await;
    let budget_task = owner_todo(&engine, "budget", "Budget automatic").await;
    let manual_task = owner_todo(&engine, "shopper", "Shopper manual").await;
    let (shopper_lock, shopper_started) =
        auto_claim(&engine, &["shopper"], 1, 4, 6, "count-shopper")
            .await
            .unwrap();
    assert_eq!(shopper_started.task.item.id, shopper_task);
    let (_, budget_started) = auto_claim(&engine, &["budget"], 1, 4, 6, "count-budget")
        .await
        .unwrap();
    assert_eq!(budget_started.task.item.id, budget_task);
    let (_, manual_started) = engine
        .claim_owner_task(
            &manual_task,
            0,
            "shopper",
            "count-manual",
            Duration::from_secs(60),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(manual_started.task.item.id, manual_task);
    engine
        .store
        .execute_batch_for_test("INSERT INTO persona(id,state) VALUES ('ops','paused')".into())
        .await;
    let counts = engine.auto_task_counts().unwrap();
    assert_eq!(counts.total_running, 2);
    let shopper = counts.personas.get("shopper").unwrap();
    assert_eq!(
        (shopper.running, shopper.started_this_hour, shopper.paused),
        (1, 1, false)
    );
    let budget = counts.personas.get("budget").unwrap();
    assert_eq!(
        (budget.running, budget.started_this_hour, budget.paused),
        (1, 1, false)
    );
    assert_eq!(
        usage(&engine, "shopper", TEST_HOUR),
        Some(i64::try_from(shopper.started_this_hour).unwrap())
    );
    assert_eq!(
        usage(&engine, "budget", TEST_HOUR),
        Some(i64::try_from(budget.started_this_hour).unwrap())
    );
    let ops = counts.personas.get("ops").unwrap();
    assert_eq!(
        (ops.running, ops.started_this_hour, ops.paused),
        (0, 0, true)
    );
    assert!(!counts.personas.contains_key("coordinator"));
    engine
        .close_delegated_task(
            &shopper_task,
            &shopper_lock,
            shopper_started.generation,
            DelegationEnd::Done {
                answer: "done".into(),
                evidence: vec![],
            },
        )
        .await
        .unwrap();
    let counts = engine.auto_task_counts().unwrap();
    assert_eq!(counts.total_running, 1);
    let shopper = counts.personas.get("shopper").unwrap();
    assert_eq!((shopper.running, shopper.started_this_hour), (0, 1));
}

// Given one eligible task for Shopper
// When an automatic claim is made with an empty persona list
// Then nothing starts and no usage row exists
#[tokio::test]
async fn an_empty_persona_list_starts_nothing() {
    let (_dir, _clock, engine) = auto_engine();
    let id = owner_todo(&engine, "shopper", "Waiting").await;
    assert!(auto_claim(&engine, &[], 4, 4, 6, "none").await.is_none());
    assert_eq!(
        task_row(&engine, &id),
        ("todo".to_owned(), String::new(), 0)
    );
    assert_eq!(usage(&engine, "shopper", TEST_HOUR), None);
    assert_eq!(usage_rows(&engine, "shopper"), "");
}

fn limits_with(
    per_persona: usize,
    total: usize,
    per_hour: usize,
    overrides: &[(&str, Option<usize>, Option<usize>)],
) -> AutoTaskLimits {
    AutoTaskLimits {
        per_persona,
        total,
        per_hour,
        personas: overrides
            .iter()
            .map(|(persona, concurrent, per_hour)| {
                (
                    (*persona).to_owned(),
                    PersonaAutoTaskLimits {
                        concurrent: *concurrent,
                        per_hour: *per_hour,
                    },
                )
            })
            .collect(),
    }
}

async fn auto_claim_with_limits(
    engine: &Engine,
    personas: &[&str],
    limits: &AutoTaskLimits,
    attempt: &str,
) -> Option<(String, DelegatedTask)> {
    let personas: Vec<String> = personas.iter().map(|p| (*p).to_owned()).collect();
    engine
        .claim_auto_task_with_limits(&personas, limits, attempt, Duration::from_secs(60))
        .await
        .unwrap()
}

async fn close_done(engine: &Engine, id: &str, lock: &str, generation: u64) {
    let closed = engine
        .close_delegated_task(
            id,
            lock,
            generation,
            DelegationEnd::Done {
                answer: "done".into(),
                evidence: vec![],
            },
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(closed.item.state, "done");
}

#[test]
fn wait_reason_codes_match_the_board_codes() {
    assert_eq!(AutoTaskWaitReason::TotalBound.code(), "total_bound");
    assert_eq!(AutoTaskWaitReason::PersonaBusy.code(), "persona_busy");
    assert_eq!(AutoTaskWaitReason::HourlyBound.code(), "hourly_bound");
}

// Given two personas with different limits: Shopper allows 1 concurrent and 1 start an
//   hour, Budget inherits the hourly default of 4 and overrides concurrency to 2
// When each persona's tasks are claimed while the global ceiling is out of reach
// Then Shopper stops at its own concurrent and hourly bounds, Budget runs 2 at once, and
//   the status entry carries the same resolved limits and wait reason
#[tokio::test]
async fn per_persona_overrides_apply_their_own_concurrent_and_hourly_limits() {
    let (_dir, _clock, engine) = auto_engine();
    let limits = limits_with(
        2,
        10,
        4,
        &[("shopper", Some(1), Some(1)), ("budget", Some(2), None)],
    );
    let shopper_one = owner_todo(&engine, "shopper", "Shopper one").await;
    let shopper_two = owner_todo(&engine, "shopper", "Shopper two").await;
    let budget_one = owner_todo(&engine, "budget", "Budget one").await;
    let budget_two = owner_todo(&engine, "budget", "Budget two").await;

    let (shopper_lock, shopper_started) =
        auto_claim_with_limits(&engine, &["shopper"], &limits, "shopper-1")
            .await
            .unwrap();
    assert_eq!(shopper_started.task.item.id, shopper_one);
    assert!(
        auto_claim_with_limits(&engine, &["shopper"], &limits, "shopper-2")
            .await
            .is_none()
    );
    assert_eq!(
        task_row(&engine, &shopper_two),
        ("todo".to_owned(), String::new(), 0)
    );

    let (_, first_budget) = auto_claim_with_limits(&engine, &["budget"], &limits, "budget-1")
        .await
        .unwrap();
    assert_eq!(first_budget.task.item.id, budget_one);
    let (_, second_budget) = auto_claim_with_limits(&engine, &["budget"], &limits, "budget-2")
        .await
        .unwrap();
    assert_eq!(second_budget.task.item.id, budget_two);
    assert!(
        auto_claim_with_limits(&engine, &["budget"], &limits, "budget-3")
            .await
            .is_none()
    );

    let counts = engine.auto_task_counts().unwrap();
    assert_eq!(counts.total_running, 3);
    let shopper = counts.personas.get("shopper").unwrap();
    assert_eq!((shopper.running, shopper.started_this_hour), (1, 1));
    assert_eq!(
        counts.wait_reason("shopper", &limits),
        Some(AutoTaskWaitReason::PersonaBusy)
    );
    let budget = counts.personas.get("budget").unwrap();
    assert_eq!((budget.running, budget.started_this_hour), (2, 2));
    assert_eq!(
        counts.wait_reason("budget", &limits),
        Some(AutoTaskWaitReason::PersonaBusy)
    );
    assert_eq!(usage(&engine, "shopper", TEST_HOUR), Some(1));
    assert_eq!(usage(&engine, "budget", TEST_HOUR), Some(2));
    assert_eq!(counts.wait_reason("ops", &limits), None);
    assert_eq!(
        limits.resolve("shopper"),
        ResolvedAutoTaskLimits {
            concurrent: 1,
            per_hour: 1,
        }
    );
    assert_eq!(
        limits.resolve("budget"),
        ResolvedAutoTaskLimits {
            concurrent: 2,
            per_hour: 4,
        }
    );
    assert_eq!(
        limits.resolve("ops"),
        ResolvedAutoTaskLimits {
            concurrent: 2,
            per_hour: 4,
        }
    );

    close_done(
        &engine,
        &shopper_one,
        &shopper_lock,
        shopper_started.generation,
    )
    .await;
    assert!(
        auto_claim_with_limits(&engine, &["shopper"], &limits, "shopper-3")
            .await
            .is_none()
    );
    assert_eq!(
        task_row(&engine, &shopper_two),
        ("todo".to_owned(), String::new(), 0)
    );
    let counts = engine.auto_task_counts().unwrap();
    let shopper = counts.personas.get("shopper").unwrap();
    assert_eq!((shopper.running, shopper.started_this_hour), (0, 1));
    assert_eq!(
        counts.wait_reason("shopper", &limits),
        Some(AutoTaskWaitReason::HourlyBound)
    );
}

fn plain(assignee: &str, title: &str) -> NewTask {
    NewTask {
        title: title.into(),
        description: "Do it".into(),
        category: "test".into(),
        due_at: None,
        assignee: assignee.into(),
        result_request: false,
    }
}

// Given a dependent task assigned to Shopper and an independent one created after it
// When automatic and manual claims run before and after the predecessor is done
// Then the dependent task is skipped while held, the independent one is still claimed,
//   and once the predecessor is done both automatic and manual claims take it
#[tokio::test]
async fn claims_skip_a_task_until_its_predecessor_is_done() {
    let (_dir, _clock, engine) = auto_engine();
    let predecessor = engine
        .create_owner_task(plain("owner", "First"), auto_now())
        .await
        .unwrap()
        .item
        .id;
    let dependent = engine
        .create_owner_task_after(goal(), vec![predecessor.clone()], auto_now())
        .await
        .unwrap();
    assert_eq!(dependent.item.after.len(), 1);
    assert_eq!(dependent.item.after[0].id, predecessor);
    assert!(
        engine
            .claim_owner_task(
                &dependent.item.id,
                0,
                "shopper",
                "manual",
                Duration::from_secs(60)
            )
            .await
            .unwrap()
            .is_none()
    );
    let independent = engine
        .create_owner_task(goal(), auto_now())
        .await
        .unwrap()
        .item
        .id;
    let claimed = auto_claim(&engine, &["shopper"], 2, 2, 10, "held")
        .await
        .expect("the independent task is claimed while the dependent one waits");
    assert_eq!(claimed.1.task.item.id, independent);

    engine.finish_task_as_owner(&predecessor, 0).await.unwrap();
    assert_eq!(
        engine.task(&predecessor).unwrap().unwrap().item.state,
        "done"
    );
    let claimed = auto_claim(&engine, &["shopper"], 2, 2, 10, "released")
        .await
        .expect("the dependent task is claimed once its predecessor is done");
    assert_eq!(claimed.1.task.item.id, dependent.item.id);

    let manual_predecessor = engine
        .create_owner_task(plain("owner", "First"), auto_now())
        .await
        .unwrap()
        .item
        .id;
    let manual_dependent = engine
        .create_owner_task_after(goal(), vec![manual_predecessor.clone()], auto_now())
        .await
        .unwrap()
        .item
        .id;
    assert!(
        engine
            .claim_owner_task(
                &manual_dependent,
                0,
                "shopper",
                "manual-1",
                Duration::from_secs(60)
            )
            .await
            .unwrap()
            .is_none()
    );
    engine
        .finish_task_as_owner(&manual_predecessor, 0)
        .await
        .unwrap();
    assert!(
        engine
            .claim_owner_task(
                &manual_dependent,
                0,
                "shopper",
                "manual-2",
                Duration::from_secs(60)
            )
            .await
            .unwrap()
            .is_some()
    );
}

// Given a task B waiting for a predecessor that failed
// When its detail and both claim paths are read
// Then B stays held and exposes the predecessor's failed state, never cascading
#[tokio::test]
async fn a_failed_predecessor_keeps_the_task_held_with_its_state_visible() {
    let (_dir, _clock, engine) = auto_engine();
    let predecessor = engine
        .create_owner_task(plain("owner", "First"), auto_now())
        .await
        .unwrap()
        .item
        .id;
    engine
        .store
        .execute_batch_for_test(format!(
            "UPDATE task SET state='failure', ever_terminal=1, revision=revision+1 WHERE id='{predecessor}'"
        ))
        .await;
    let dependent = engine
        .create_owner_task_after(goal(), vec![predecessor], auto_now())
        .await
        .unwrap();
    assert_eq!(dependent.item.after.len(), 1);
    assert_eq!(dependent.item.after[0].state, "failure");
    assert!(
        auto_claim(&engine, &["shopper"], 1, 1, 10, "failed")
            .await
            .is_none()
    );
    assert!(
        engine
            .claim_owner_task(
                &dependent.item.id,
                0,
                "shopper",
                "manual",
                Duration::from_secs(60)
            )
            .await
            .unwrap()
            .is_none()
    );
}

fn shelf() -> AgentTask {
    AgentTask {
        title: "Shelf".into(),
        goal: "Range the shelf".into(),
        agent_id: "helper".into(),
        agent_name: "Helper".into(),
        mode_wanted: "bypass".into(),
    }
}

async fn start_agent(engine: &Engine, attempt: &str) -> AgentStart {
    engine
        .start_agent_task(
            "coordinator",
            shelf(),
            attempt,
            Duration::from_secs(60),
            auto_now(),
        )
        .await
        .unwrap()
}

// Given two calls at once for one agent
// When both start
// Then one task runs and the other call is told which
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_agent_runs_one_work_however_many_ask() {
    let (_dir, _clock, engine) = auto_engine();
    let (a, b) = tokio::join!(start_agent(&engine, "a"), start_agent(&engine, "b"));
    let (task, busy) = match (a, b) {
        (AgentStart::Started { task, .. }, AgentStart::Busy(busy))
        | (AgentStart::Busy(busy), AgentStart::Started { task, .. }) => (task, busy),
        other => panic!("{other:?}"),
    };
    assert_eq!(busy, task.task.item.id);
}

// Given a task to do that was entrusted to an agent, older than a plain one
// When the owner and the board try to start it
// Then neither takes it and the board goes on to the plain one
#[tokio::test]
async fn an_entrusted_task_to_do_is_never_claimed() {
    let (_dir, _clock, engine) = auto_engine();
    let entrusted = owner_todo(&engine, "coordinator", "Entrusted").await;
    let plain = owner_todo(&engine, "coordinator", "Plain").await;
    engine
        .store
        .execute_batch_for_test(format!(
            "INSERT INTO task_agent(task_id,agent_id,agent_name,mode_wanted) \
             VALUES ('{entrusted}','helper','Helper','bypass');"
        ))
        .await;
    let lease = Duration::from_secs(60);
    let manual = engine
        .claim_owner_task(&entrusted, 0, "coordinator", "m", lease)
        .await
        .unwrap();
    assert!(manual.is_none(), "{manual:?}");
    let (_, started) = auto_claim(&engine, &["coordinator"], 4, 4, 4, "auto")
        .await
        .expect("the plain task starts");
    assert_eq!(started.task.item.id, plain);
}

// Given work entrusted to an agent whose worker is gone
// When the sweep, the owner and the board try to take it up
// Then it is failed as unknown and no claim, relaunch or reopening starts it again, while a
//   renewed lock keeps a live one running
#[tokio::test]
async fn entrusted_work_is_never_started_again() {
    let (_dir, clock, engine) = auto_engine();
    let AgentStart::Started { lock, task } = start_agent(&engine, "a").await else {
        panic!("not started");
    };
    let (id, generation) = (task.task.item.id.clone(), task.generation);
    clock.advance(Duration::from_secs(50));
    let renewed = engine
        .renew_task_lock(&id, &lock, generation, Duration::from_secs(60))
        .await
        .unwrap();
    assert!(renewed);
    clock.advance(Duration::from_secs(50));
    assert_eq!(
        engine
            .fail_expired_delegations(Duration::ZERO)
            .await
            .unwrap(),
        0
    );
    clock.advance(Duration::from_secs(50));
    assert_eq!(
        engine
            .fail_expired_delegations(Duration::ZERO)
            .await
            .unwrap(),
        1
    );
    let failed = engine.task(&id).unwrap().unwrap();
    assert_eq!(failed.item.state, "failure");
    assert!(
        failed
            .result
            .unwrap()
            .to_string()
            .contains("Résultat inconnu"),
    );
    let lost = engine
        .renew_task_lock(&id, &lock, generation, Duration::from_secs(60))
        .await
        .unwrap();
    assert!(!lost, "a failed task is held by nobody");

    let revision = failed.item.revision;
    let lease = Duration::from_secs(60);
    for claimed in [
        engine
            .claim_owner_task(&id, revision, "coordinator", "m", lease)
            .await
            .unwrap(),
        engine
            .relaunch_owner_task(&id, revision, "coordinator", "r", lease)
            .await
            .unwrap(),
    ] {
        assert!(claimed.is_none());
    }
    for state in ["todo", "waiting"] {
        let edit = TaskEdit {
            state: Some(state.into()),
            waiting_for: (state == "waiting").then(|| "later".into()),
            ..TaskEdit::default()
        };
        let outcome = engine
            .edit_task_as_owner(&id, revision, edit, auto_now())
            .await
            .unwrap();
        assert!(matches!(outcome, Edit::Refused(_)), "{state}: {outcome:?}");
    }
    // The actor matrix refuses a creator's move out of failure, whoever asks: the shared
    // transition write owns that rule, and `edit_task_as_owner` goes through it.
    assert!(!assistant_core::kanban::may_transition(
        Actor::Creator,
        TaskState::Failure,
        TaskState::Todo
    ));
    assert!(
        auto_claim(&engine, &["coordinator"], 4, 4, 4, "auto")
            .await
            .is_none()
    );
}

// Given a persona the owner paused
// When it entrusts work
// Then nothing starts and no task is written
#[tokio::test]
async fn a_paused_persona_entrusts_nothing() {
    let (_dir, _clock, engine) = auto_engine();
    engine
        .store
        .execute_batch_for_test(
            "INSERT INTO persona(id,state) VALUES ('coordinator','paused') \
             ON CONFLICT(id) DO UPDATE SET state='paused';"
                .into(),
        )
        .await;
    let refused = engine
        .start_agent_task(
            "coordinator",
            shelf(),
            "a",
            Duration::from_secs(60),
            auto_now(),
        )
        .await;
    assert!(
        matches!(refused, Err(EngineError::Invalid(_))),
        "{refused:?}"
    );
    let tasks = engine.tasks(&Default::default()).unwrap();
    assert!(tasks.items.is_empty());
}
