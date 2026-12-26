use super::*;
use crate::{
    store::{open_reader, open_writer},
    test_support::clock::ControlledClock,
};
use assistant_core::execution::RunState;
use std::time::{Duration, UNIX_EPOCH};

#[tokio::test]
async fn terminal_failures_invalidate_once_in_finish_order() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("runs.db");
    let writer = open_writer(&path).unwrap();
    for sql in [
        include_str!("../migrations/event_workflow_run.sql"),
        include_str!("../migrations/node_effect_output.sql"),
        include_str!("../migrations/definition_grant_settings.sql"),
        include_str!("../migrations/task.sql"),
        include_str!("../migrations/task_agent.sql"),
        include_str!("../migrations/agent_call.sql"),
        include_str!("../migrations/nested_workflow_call.sql"),
    ] {
        writer.execute_batch(sql).unwrap();
    }
    writer.execute_batch("INSERT INTO definition_version VALUES ('workflow','wf',1,'fixture','{}'); INSERT INTO workflow(id,mode,state,active_version) VALUES ('wf','parallel','enabled',1); INSERT INTO run(id,workflow_id,definition_version,state,admission_sequence,claim_owner,claim_generation,claim_expiry,next_node,remaining_allowance_ms) VALUES ('a','wf',1,'running',1,'w',1,100,'done',50),('b','wf',1,'running',2,'w',1,100,'done',50),('c','wf',1,'running',3,'w',1,100,'done',50),('d','wf',1,'running',4,'w',1,100,'done',50);").unwrap();
    let store = Store::start_writer(path.clone(), writer, 4).unwrap();
    let clock = Arc::new(ControlledClock::new(UNIX_EPOCH + Duration::from_millis(10)));
    let finish = |id: &str, outcome| {
        store.finish_run(
            ClaimToken::new(id.into(), "w".into(), 1).unwrap(),
            outcome,
            "done".into(),
            0,
            "coordinator".into(),
            clock.clone(),
        )
    };
    finish("a", FinishOutcome::Failed).await.unwrap();
    finish("b", FinishOutcome::OutsideServiceUnavailable)
        .await
        .unwrap();
    finish("c", FinishOutcome::TimedOut).await.unwrap();
    finish("d", FinishOutcome::Failed).await.unwrap();
    assert_eq!(
        finish("d", FinishOutcome::Failed).await,
        Err(RunError::StaleClaim)
    );
    let reader = open_reader(&path).unwrap();
    let row:(String,i64,i64)=reader.query_row("SELECT state,failure_streak,(SELECT count(*) FROM task WHERE kind='incident') FROM workflow WHERE id='wf'",[],|r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!(row, ("invalid".into(), 3, 1));
    let description: String = reader
        .query_row(
            "SELECT description FROM task WHERE kind='incident'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(description, "Three consecutive runs failed or timed out.");
    assert_eq!(
        reader
            .query_row(
                "SELECT count(DISTINCT finished_sequence) FROM run WHERE finished_at=10",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        4
    );
}

#[tokio::test]
async fn terminal_refusals_leave_the_run_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fence.db");
    let writer = open_writer(&path).unwrap();
    for sql in [
        include_str!("../migrations/event_workflow_run.sql"),
        include_str!("../migrations/node_effect_output.sql"),
        include_str!("../migrations/definition_grant_settings.sql"),
        include_str!("../migrations/task.sql"),
        include_str!("../migrations/task_agent.sql"),
        include_str!("../migrations/agent_call.sql"),
    ] {
        writer.execute_batch(sql).unwrap();
    }
    writer.execute_batch("INSERT INTO definition_version VALUES ('workflow','wf',1,'fixture','{}'); INSERT INTO workflow(id,mode,state,active_version) VALUES ('wf','parallel','enabled',1); INSERT INTO run(id,workflow_id,definition_version,state,admission_sequence,claim_owner,claim_generation,claim_expiry,next_node,remaining_allowance_ms) VALUES ('r','wf',1,'running',1,'w',2,100,'done',50);").unwrap();
    let store = Store::start_writer(path.clone(), writer, 4).unwrap();
    let clock = Arc::new(ControlledClock::new(UNIX_EPOCH + Duration::from_millis(10)));
    for (owner, generation, node, iteration, expected) in [
        ("wrong", 2, "done", 0, RunError::StaleClaim),
        ("w", 1, "done", 0, RunError::StaleClaim),
        ("w", 2, "wrong", 0, RunError::IterationMismatch),
        ("w", 2, "done", 1, RunError::IterationMismatch),
    ] {
        assert_eq!(
            store
                .finish_run(
                    ClaimToken::new("r".into(), owner.into(), generation).unwrap(),
                    FinishOutcome::Failed,
                    node.into(),
                    iteration,
                    "coordinator".into(),
                    clock.clone()
                )
                .await,
            Err(expected)
        );
    }
    assert_eq!(
        store
            .finish_run(
                ClaimToken::new("r".into(), "w".into(), 2).unwrap(),
                FinishOutcome::Cancelled,
                "done".into(),
                0,
                "coordinator".into(),
                clock.clone()
            )
            .await,
        Err(RunError::InvalidTransition)
    );
    clock.set_wall(UNIX_EPOCH + Duration::from_millis(100));
    assert_eq!(
        store
            .finish_run(
                ClaimToken::new("r".into(), "w".into(), 2).unwrap(),
                FinishOutcome::Failed,
                "done".into(),
                0,
                "coordinator".into(),
                clock
            )
            .await,
        Err(RunError::StaleClaim)
    );
    let reader = open_reader(&path).unwrap();
    assert_eq!(
        reader
            .query_row("SELECT state FROM run WHERE id='r'", [], |r| r
                .get::<_, String>(0))
            .unwrap(),
        "running"
    );
    assert_eq!(
        reader
            .query_row(
                "SELECT failure_streak FROM workflow WHERE id='wf'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        0
    );
}

// Given each way a run can end, and each state of a run
// When the two SQL lists, the column's CHECK and the stored words are read
// Then every ending is finished, each list names exactly the states `is_finished` puts there, and
//   the column admits exactly the stored words
#[test]
fn the_sql_lists_of_run_states_are_the_ones_the_states_give() {
    for outcome in [
        FinishOutcome::Succeeded,
        FinishOutcome::FailureBranch,
        FinishOutcome::Failed,
        FinishOutcome::InvalidModelResponse,
        FinishOutcome::TimedOut,
        FinishOutcome::Cancelled,
        FinishOutcome::Revoked,
        FinishOutcome::RevokedFailureBranch,
        FinishOutcome::OutsideServiceUnavailable,
        FinishOutcome::AgentEffectUnknown(1),
    ] {
        let state = crate::store::run_state(outcome.state());
        assert!(state.is_some_and(RunState::is_finished), "{outcome:?}");
    }
    let words = |list: &'static str| {
        let mut words: Vec<&str> = list
            .split(',')
            .map(|word| word.trim().trim_matches('\''))
            .collect();
        words.sort_unstable();
        words
    };
    let stored = |finished: bool| {
        let mut words: Vec<&str> = crate::store::RUN_STATES
            .iter()
            .filter(|(_, state)| state.is_finished() == finished)
            .map(|(word, _)| *word)
            .collect();
        words.sort_unstable();
        words
    };
    assert_eq!(words(sql_finished_run_states!()), stored(true));
    assert_eq!(words(sql_unfinished_run_states!()), stored(false));
    let column = include_str!("../migrations/event_workflow_run.sql")
        .split_once("CHECK (state IN (")
        .and_then(|(_, rest)| rest.split_once("))"))
        .map(|(list, _)| list)
        .expect("the run state's CHECK");
    let mut every = [stored(true), stored(false)].concat();
    every.sort_unstable();
    assert_eq!(words(column), every);
}
