//! The engine's loops while a host serves: started by one call and stopped together.

use tokio::task::JoinSet;

use super::Engine;

impl Engine {
    /// Start every loop a serving host owes the engine but the reminders ([`Engine::run_reminders`]),
    /// which only write firings and may go on longer. Dropping the set stops them, which a host
    /// does before it closes what they act through. What a stop cuts off stays in engine.db: the
    /// next start takes it up and sends no call twice.
    pub fn run_workers(&self) -> JoinSet<()> {
        let mut workers = JoinSet::new();
        let engine = self.clone();
        workers.spawn(async move {
            // In this order: the purge starts once the runs a previous server left are recovered.
            engine.recover_at_startup().await;
            engine.run_retention().await;
        });
        // Each its own task, so that a slow run of one never delays another.
        workers.spawn(self.clone().run_clock());
        workers.spawn(self.clone().run_cron());
        workers.spawn(self.clone().run_owner_done());
        workers.spawn(self.clone().run_webhook());
        workers.spawn(self.clone().run_event_runs());
        workers
    }

    /// Run what a previous server left queued, or claimed when it stopped, and say how it went.
    async fn recover_at_startup(&self) {
        match self.drain_at_startup().await {
            Ok(0) => {}
            Ok(finished) => eprintln!("finished {finished} queued workflow runs"),
            Err(error) => {
                tracing::error!(%error, "draining queued runs at start failed");
                eprintln!("queued workflow runs could not be drained ({error})");
            }
        }
    }
}
