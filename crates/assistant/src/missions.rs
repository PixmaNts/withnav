//! The owner's scheduled missions, run by the serving host: at each deadline, one unattended
//! turn of the mission's persona, the same turn as a delegation ([`crate::delegation`]): its own
//! service, model, definition, grants read live, memory and folder; but no shell nor fetch, and
//! its goal is not taken as the owner's request: he has not agreed that one acts outside while he
//! is away.
//!
//! The engine claims each firing with its task before any model is called
//! ([`assistant_engine::Engine::claim_due_mission`]): no firing overlaps the previous one's
//! task, missed ones are coalesced, and a firing a stopped host left running is failed at the
//! next start, never run again. The goal reaches the persona as the owner's schedule
//! (`schedule:owner`, never the owner's own words nor the Coordinator's): the owner wrote it
//! when scheduling. The task is the owner's, assigned to the persona, category `mission`, with
//! `mission:<id>` and the conversation in its evidence. No worker of its own: the loop runs in
//! `bosco serve`, on the engine's clock. A mission that asks a kept display again
//! ([`crate::displays::refresh`]) is claimed and closed the same way, without a conversation.

use std::sync::{Arc, Weak};

use assistant_engine::{ClaimedMission, DelegationEnd, Engine};
use tokio_util::sync::CancellationToken;
use withnav_harness::agent::host::SuppliedRequest;

use crate::grants::Opening;

use crate::delegation::{
    LEASE_MARGIN, OpenTaskError, TURN_TIMEOUT, attempt_open_failed, open_task_turn, run_turn,
    track_attempt,
};
use crate::persona_host::HostCore;

/// The source of a mission's goal in the persona's conversation: the owner's schedule.
const SOURCE: &str = "schedule:owner";

/// What a mission's conversation opens with, before the goal.
const BRIEF: &str = "The owner scheduled the mission below for you; it runs now, at its \
deadline. The owner is not in this conversation: nobody can answer a question or approve an \
action here. Work with what you are allowed to do, then end with your answer for the owner.\n\n\
Mission:\n";

/// Claims every firing due now and starts its turn; returns the turns started.
pub(crate) async fn fire_due(
    host: &Arc<HostCore>,
    engine: &Engine,
) -> Vec<tokio::task::JoinHandle<()>> {
    let mut started = Vec::new();
    loop {
        match engine.claim_due_mission(TURN_TIMEOUT + LEASE_MARGIN).await {
            Ok(Some(claimed)) => {
                started.push(tokio::spawn(run(Arc::clone(host), engine.clone(), claimed)));
            }
            Ok(None) => return started,
            Err(error) => {
                tracing::error!(%error, "claiming a due mission failed");
                return started;
            }
        }
    }
}

/// Fires missions as they come due, for as long as the host lives.
pub(crate) async fn run_missions(host: Weak<HostCore>, engine: Engine) {
    loop {
        let Some(live) = host.upgrade() else {
            return;
        };
        fire_due(&live, &engine).await;
        drop(live);
        engine.wait_for_missions().await;
    }
}

/// Runs one claimed firing and closes its task with the turn's outcome.
async fn run(host: Arc<HostCore>, engine: Engine, claimed: ClaimedMission) {
    let mission = &claimed.mission;
    if let Some((extension, name)) = &claimed.meeting {
        let evidence = vec![
            format!("mission:{}", mission.id),
            format!("extension:{extension}"),
        ];
        let end = match host.extensions.fired(extension, name).await {
            Ok(answer) => DelegationEnd::Done { answer, evidence },
            Err(reason) => DelegationEnd::Failed { reason, evidence },
        };
        return close(&engine, &claimed, end).await;
    }
    if let Some(display) = &mission.display_id {
        let end = crate::displays::refresh::fire(&host, &claimed, display).await;
        return close(&engine, &claimed, end).await;
    }
    let evidence = vec![format!("mission:{}", mission.id)];
    let target = host.live.current().persona(&mission.persona).cloned();
    let cancel = CancellationToken::new();
    let end = match target {
        None => DelegationEnd::Failed {
            reason: format!("no persona {} runs in Bosco", mission.persona),
            evidence,
        },
        Some(target) => match open_task_turn(&host, &target, opening(&mission.goal), &cancel).await
        {
            Ok(turn) => {
                if track_attempt(
                    &host,
                    &engine,
                    &turn,
                    &claimed.task_id,
                    &claimed.lock,
                    claimed.generation,
                )
                .await
                {
                    let prompt = format!("{BRIEF}{}", mission.goal);
                    run_turn(&turn, SOURCE, &prompt, &cancel, evidence).await.0
                } else {
                    attempt_open_failed(evidence)
                }
            }
            Err(OpenTaskError::TimedOut) => DelegationEnd::Failed {
                reason: "the persona's conversation could not be opened in time".into(),
                evidence,
            },
            Err(OpenTaskError::Cancelled) => DelegationEnd::Failed {
                reason: "the persona's conversation could not be opened".into(),
                evidence,
            },
            Err(OpenTaskError::Failed(reason)) => DelegationEnd::Failed { reason, evidence },
        },
    };
    close(&engine, &claimed, end).await;
}

/// He accepted the goal when he scheduled it; [`Opening::scheduled`] says what that is worth.
fn opening(goal: &str) -> Opening {
    Opening {
        request: Some(SuppliedRequest {
            captain: goal.to_owned(),
            wording: None,
        }),
        scheduled: true,
    }
}

async fn close(engine: &Engine, claimed: &ClaimedMission, end: DelegationEnd) {
    match engine
        .close_delegated_task(&claimed.task_id, &claimed.lock, claimed.generation, end)
        .await
    {
        Ok(Some(_)) => {}
        Ok(None) => tracing::warn!(
            task = claimed.task_id,
            "a mission's task was closed already"
        ),
        Err(error) => tracing::error!(%error, task = claimed.task_id, "recording a mission's end"),
    }
}
