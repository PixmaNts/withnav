//! The owner's scheduled tasks, run by the serving host: at each deadline, one unattended
//! turn of the scheduled task's persona, the same turn as a delegation ([`crate::delegation`]): its own
//! service, model, definition, grants read live, memory and folder, the shell and fetch it holds
//! included. Its title and goal, which the owner wrote or accepted, are his request to the
//! permission flow (ADR 0029).
//!
//! The engine claims each firing with its task before any model is called
//! ([`bosco_engine::Engine::claim_due_scheduled_task`]): no firing overlaps the previous one's
//! task, missed ones are coalesced, and a firing a stopped host left running is failed at the
//! next start, never run again. The goal reaches the persona as the owner's schedule
//! (`schedule:owner`, never the owner's own words nor Bosco's): the owner wrote it
//! when scheduling. The task is the owner's, assigned to the persona, category `scheduled task`, with
//! `scheduled task:<id>` and the conversation in its evidence. No worker of its own: the loop runs in
//! `bosco serve`, on the engine's clock. A scheduled task that asks a kept display again
//! ([`crate::displays::refresh`]) is claimed and closed the same way, without a conversation.

use std::sync::{Arc, Weak};

use bosco_engine::{ClaimedScheduledTask, DelegationEnd, Engine};
use tokio_util::sync::CancellationToken;

use crate::persona_host::HostCore;
use crate::task_run::{self, Claim, Job, LEASE_MARGIN, TURN_TIMEOUT};

/// Claims every firing due now and starts its turn; returns the turns started.
pub(crate) async fn fire_due(
    host: &Arc<HostCore>,
    engine: &Engine,
) -> Vec<tokio::task::JoinHandle<()>> {
    let mut started = Vec::new();
    loop {
        match engine
            .claim_due_scheduled_task(TURN_TIMEOUT + LEASE_MARGIN)
            .await
        {
            Ok(Some(claimed)) => {
                started.push(tokio::spawn(run(Arc::clone(host), engine.clone(), claimed)));
            }
            Ok(None) => return started,
            Err(error) => {
                tracing::error!(%error, "claiming a due scheduled_task failed");
                return started;
            }
        }
    }
}

/// Fires scheduled tasks as they come due, for as long as the host lives.
pub(crate) async fn run_scheduled_tasks(host: Weak<HostCore>, engine: Engine) {
    loop {
        let Some(live) = host.upgrade() else {
            return;
        };
        fire_due(&live, &engine).await;
        drop(live);
        engine.wait_for_scheduled_tasks().await;
    }
}

/// Runs one claimed firing and closes its task with the turn's outcome.
async fn run(host: Arc<HostCore>, engine: Engine, claimed: ClaimedScheduledTask) {
    let scheduled_task = &claimed.scheduled_task;
    let claim = Claim::new(&claimed.task_id, &claimed.lock, claimed.generation);
    if let Some((app, name)) = &claimed.trigger {
        let evidence = vec![
            format!("scheduled_task:{}", scheduled_task.id),
            format!("app:{app}"),
        ];
        let end = match host.apps.fired(app, name).await {
            Ok(answer) => DelegationEnd::Done { answer, evidence },
            Err(reason) => DelegationEnd::Failed { reason, evidence },
        };
        task_run::close(&engine, &claim, end).await;
        return;
    }
    if let Some(display) = &scheduled_task.display_id {
        let end = crate::displays::refresh::fire(&host, &claimed, display).await;
        task_run::close(&engine, &claim, end).await;
        return;
    }
    let Some(target) = host
        .live
        .current()
        .persona(&scheduled_task.persona)
        .cloned()
    else {
        let end = DelegationEnd::Failed {
            reason: format!("no persona {} runs in Bosco", scheduled_task.persona),
            evidence: vec![format!("scheduled_task:{}", scheduled_task.id)],
        };
        task_run::close(&engine, &claim, end).await;
        return;
    };
    let cancel = CancellationToken::new();
    let _ = task_run::launch(
        &host,
        &engine,
        &target,
        &cancel,
        Job::Scheduled {
            claim,
            scheduled_task: scheduled_task.id.clone(),
            title: scheduled_task.title.clone(),
            goal: scheduled_task.goal.clone(),
        },
    )
    .await;
}
