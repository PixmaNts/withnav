//! One automatic task start: the board claims the oldest eligible task for a persona whose
//! switch is on, under the host's bounds, and hands it to the same task turn runner and stop
//! registry the owner's manual start uses.

use std::sync::Arc;

use assistant_engine::DelegationEnd;

use super::HostState;
use crate::delegation::{LEASE_MARGIN, TURN_TIMEOUT, TaskStart};

impl HostState {
    /// Starts at most one eligible automatic task and returns whether it claimed one; a caller
    /// loops while this returns true. The personas are the served personas whose live
    /// definition has automatic tasks on, and the bounds are those read from `assistant.json`.
    /// Nothing is claimed when no persona is eligible, no task qualifies, or a bound is full.
    pub async fn start_auto_task(&self) -> bool {
        let Some(conversations) = &self.conversations else {
            return false;
        };
        let host = Arc::clone(&conversations.host);
        let bounds = host.dirs.auto_tasks;
        let personas = host.auto_task_personas();
        let attempt = ulid::Ulid::generate().to_string();
        let (lock, started) = match self
            .engine
            .claim_auto_task(
                &personas,
                bounds.per_persona,
                bounds.total,
                bounds.per_hour,
                &attempt,
                TURN_TIMEOUT + LEASE_MARGIN,
            )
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
        tokio::spawn(async move {
            let target = started.task.item.assignee.id.as_deref().and_then(|id| {
                host.live.current().persona(id).cloned().filter(|target| {
                    host.services.contains_key(target)
                        && host.roots.contains_key(target)
                        && host.files.contains_key(target)
                })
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
        true
    }
}
