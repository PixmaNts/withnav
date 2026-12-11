//! Running workflows: drain the queued runs the engine drives, and, in a demo home, admit one
//! synthetic invoice and run the workflows it triggers.

use assistant_api::input::Admission;

use super::{Engine, EngineError};
use crate::admission::ParsedEvent;
use crate::demo::{self, invoices::DemoInvoice};
use crate::workers::drive;

/// What submitting a sample invoice did.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum InvoiceSubmitted {
    /// A new event: its admission id, and the runs the drain after it finished.
    Admitted {
        admission_id: i64,
        runs_finished: usize,
    },
    /// The same invoice (same reference, same fields) was already admitted: no new event. Runs a
    /// stopped process left queued are driven all the same.
    Duplicate {
        admission_id: i64,
        runs_finished: usize,
    },
    /// The reference was already admitted with other fields: refused, recorded as a conflict.
    Conflict,
    /// This home is not a demo home: sample invoices are refused there.
    NotDemo,
}

impl Engine {
    /// Requeue the expired claims of the runs the engine drives, then run every queued one to its
    /// end; returns how many runs finished. Called at `assistant serve` start and after each
    /// sample invoice: there is no background scheduler.
    pub async fn drain_runs(&self) -> Result<usize, EngineError> {
        drive::drain(&self.store, self.clock.clone(), None).await
    }

    /// [`Engine::drain_runs`] after an admission: the event is stored whatever the drain does, so
    /// a drain error is logged and its runs stay queued for the next drain (0 finished).
    async fn drain_logged(&self) -> usize {
        self.drain_runs().await.unwrap_or_else(|error| {
            tracing::error!(%error, "draining runs after an admission failed; they stay queued");
            0
        })
    }

    /// [`Engine::drain_runs`], calling `before_finish` before each run is finished (tests).
    #[cfg(test)]
    pub(crate) async fn drain_with(
        &self,
        before_finish: &drive::BeforeFinish,
    ) -> Result<usize, EngineError> {
        drive::drain(&self.store, self.clock.clone(), Some(before_finish)).await
    }

    /// Admit `invoice` as a `demo.invoice@1` event from the demonstration source, then drain.
    /// Refused ([`InvoiceSubmitted::NotDemo`]) unless this engine.db is in a demo home; a field
    /// out of bounds is [`EngineError::Invalid`], with nothing written.
    pub async fn submit_demo_invoice(
        &self,
        invoice: &DemoInvoice,
    ) -> Result<InvoiceSubmitted, EngineError> {
        if !demo::marker(self.store.path()).is_file() {
            return Ok(InvoiceSubmitted::NotDemo);
        }
        let bytes = invoice.event().map_err(EngineError::Invalid)?;
        let event = ParsedEvent::parse(&bytes)
            .map_err(|_| EngineError::Store("a sample invoice did not parse".into()))?;
        match self
            .store
            .admit_demo_event(event, self.clock.clone())
            .await?
        {
            Admission::Admitted { admission_id } => Ok(InvoiceSubmitted::Admitted {
                admission_id,
                runs_finished: self.drain_logged().await,
            }),
            Admission::Duplicate { admission_id } => Ok(InvoiceSubmitted::Duplicate {
                admission_id,
                runs_finished: self.drain_logged().await,
            }),
            Admission::Conflict => Ok(InvoiceSubmitted::Conflict),
            other => Err(EngineError::Store(format!(
                "a sample invoice was not admitted: {other:?}"
            ))),
        }
    }
}

#[cfg(test)]
mod tests;
