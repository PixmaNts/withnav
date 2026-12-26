//! Why a workflow call or an owner's note is refused before anything is written. The host reads
//! [`Refusal::code`] and shows the words, which the model reads too: do not change them.

use std::fmt;

use crate::notes::{KIND, KIND_VERSION};
use crate::store::limits::RUNS_PER_DAY_REACHED;

/// One refusal of a note or a call.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Refusal {
    /// The workflow's runs are paused.
    WorkflowPaused,
    /// The workflow reached the cap of runs it accepts in a day.
    RunsPerDayReached,
    /// An identity of the call is blank, too long or holds a control character.
    InvalidRequest,
    /// The engine admits nothing now: its database file or its disk fails the admission's checks.
    Unavailable,
    /// The run calling no longer holds its claim.
    StaleParentClaim,
    WorkflowCallCycle,
    WorkflowCallDepthExceeded,
    /// The arguments do not fit the callable input; what is wrong with them.
    InvalidInput(String),
    UnknownWorkflow,
    NoActiveVersion,
    WorkflowNotEnabled,
    PersonaPaused,
    PersonaUnavailable,
    NotCallable,
    Unauthorized,
    /// The call would hand the caller's data to another model than the one it keeps to, in the
    /// owner's words.
    OtherModel(String),
    /// The workflow takes no note now.
    NoteNotTaken {
        workflow: String,
        why: NoteReason,
    },
}

/// Why a workflow takes no note: what the words of [`Refusal::NoteNotTaken`] say.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum NoteReason {
    /// Unknown, or its card still waits for the owner.
    NotApproved,
    NoActiveVersion,
    Retired,
    /// In another state than enabled, under its stored word.
    NotEnabled {
        state: String,
    },
    PersonaPaused,
    /// Not subscribed to the owner's notes.
    NotSubscribed,
}

impl Refusal {
    /// The stable name of the refusal.
    pub fn code(&self) -> &'static str {
        match self {
            Self::WorkflowPaused => "workflow_paused",
            Self::RunsPerDayReached => RUNS_PER_DAY_REACHED,
            Self::InvalidRequest => "invalid_request",
            Self::Unavailable => "unavailable",
            Self::StaleParentClaim => "stale_parent_claim",
            Self::WorkflowCallCycle => "workflow_call_cycle",
            Self::WorkflowCallDepthExceeded => "workflow_call_depth_exceeded",
            Self::InvalidInput(_) => "invalid_input",
            Self::UnknownWorkflow => "unknown_workflow",
            Self::NoActiveVersion => "no_active_version",
            Self::WorkflowNotEnabled => "workflow_not_enabled",
            Self::PersonaPaused => "persona_paused",
            Self::PersonaUnavailable => "persona_unavailable",
            Self::NotCallable => "not_callable",
            Self::Unauthorized => "unauthorized",
            Self::OtherModel(_) => "other_model",
            Self::NoteNotTaken { .. } => "workflow_unavailable",
        }
    }
}

/// The code, followed by what is wrong for the refusals that say it; a note's refusal is its
/// words alone.
impl fmt::Display for Refusal {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput(detail) | Self::OtherModel(detail) => {
                write!(out, "{}: {detail}", self.code())
            }
            Self::NoteNotTaken { workflow, why } => match why {
                NoteReason::NotApproved => write!(
                    out,
                    "no approved workflow {workflow}: it is unknown, or its card waits for the owner"
                ),
                NoteReason::NoActiveVersion => write!(out, "{workflow} has no active version"),
                NoteReason::Retired => write!(out, "{workflow} is retired by its owner"),
                NoteReason::NotEnabled { state } => {
                    write!(out, "{workflow} is {state}, not enabled")
                }
                NoteReason::PersonaPaused => write!(out, "the persona of {workflow} is paused"),
                NoteReason::NotSubscribed => {
                    write!(
                        out,
                        "{workflow} does not subscribe to {KIND}@{KIND_VERSION}"
                    )
                }
            },
            _ => out.write_str(self.code()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Given each refusal of a note or a call
    // When the host reads its code and shows its words
    // Then both are those the model read before
    #[test]
    fn each_refusal_keeps_its_code_and_words() {
        let plain = [
            (Refusal::WorkflowPaused, "workflow_paused"),
            (Refusal::RunsPerDayReached, "runs_per_day_reached"),
            (Refusal::InvalidRequest, "invalid_request"),
            (Refusal::Unavailable, "unavailable"),
            (Refusal::StaleParentClaim, "stale_parent_claim"),
            (Refusal::WorkflowCallCycle, "workflow_call_cycle"),
            (
                Refusal::WorkflowCallDepthExceeded,
                "workflow_call_depth_exceeded",
            ),
            (Refusal::UnknownWorkflow, "unknown_workflow"),
            (Refusal::NoActiveVersion, "no_active_version"),
            (Refusal::WorkflowNotEnabled, "workflow_not_enabled"),
            (Refusal::PersonaPaused, "persona_paused"),
            (Refusal::PersonaUnavailable, "persona_unavailable"),
            (Refusal::NotCallable, "not_callable"),
            (Refusal::Unauthorized, "unauthorized"),
        ];
        for (refusal, word) in plain {
            assert_eq!((refusal.code(), refusal.to_string()), (word, word.into()));
        }
        let detailed = Refusal::InvalidInput("arguments too large".into());
        assert_eq!(detailed.code(), "invalid_input");
        assert_eq!(detailed.to_string(), "invalid_input: arguments too large");
        let other = Refusal::OtherModel("« ops » lit avec autre".into());
        assert_eq!(other.code(), "other_model");
        assert_eq!(other.to_string(), "other_model: « ops » lit avec autre");
        for (why, words) in [
            (
                NoteReason::NotApproved,
                "no approved workflow tri: it is unknown, or its card waits for the owner",
            ),
            (NoteReason::NoActiveVersion, "tri has no active version"),
            (NoteReason::Retired, "tri is retired by its owner"),
            (
                NoteReason::NotEnabled {
                    state: "invalid".into(),
                },
                "tri is invalid, not enabled",
            ),
            (NoteReason::PersonaPaused, "the persona of tri is paused"),
            (
                NoteReason::NotSubscribed,
                "tri does not subscribe to owner.note@1",
            ),
        ] {
            let note = Refusal::NoteNotTaken {
                workflow: "tri".into(),
                why,
            };
            assert_eq!(note.code(), "workflow_unavailable");
            assert_eq!(note.to_string(), words);
        }
    }
}
