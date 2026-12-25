//! One automatic task start: the board claims the oldest eligible task for a persona whose
//! switch is on, under the host's bounds, and hands it to the same task turn runner and stop
//! registry the owner's manual start uses.

use std::sync::Arc;

use assistant_api::web::{AutoTasksStatus, PersonaAutoTasksStatus};
use assistant_engine::DelegationEnd;
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};

use super::{HostState, problem};
use crate::delegation::{LEASE_MARGIN, TURN_TIMEOUT, TaskStart};

/// `GET /api/v1/auto-tasks`: the automatic-start bounds, the total running and one entry per
/// persona the host knows, from one engine read and the live definitions.
pub(super) async fn status(State(state): State<HostState>) -> Response {
    let Some(conversations) = &state.conversations else {
        return problem::problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "conversations_unavailable",
            vec![],
        );
    };
    let counts = match super::handlers::engine_read(state.engine.clone(), |engine| {
        engine.auto_task_counts()
    })
    .await
    {
        Ok(counts) => counts,
        Err(failure) => return failure.into_response(),
    };
    let host = &conversations.host;
    let roster = host.live.current();
    let limits = host.auto_task_limits(&roster);
    let personas = roster
        .personas()
        .map(|persona| {
            let id = persona.id();
            let counts = counts.personas.get(id);
            let resolved = limits.resolve(id);
            PersonaAutoTasksStatus {
                persona: id.to_owned(),
                served: host.serves_in(&roster, id),
                on: roster.definition(persona).is_some_and(|d| d.auto_tasks),
                paused: counts.is_some_and(|counts| counts.paused),
                running: counts.map_or(0, |counts| counts.running),
                started_this_hour: counts.map_or(0, |counts| counts.started_this_hour),
                concurrent: resolved.concurrent,
                per_hour: resolved.per_hour,
            }
        })
        .collect();
    Json(AutoTasksStatus {
        per_persona: limits.per_persona,
        total: limits.total,
        per_hour: limits.per_hour,
        total_running: counts.total_running,
        personas,
    })
    .into_response()
}

impl HostState {
    /// Runs the automatic-task loop for as long as the host serves: fail task locks that expired
    /// past their margin, start every eligible automatic task the bounds allow, then wait for a
    /// board change or 30 seconds.
    pub async fn run_auto_tasks(self) {
        loop {
            // An agent's run alive here keeps its task, whatever its lock says after a sleep.
            let alive = self
                .conversations
                .as_ref()
                .map(|chats| chats.host.agent_runs.alive())
                .unwrap_or_default();
            match self
                .engine
                .fail_expired_delegations_except(LEASE_MARGIN, alive)
                .await
            {
                Ok(_) => {}
                Err(error) => tracing::error!(%error, "failing expired task locks failed"),
            }
            while self.start_auto_task().await {}
            self.engine.wait_for_board_change().await;
        }
    }

    /// Aborts every automatic-task turn still running and waits for its task to stop, so a
    /// stopping host leaves those tasks running for the next start to fail as interrupted
    /// instead of closing them from a session that is closing anyway.
    pub async fn stop_auto_tasks(&self) {
        let turns = {
            let mut turns = self
                .auto_turns
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            std::mem::take(&mut *turns)
        };
        for turn in turns {
            turn.abort();
            let _ = turn.await;
        }
    }

    /// Starts at most one eligible automatic task and returns whether it claimed one; a caller
    /// loops while this returns true. The personas are the served personas whose live
    /// definition has automatic tasks on, and the bounds are those read from `bosco.json`.
    /// Nothing is claimed when no persona is eligible, no task qualifies, or a bound is full.
    pub async fn start_auto_task(&self) -> bool {
        let Some(conversations) = &self.conversations else {
            return false;
        };
        let host = Arc::clone(&conversations.host);
        let roster = host.live.current();
        let limits = host.auto_task_limits(&roster);
        let personas = host.auto_task_personas_in(&roster);
        let attempt = ulid::Ulid::generate().to_string();
        let (lock, started) = match self
            .engine
            .claim_auto_task_with_limits(&personas, &limits, &attempt, TURN_TIMEOUT + LEASE_MARGIN)
            .await
        {
            Ok(Some(claimed)) => claimed,
            Ok(None) => {
                tracing::debug!("no automatic task to start");
                return false;
            }
            Err(error) => {
                tracing::error!(%error, "claiming an automatic task failed");
                return false;
            }
        };
        let handle = self.owner_turns.register(&started.task);
        let engine = self.engine.clone();
        let join = tokio::spawn(async move {
            let target = started.task.item.assignee.id.as_deref().and_then(|id| {
                host.live
                    .current()
                    .persona(id)
                    .cloned()
                    .filter(|target| host.is_running(target))
            });
            match target {
                Some(target) => {
                    crate::delegation::run_owner_task(
                        host,
                        target,
                        engine,
                        lock,
                        started,
                        TaskStart::Board,
                        &handle.cancel,
                    )
                    .await;
                }
                None => {
                    let end = DelegationEnd::Failed {
                        reason: "the persona assigned to the task is no longer served by this host"
                            .into(),
                        evidence: vec![],
                    };
                    match engine
                        .close_delegated_task(&started.task.item.id, &lock, started.generation, end)
                        .await
                    {
                        Ok(Some(_)) => {}
                        Ok(None) => tracing::warn!(
                            task_id = %started.task.item.id,
                            "automatic task no longer held its turn fence"
                        ),
                        Err(error) => tracing::error!(
                            %error,
                            task_id = %started.task.item.id,
                            "recording an automatic task's failure failed"
                        ),
                    }
                }
            }
            drop(handle);
        });
        let mut turns = self
            .auto_turns
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        turns.retain(|turn| !turn.is_finished());
        turns.push(join);
        true
    }
}
