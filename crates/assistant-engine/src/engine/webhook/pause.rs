//! The owner's pause and resume of a workflow woken only by the webhook source, as the engine
//! offers them to a host: a preview, then a confirmation with the preview's token
//! ([`crate::store::webhook::pause`]). Crate-internal until a web route exposes them behind the
//! owner's authentication; nothing calls them outside tests yet.
#![cfg_attr(not(test), allow(dead_code))]

use super::super::{Engine, EngineError};
use crate::store::webhook::pause::{Confirmed, PauseAction, PausePreview, parse_token};
use crate::webhook::valid_workflow_id;

/// What a confirmation came to.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum PauseConfirmed {
    /// Committed at this control revision.
    Applied { revision: i64 },
    /// The facts changed since the token's preview, or the token was signed for another
    /// workflow, action or engine run: nothing written; a fresh preview to show instead.
    Stale(PausePreview),
    /// The facts still refuse the transition: nothing written.
    Blocked(PausePreview),
    /// Not a token or not a workflow id: nothing read or written.
    Rejected,
}

impl Engine {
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
        Ok(self
            .store
            .workflow_pause_preview(workflow, action, &self.pause_key)?)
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
        let confirmed = self
            .store
            .confirm_workflow_pause(
                workflow.to_owned(),
                action,
                tag,
                std::sync::Arc::clone(&self.pause_key),
            )
            .await?;
        Ok(match confirmed {
            Confirmed::Applied { revision } => {
                if action == PauseAction::Resume {
                    self.webhook.notify_one();
                }
                PauseConfirmed::Applied { revision }
            }
            Confirmed::Stale(preview) => PauseConfirmed::Stale(preview),
            Confirmed::Blocked(preview) => PauseConfirmed::Blocked(preview),
        })
    }
}
