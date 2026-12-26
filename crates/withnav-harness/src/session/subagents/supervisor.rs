use crate::layers::recorded::{Caller, Recorded};
#[cfg(any(test, feature = "test-support"))]
use crate::provider::systemone::DecisionModel;
use std::sync::Arc;
use std::time::Duration;

use super::facts::Facts;
use super::watchdog::{Clock, Evidence, RealClock, Watchdog};

#[cfg(any(test, feature = "test-support"))]
#[derive(Clone)]
pub(crate) struct TestWatchdog {
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) judge: Arc<dyn DecisionModel>,
}
#[cfg(any(test, feature = "test-support"))]
impl std::fmt::Debug for TestWatchdog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TestWatchdog")
    }
}
use crate::provider::config::load_models;
use crate::session::service::{Lifecycle, Service, SessionId};

impl Service {
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn install_watchdog_test(&self, clock: Arc<dyn Clock>, judge: Arc<dyn DecisionModel>) {
        self.test_points.install_watchdog_test(clock, judge);
    }
    pub(crate) fn start_child_watchdog(&self, child: SessionId, interval: u64) {
        if interval == 0 || self.host().only_model.is_some() {
            return;
        }
        let Some(handle) = self.handle(child) else {
            return;
        };
        let judge = load_models(
            self.config.models_path.as_deref(),
            &handle.workspace,
            &self.config.config_dir,
        )
        .ok()
        .and_then(|(models, _)| {
            crate::provider::layers::available_instinct(
                &models,
                &self.config.config_dir,
                self.client_cache.clone(),
            )
        })
        .map(|client| {
            Recorded::instinct(client, Caller::ChildWatchdog, child, &self.config.data_dir)
        });
        let service = self.clone();
        let clock: Arc<dyn Clock> = Arc::new(RealClock);
        #[cfg(any(test, feature = "test-support"))]
        let (clock, judge) = match self.test_points.watchdog_test() {
            Some(test) => {
                let judge = Recorded::new(
                    test.judge,
                    None,
                    Caller::ChildWatchdog,
                    child.to_string(),
                    crate::paths::instinct_call_log(&self.config.data_dir),
                );
                (test.clock, Some(Arc::new(judge) as Arc<dyn DecisionModel>))
            }
            None => (clock, judge),
        };
        let activity_clock = clock.clone();
        handle
            .status
            .activity
            .install_clock(Arc::new(move || activity_clock.now()));
        tokio::spawn(async move {
            let interval = Duration::from_secs(interval);
            let mut watchdog = Watchdog::new(clock.clone(), interval);
            let mut watched = Facts::new(clock.now());
            loop {
                tokio::select! {
                    biased;
                    _ = handle.session_cancel.cancelled() => break,
                    _ = handle.status.watchdog.supervisor_cancel.cancelled() => break,
                    _ = clock.sleep(interval) => {}
                }
                let link = match service.child_metadata(child).await {
                    Ok(Some(link)) => link,
                    Ok(None) => break,
                    Err(error) => {
                        tracing::warn!(%child, %error, "child watchdog metadata read failed");
                        continue;
                    }
                };
                if link.status != "running" {
                    break;
                }
                if service.host().only_model.is_some() {
                    continue;
                }
                if !watchdog.due()
                    || handle.lifecycle != Lifecycle::Active
                    || !handle.status.watchdog_eligible()
                {
                    continue;
                }
                // The counts come from the child's stored events, read before the evidence so
                // the evidence is the fresher of the two. Unreadable: the model is told
                // "unjudged", never given zeros.
                let snapshot = watched
                    .read(
                        service.history(),
                        child,
                        clock.now(),
                        &handle.session_cancel,
                    )
                    .await;
                let evidence = {
                    // Snapshot the turn identity before awaiting the judge.
                    let activity = handle
                        .status
                        .activity
                        .0
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    Evidence {
                        goal: link.goal,
                        since_last_message_secs: clock
                            .now()
                            .saturating_duration_since(activity.last_message)
                            .as_secs(),
                        since_last_tool_call_secs: clock
                            .now()
                            .saturating_duration_since(activity.last_tool)
                            .as_secs(),
                        last_tool_call: activity.last_tool_call.clone(),
                        last_tool_result: activity.last_tool_result.clone(),
                        step_count: activity.steps,
                    }
                    .bounded()
                };
                let Some(generation) = handle.status.watchdog.generation() else {
                    continue;
                };
                if let Some(checked) = watchdog
                    .check(
                        judge.as_deref(),
                        &evidence,
                        snapshot.as_ref(),
                        &handle.session_cancel,
                    )
                    .await
                    && let Err(error) = service
                        .apply_watchdog(
                            link.parent_id,
                            child,
                            generation,
                            checked,
                            evidence,
                            snapshot.map(|s| s.counts),
                        )
                        .await
                {
                    tracing::error!(%child, %error, "child watchdog outcome failed");
                }
            }
        });
    }
}
