//! The engine's source-facing operations: read the active definition, run the host's N1 worker
//! for a source program, admit one event with health in the same transaction, record a failed
//! run's short health reason, and drive the runs its events started.

use super::{Engine, EngineError};
use crate::ports::transform::{TransformError, TransformReply, TransformRequest};
use crate::source::{ActiveSource, SourceAdmission, SourceClaim, SourceStop};
use crate::workers::drive;
use bosco_core::api::web::SourceOutage;
use serde_json::Value;

impl Engine {
    /// The HTTP input sources in service that failed their last three checks or more, by id.
    pub fn source_outages(&self) -> Result<Vec<SourceOutage>, EngineError> {
        Ok(self.store.source_outages()?)
    }

    /// The source's active definition, version and generation, when it is an active HTTP input.
    pub fn active_source(&self, source_id: &str) -> Result<Option<ActiveSource>, EngineError> {
        Ok(self.store.active_source(source_id)?)
    }

    /// Admit one source event in one writer transaction: a stopped source or a superseded
    /// generation admits nothing; an id already admitted for this source is a duplicate without
    /// a conflict record; otherwise the event is admitted as `source.<id>@1`, fanning out to its
    /// subscribers, and health is recorded checked with the time in the same transaction.
    pub async fn admit_source_event(
        &self,
        source_id: &str,
        generation: i64,
        payload: Value,
        event_id: &str,
    ) -> Result<SourceAdmission, EngineError> {
        Ok(self
            .store
            .admit_source_event(
                source_id.to_owned(),
                generation,
                payload,
                event_id.to_owned(),
                self.clock.clone(),
            )
            .await?)
    }

    /// Record a failed fetch or run's short fixed reason on the source, only while it is still
    /// active at that generation.
    pub async fn record_source_unhealthy(
        &self,
        source_id: &str,
        generation: i64,
        reason: &str,
    ) -> Result<(), EngineError> {
        self.store
            .record_source_unhealthy(
                source_id.to_owned(),
                generation,
                reason.to_owned(),
                self.clock.clone(),
            )
            .await?;
        Ok(())
    }

    /// Run one N1 program through the host's worker, off the async runtime. A host with no
    /// configured worker fails with [`TransformError::Unavailable`].
    pub async fn run_transform(&self, request: TransformRequest) -> TransformReply {
        let Some(runner) = self.transforms() else {
            return TransformReply::Failed {
                code: TransformError::Unavailable,
                message: "the host gave the engine no N1 worker".into(),
            };
        };
        match tokio::task::spawn_blocking(move || runner.run(request)).await {
            Ok(reply) => reply,
            Err(_) => TransformReply::Failed {
                code: TransformError::WorkerCrashed,
                message: "the transform worker task failed".into(),
            },
        }
    }

    /// Claim the one due occurrence of active source `source_id` at the engine's clock: its
    /// cursor advances to that occurrence in the same transaction that re-checks the source
    /// active, or nothing is claimed.
    pub async fn claim_source_occurrence(
        &self,
        source_id: &str,
    ) -> Result<Option<SourceClaim>, EngineError> {
        let cutoff = self.clock_now_ms()?;
        Ok(self
            .store
            .claim_source_occurrence(source_id.to_owned(), cutoff)
            .await?)
    }

    /// Stop source `source_id` at `generation`; a stale generation changes nothing and reports
    /// the source as it is.
    pub async fn stop_source(
        &self,
        source_id: &str,
        generation: i64,
    ) -> Result<SourceStop, EngineError> {
        Ok(self
            .store
            .stop_source(source_id.to_owned(), generation)
            .await?)
    }

    /// Drive the queued runs of installed source `source_id`; returns how many finished.
    pub async fn drive_source_runs(&self, source_id: &str) -> Result<u64, EngineError> {
        drive::drain_source(
            &self.store,
            self.clock.clone(),
            self.ports(),
            source_id.to_owned(),
            None,
            None,
        )
        .await
    }
}

#[cfg(test)]
mod run_tests;
#[cfg(test)]
mod tests;
