//! The owner starts a scheduled workflow before its hour.

use super::{Engine, EngineError};

/// What asking to start a workflow now came to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HandStart {
    /// One run was admitted.
    Started(String),
    /// The same start was asked a moment ago, or a run he started has not ended: that run.
    Already(String),
    /// Why none was: a stable code.
    Refused(&'static str),
    Missing,
}

impl Engine {
    /// Starts one run of the version of `workflow` in service, as its schedule would, under the
    /// same limits; the next occurrence is unchanged.
    pub async fn start_by_hand(&self, workflow: &str) -> Result<HandStart, EngineError> {
        let now = self.clock_now_ms()?;
        let occurred = time::OffsetDateTime::from_unix_timestamp(now / 1_000)
            .ok()
            .and_then(|at| {
                at.format(&time::format_description::well_known::Rfc3339)
                    .ok()
            })
            .ok_or_else(|| EngineError::Store("the clock is out of range".into()))?;
        self.install_clock().await?;
        let (started, source) = self
            .store
            .admit_by_hand(workflow.to_owned(), occurred, now, self.clock.clone())
            .await?;
        match source {
            Some(crate::cron::SOURCE) => self.cron_drive.notify_one(),
            Some(_) => self.clocks.notify_one(),
            None => {}
        }
        Ok(started)
    }
}
