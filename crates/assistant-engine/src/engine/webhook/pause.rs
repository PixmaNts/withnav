//! The owner's pause and resume of a workflow woken only by the webhook source, as the engine
//! offers them to a host: a preview, then a confirmation with the preview's token
//! ([`crate::store::webhook::pause`]). Crate-internal until a web route exposes them behind the
//! owner's authentication; nothing calls them outside tests yet.
#![cfg_attr(not(test), allow(dead_code))]

use std::sync::Arc;

use super::super::{Engine, EngineError};
use crate::store::webhook::pause::{Confirmed, PauseAction, PauseKey, PausePreview, parse_token};
use crate::webhook::valid_workflow_id;

/// What a confirmation came to.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum PauseConfirmed {
    /// Committed at this control revision.
    Applied { revision: i64 },
    /// The observed facts changed since the token's preview, or the token was signed for another
    /// workflow, action or engine run: nothing written; a fresh preview to show instead, with
    /// its blockers and no token when the transition is refused now.
    Stale(Box<PausePreview>),
    /// Not a token or not a workflow id: nothing read or written.
    Rejected,
}

/// Why a pause operation cannot run on this engine: it found no random source when it opened.
/// Everything else in the engine works; pauses are refused rather than signed with a weak key.
const NO_KEY: &str = "workflow pause is unavailable: no random source when the engine opened";

impl Engine {
    fn pause_key(&self) -> Result<&Arc<PauseKey>, EngineError> {
        self.pause_key
            .as_ref()
            .ok_or_else(|| EngineError::Store(NO_KEY.into()))
    }

    /// What pausing or resuming `workflow` would do now, and the token that confirms exactly
    /// that. A blocking read in one snapshot.
    pub(crate) fn workflow_pause_preview(
        &self,
        workflow: &str,
        action: PauseAction,
    ) -> Result<PausePreview, EngineError> {
        if !valid_workflow_id(workflow) {
            return Err(EngineError::Invalid(vec![assistant_api::web::Diagnostic {
                code: "invalid_workflow".into(),
                path: "/workflow".into(),
                step_id: None,
                message: "a workflow id is 1 to 128 visible ASCII characters".into(),
            }]));
        }
        let key = self.pause_key()?;
        Ok(self.store.workflow_pause_preview(workflow, action, key)?)
    }

    /// Applies the transition `token` previewed, if the facts it signed are still those the
    /// writer reads. A resume wakes the webhook worker once committed; the worker also drains at
    /// start and every minute, so a lost wake only delays the backlog.
    pub(crate) async fn confirm_workflow_pause(
        &self,
        workflow: &str,
        action: PauseAction,
        token: &str,
    ) -> Result<PauseConfirmed, EngineError> {
        let Some(tag) = parse_token(token) else {
            return Ok(PauseConfirmed::Rejected);
        };
        if !valid_workflow_id(workflow) {
            return Ok(PauseConfirmed::Rejected);
        }
        let key = Arc::clone(self.pause_key()?);
        let confirmed = self
            .store
            .confirm_workflow_pause(workflow.to_owned(), action, tag, key)
            .await?;
        Ok(match confirmed {
            Confirmed::Applied { revision } => {
                if action == PauseAction::Resume {
                    self.webhook.notify_one();
                }
                PauseConfirmed::Applied { revision }
            }
            Confirmed::Stale(preview) => PauseConfirmed::Stale(preview),
        })
    }
}
