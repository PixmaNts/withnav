//! Test hooks of the Telegram channel: one pass of polling and the fakes' timing. No production
//! caller reads them.

use std::sync::Arc;
use std::time::Duration;

use tokio::task::JoinSet;

use super::{ChannelError, Inner, TelegramChannel, TelegramRuntime};

impl TelegramRuntime {
    #[must_use]
    pub fn with_start_problem(self, problem: Option<String>) -> Self {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .start_problem = problem;
        self
    }
}

impl TelegramChannel {
    /// Changes the channel before it is shared (tests).
    fn alter(mut self, change: impl FnOnce(&mut Inner)) -> Self {
        if let Some(inner) = Arc::get_mut(&mut self.inner) {
            change(inner);
        }
        self
    }

    /// Shortens the pause before another try (tests).
    #[doc(hidden)]
    #[must_use]
    pub fn with_retry_pause(self, pause: Duration) -> Self {
        self.alter(|inner| inner.retry = pause)
    }

    /// Shortens how long one file may take to arrive (tests).
    #[doc(hidden)]
    #[must_use]
    pub fn with_download_timeout(self, timeout: Duration) -> Self {
        self.alter(|inner| inner.download_timeout = timeout)
    }

    /// Runs once a conversation is open and its images stored, before the turn is sent
    /// (tests).
    #[doc(hidden)]
    #[must_use]
    pub fn with_before_submit(self, hook: Arc<dyn Fn() + Send + Sync>) -> Self {
        self.alter(|inner| inner.before_submit = Some(hook))
    }

    /// Reads one batch of updates, handles each, waits for the turns to end and then shows them
    /// and sends what is due; returns how many were the owner's messages it delivered or answered.
    ///
    /// # Errors
    /// A failed request, an unreadable state, or a stopped host.
    pub async fn poll_once(&self) -> Result<usize, ChannelError> {
        let mut jobs = JoinSet::new();
        let handled = self.inner.read_batch(&mut jobs).await?;
        while jobs.join_next().await.is_some() {}
        self.inner.at_rest().await;
        let (_keep, never) = tokio::sync::watch::channel(false);
        self.inner.follow_all(&never).await;
        self.inner.send_agent_questions().await;
        self.inner.send_due().await;
        Ok(handled)
    }

    /// [`TelegramChannel::poll_once`] without waiting or showing anything; what goes on beside
    /// the polling stays in `jobs`.
    ///
    /// # Errors
    /// As [`TelegramChannel::poll_once`].
    #[doc(hidden)]
    pub async fn poll_detached(&self, jobs: &mut JoinSet<()>) -> Result<usize, ChannelError> {
        self.inner.read_batch(jobs).await
    }
}

impl Inner {
    /// Waits until no followed conversation has a turn running or to run, for
    /// [`super::TelegramChannel::poll_once`].
    async fn at_rest(&self) {
        let Ok(host) = self.persona_host() else {
            return;
        };
        for place in self.places() {
            while let Ok(Some((session, _))) = self.thread_of(&place)
                && let Some(service) = host.service(&place.persona)
                && let Ok(handle) = service.routable_handle(session).await
                && let Ok(events) = service.events_after(session, None).await
                && (handle.status.has_queued_captain()
                    || handle.actor_state() == "running"
                    // Taken up and not running yet.
                    || events.iter().rev().find_map(|event| match event.kind.as_str() {
                        "turn.end" => Some(false),
                        "message.received" | "permission.resolved" | "turn.start" => Some(true),
                        _ => None,
                    }) == Some(true))
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
    }
}
