//! The Captain's answer to a `permission.requested`.

use serde::Deserialize;
use ulid::Ulid;
use withnav_harness::error::ServerError;
use withnav_harness::session::CaptainAnswer;

/// `POST /v1/sessions/:id/permissions/:request_id` body.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnswerPermissionRequest {
    pub decision: DecisionKind,
    /// What the model reads back on a denial.
    #[serde(default)]
    pub message: Option<String>,
    /// The `call_digest` of the `permission.requested` the answer was given for: another
    /// one is `409 permission_stale`.
    #[serde(default)]
    pub call_digest: Option<String>,
    /// The `turn_id` of that `permission.requested`, checked the same way.
    #[serde(default)]
    pub turn_id: Option<Ulid>,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DecisionKind {
    AllowOnce,
    AllowAlways,
    Reject,
    AllowFolder,
    AllowConfigSession,
    AllowSkillMachine,
    Deny,
    /// "Hold for me": stop the parallel review and keep the card.
    Hold,
}

/// The message a denial carries when the Captain gave none.
const DEFAULT_DENIAL: &str = "the user denied this tool call";

/// The harness answer a request body asks for. A denial message over the limit is a malformed
/// body; a machine-wide skill approval cannot be given over HTTP and is answered as stale.
pub fn captain_answer(
    decision: DecisionKind,
    message: Option<String>,
) -> Result<CaptainAnswer, ServerError> {
    use withnav_harness::agent::permissions::PermissionDecision;
    if matches!(decision, DecisionKind::Reject | DecisionKind::Deny)
        && message.as_ref().is_some_and(|message| {
            message.len() > withnav_harness::agent::permissions::REJECT_MESSAGE_MAX_BYTES
        })
    {
        return Err(ServerError::MalformedBody(
            withnav_harness::agent::permissions::REJECT_MESSAGE_LIMIT_ERROR.into(),
        ));
    }
    let decision = match decision {
        DecisionKind::Hold => None,
        DecisionKind::AllowOnce => Some(PermissionDecision::AllowOnce),
        DecisionKind::AllowAlways => Some(PermissionDecision::AllowAlways),
        DecisionKind::Reject => Some(PermissionDecision::Reject {
            message: message.filter(|m| !m.trim().is_empty()),
        }),
        DecisionKind::AllowFolder => Some(PermissionDecision::AllowFolder),
        DecisionKind::AllowConfigSession => Some(PermissionDecision::AllowConfigSession),
        DecisionKind::AllowSkillMachine => return Err(ServerError::PermissionStale),
        DecisionKind::Deny => Some(PermissionDecision::Deny {
            message: message
                .filter(|m| !m.trim().is_empty())
                .unwrap_or_else(|| DEFAULT_DENIAL.to_string()),
        }),
    };
    Ok(match decision {
        Some(decision) => CaptainAnswer::Decide(decision),
        None => CaptainAnswer::Hold,
    })
}
