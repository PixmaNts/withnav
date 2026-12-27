//! The one capability a session hands to its host: queuing a flow note.

use super::service::SessionHandle;

/// A cloneable handle that can only queue a flow note for ONE session
/// incarnation. A session resumed under the same id is a new incarnation: a
/// sender kept from the old one fails with `"session stopped"` and never
/// reaches the new one.
#[derive(Clone, Debug)]
pub struct SessionSender {
    handle: SessionHandle,
}

impl SessionSender {
    /// Queues untrusted flow data at the next safe boundary, without admission. A wake held back
    /// by the session's flow-wake cooldown is reported as the error `"wake cooldown"` rather than
    /// accepted silently, so the editor keeps its document baseline and the run is recorded as
    /// suppressed rather than applied.
    pub fn queue_flow_note_report(
        &self,
        text: String,
        flow: String,
        run_id: String,
        wake: bool,
    ) -> Result<(), String> {
        if self.handle.session_cancel.is_cancelled() {
            return Err("session stopped".into());
        }
        self.handle
            .status
            .queue_flow_note_report(text, flow, run_id, wake, false)
    }
    pub(super) fn new(handle: SessionHandle) -> Self {
        Self { handle }
    }
}
