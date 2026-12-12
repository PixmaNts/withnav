//! A task tracking one turn a persona runs for another: the Coordinator delegates a goal, the
//! host runs the assigned persona's turn now and records how it ended. The task is created as
//! any persona's task, started under the turn's session as its lock, and closed with the
//! kanban's own transitions: the assigned persona finishes or blocks it, the system fails it,
//! its creator cancels it.

use std::time::{Duration, SystemTime};

use assistant_api::web::TaskDetail;
use assistant_core::kanban::{Actor, TaskState};
use serde_json::json;

use super::{Engine, EngineError, NewTask};
use crate::kanban::UpdateResult;
use crate::store::kanban::DelegationClose;

/// A delegated task, running under its turn's session.
#[derive(Clone, Debug, PartialEq)]
pub struct DelegatedTask {
    pub task: TaskDetail,
    /// The generation of the lock the task is running under; closing it names it again.
    pub generation: u64,
}

/// How a delegated turn ended. `evidence` lists what the turn did (its conversation, the
/// tools it ran), stored on the task as written.
#[derive(Clone, Debug, PartialEq)]
pub enum DelegationEnd {
    /// The turn answered: the assigned persona finishes the task with `answer`.
    Done {
        answer: String,
        evidence: Vec<String>,
    },
    /// The turn needed the owner (a permission, a question): the assigned persona blocks the
    /// task with `reason`, which says what to do.
    Blocked {
        reason: String,
        evidence: Vec<String>,
    },
    /// The turn failed or ran out of time: the system fails the task.
    Failed {
        reason: String,
        evidence: Vec<String>,
    },
    /// The delegating call was cancelled: its creator cancels the task.
    Cancelled {
        reason: String,
        evidence: Vec<String>,
    },
}

/// What a task a host stopped during its turn is failed with.
const INTERRUPTED: &str = "the assistant stopped before the delegated turn ended";

impl Engine {
    /// Creates `task` as persona `creator`'s, assigned to the persona that runs it, and starts
    /// it under `session_id`'s lock for `lease`. Tasks of earlier delegations whose lock
    /// expired unclosed are failed first.
    ///
    /// # Errors
    /// [`EngineError::Invalid`] for a field [`Engine::create_task`] refuses; nothing written.
    pub async fn start_delegated_task(
        &self,
        creator: &str,
        task: NewTask,
        session_id: &str,
        lease: Duration,
        now: SystemTime,
    ) -> Result<DelegatedTask, EngineError> {
        if !task.assignee.starts_with("persona:") {
            return Err(EngineError::Invalid(vec![super::tasks::invalid(
                "assignee",
                "a delegated task is assigned to a persona",
            )]));
        }
        self.store
            .fail_expired_delegations(INTERRUPTED.into(), self.clock.clone())
            .await?;
        let created = self.create_task(creator, task, now).await?;
        let lease_ms = i64::try_from(lease.as_millis()).unwrap_or(i64::MAX);
        let generation = self
            .store
            .start_delegation(
                created.item.id.clone(),
                session_id.to_owned(),
                lease_ms,
                self.clock.clone(),
            )
            .await?
            .ok_or_else(|| EngineError::Store("a created task could not be started".into()))?;
        let task = self
            .task(&created.item.id)?
            .ok_or_else(|| EngineError::Store("a started task could not be read back".into()))?;
        Ok(DelegatedTask { task, generation })
    }

    /// Records `end` on the delegated task `task_id`, if `session_id` still holds its lock at
    /// `generation`. `None` when it no longer does (its lock expired and it was failed since):
    /// nothing is written then.
    pub async fn close_delegated_task(
        &self,
        task_id: &str,
        session_id: &str,
        generation: u64,
        end: DelegationEnd,
    ) -> Result<Option<TaskDetail>, EngineError> {
        let (target, actor, result, block_reason, evidence) = match end {
            DelegationEnd::Done { answer, evidence } => (
                TaskState::Done,
                Actor::AssignedPersona,
                Some(json!({"answer": answer})),
                None,
                evidence,
            ),
            DelegationEnd::Blocked { reason, evidence } => (
                TaskState::Blocked,
                Actor::AssignedPersona,
                None,
                Some(reason),
                evidence,
            ),
            DelegationEnd::Failed { reason, evidence } => (
                TaskState::Failure,
                Actor::System,
                Some(json!({"error": reason})),
                None,
                evidence,
            ),
            DelegationEnd::Cancelled { reason, evidence } => (
                TaskState::Cancelled,
                Actor::Creator,
                Some(json!({"error": reason})),
                None,
                evidence,
            ),
        };
        let closed = self
            .store
            .close_delegation(DelegationClose {
                task_id: task_id.to_owned(),
                session_id: session_id.to_owned(),
                generation,
                target,
                actor,
                result,
                evidence,
                block_reason,
            })
            .await?;
        match closed {
            UpdateResult::Applied { .. } => Ok(self.task(task_id)?),
            _ => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        }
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

    // Given delegated tasks blocked, failed and cancelled, an owner's own todo task assigned to
    //   Shopper, and a delegation whose lease expired unclosed
    // When each is closed and a new delegation starts
    // Then each ends in its kanban state with its reason; the expired one fails; the owner's
    //   task is untouched
    #[tokio::test]
    async fn each_end_takes_its_kanban_transition_and_expired_ones_fail() {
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
        let expired = engine
            .start_delegated_task(
                "coordinator",
                goal(),
                "old",
                Duration::from_millis(1),
                SystemTime::now(),
            )
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        engine
            .start_delegated_task(
                "coordinator",
                goal(),
                "new",
                Duration::from_secs(60),
                SystemTime::now(),
            )
            .await
            .unwrap();
        let failed = engine.task(&expired.task.item.id).unwrap().unwrap();
        assert_eq!(failed.item.state, "failure");
        assert_eq!(failed.result, Some(json!({"error": INTERRUPTED})));
        let untouched = engine.task(&owners.item.id).unwrap().unwrap();
        assert_eq!(untouched, owners);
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
}
