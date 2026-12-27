//! Why a step ends its run with a record in the run's path: what it records, the cause the owner
//! reads and how the run ends.

use serde_json::{Value, json};

use crate::kanban::TaskUpdateRefusal;
use crate::ports::models::ModelError;
use crate::ports::transform::TransformError;
use crate::refusal::Refusal;
use crate::store::runs::FinishOutcome;

/// Every way a step ends its run with a record. The words are stored: do not change them. The
/// store alone writes one other, `effect_unknown`, over whatever ending it is given when an
/// agent's call is left in doubt.
pub(crate) enum FailureCode {
    /// An extension no longer offers its tool as the step expects it, or a step would hand data
    /// to another model than a persona keeps to: the sentence the owner reads.
    ExtensionUnfit(String),
    ToolTextMissing,
    ToolTextTooLong,
    /// No object of the persona's answers is the declared result; `fault` says why, in the
    /// owner's words.
    AgentResultMismatch {
        fault: Option<String>,
    },
    AgentTurnLimit,
    AgentOutputLimit,
    ChooseUnshowable,
    ChooseTooMany,
    ChooseNoTitle,
    ChooseTooLarge,
    /// A test case chose a number the computed list does not have.
    ChooseFixtureUnlisted,
    ScheduleTooFar,
    ScheduleAtInvalid,
    CallArgumentsInvalid,
    CallWaitExpired {
        run_id: String,
    },
    CallMissing,
    CallChildFailed {
        run_id: String,
        state: String,
        cause: Option<String>,
    },
    CallOutputMismatch {
        run_id: String,
    },
    CallConflict,
    /// The call was not admitted: the refusal names the failure.
    CallRefused(Refusal),
    Transform(TransformError),
    TransformResultInvalid,
    TaskWaitingForInvalid,
    TaskAfterInvalid,
    TaskNotFound,
    TaskAmbiguous {
        candidates: Vec<String>,
        matches: usize,
    },
    SeenKeyInvalid,
    TaskUpdateRefused(TaskUpdateRefusal),
    /// The decision model gave no answer: what its call spent is recorded with the error.
    NoDecision {
        error: ModelError,
        model: String,
        usage: Value,
        elapsed_ms: u64,
    },
}

/// The word a failed decision is recorded under. Not a stable code: the run's page leaves it out
/// (`store::workflow_views::is_stable_code`).
fn no_decision_name(error: ModelError) -> &'static str {
    match error {
        ModelError::Unavailable => "Unavailable",
        ModelError::Timeout => "Timeout",
        ModelError::InvalidResponse => "InvalidResponse",
        ModelError::OutputTooLarge => "OutputTooLarge",
    }
}

/// What a [`FailureCode`] writes when it ends a run.
pub(crate) struct Failure {
    pub(crate) outcome: FinishOutcome,
    /// The run's failure cause; `None` leaves the one of its outcome.
    pub(crate) cause: Option<String>,
    /// The run's last node result: the name under `error`, and what goes with it.
    pub(crate) record: Value,
}

impl FailureCode {
    pub(crate) fn name(&self) -> &str {
        match self {
            Self::ExtensionUnfit(_) => "extension_unfit",
            Self::ToolTextMissing => "tool_text_missing",
            Self::ToolTextTooLong => "tool_text_too_long",
            Self::AgentResultMismatch { .. } => "agent_result_mismatch",
            Self::AgentTurnLimit => "agent_turn_limit",
            Self::AgentOutputLimit => "agent_output_limit",
            Self::ChooseUnshowable => "choose_unshowable",
            Self::ChooseTooMany => "choose_too_many",
            Self::ChooseNoTitle => "choose_no_title",
            Self::ChooseTooLarge => "choose_too_large",
            Self::ChooseFixtureUnlisted => super::choose::UNLISTED,
            Self::ScheduleTooFar => "schedule_too_far",
            Self::ScheduleAtInvalid => "schedule_at_invalid",
            Self::CallArgumentsInvalid => "invalid_workflow_call_arguments",
            Self::CallWaitExpired { .. } => "workflow_call_wait_expired",
            Self::CallMissing => "workflow_call_missing",
            Self::CallChildFailed { .. } => "workflow_call_child_failed",
            Self::CallOutputMismatch { .. } => "workflow_call_output_mismatch",
            Self::CallConflict => "workflow_call_conflict",
            Self::CallRefused(refusal) => refusal.code(),
            Self::Transform(error) => crate::ports::transform::failure_code(*error),
            Self::TransformResultInvalid => "transform_result_invalid",
            Self::TaskWaitingForInvalid => "task_waiting_for_invalid",
            Self::TaskAfterInvalid => "task_after_invalid",
            Self::TaskNotFound => "task_not_found",
            Self::TaskAmbiguous { .. } => "task_ambiguous",
            Self::SeenKeyInvalid => "seen_key_invalid",
            Self::TaskUpdateRefused(refusal) => refusal.code(),
            Self::NoDecision { error, .. } => no_decision_name(*error),
        }
    }

    pub(crate) fn failure(&self) -> Failure {
        let name = self.name();
        // What goes with the name in the record, and the cause.
        let (detail, cause) = match self {
            Self::ExtensionUnfit(sentence) => (json!({"reason": sentence}), Some(sentence.clone())),
            Self::AgentResultMismatch { fault: Some(fault) } => (
                json!({"reason": name, "fault": fault}),
                Some(format!("{name}: {fault}")),
            ),
            // The name is its own reason and cause.
            Self::AgentResultMismatch { fault: None }
            | Self::ToolTextMissing
            | Self::ToolTextTooLong
            | Self::AgentTurnLimit
            | Self::AgentOutputLimit
            | Self::ChooseUnshowable
            | Self::ChooseTooMany
            | Self::ChooseNoTitle
            | Self::ChooseTooLarge
            | Self::ChooseFixtureUnlisted => (json!({"reason": name}), Some(name.to_owned())),
            Self::CallRefused(refusal) => (
                json!({"reason": refusal.to_string()}),
                Some(name.to_owned()),
            ),
            Self::ScheduleTooFar | Self::ScheduleAtInvalid => (json!({}), Some(name.to_owned())),
            Self::CallOutputMismatch { run_id } => {
                (json!({"run_id": run_id}), Some(name.to_owned()))
            }
            Self::CallWaitExpired { run_id } => (
                json!({"run_id": run_id}),
                Some(format!("{name}: child workflow run {run_id}")),
            ),
            Self::CallChildFailed {
                run_id,
                state,
                cause,
            } => (
                json!({"run_id": run_id, "state": state, "cause": cause}),
                Some(format!("child workflow run {run_id} ended {state}")),
            ),
            // Named in the run's path only.
            Self::TaskAmbiguous {
                candidates,
                matches,
            } => (json!({"candidates": candidates, "matches": matches}), None),
            Self::CallArgumentsInvalid
            | Self::CallMissing
            | Self::CallConflict
            | Self::Transform(_)
            | Self::TransformResultInvalid
            | Self::TaskWaitingForInvalid
            | Self::TaskAfterInvalid
            | Self::TaskNotFound
            | Self::SeenKeyInvalid
            | Self::TaskUpdateRefused(_) => (json!({}), None),
            Self::NoDecision {
                model,
                usage,
                elapsed_ms,
                ..
            } => (
                json!({"model": model, "usage": usage, "elapsed_ms": elapsed_ms}),
                None,
            ),
        };
        let mut record = json!({"error": name});
        if let (Some(fields), Some(detail)) = (record.as_object_mut(), detail.as_object()) {
            fields.extend(detail.clone());
        }
        // An extension that does not fit does not count towards the failures that stop a
        // workflow, which runs again once the extension fits, or once it is revised.
        let outcome = match self {
            Self::ExtensionUnfit(_) => FinishOutcome::OutsideServiceUnavailable,
            Self::NoDecision { error, .. } => match error {
                ModelError::Timeout => FinishOutcome::TimedOut,
                ModelError::Unavailable => FinishOutcome::OutsideServiceUnavailable,
                ModelError::InvalidResponse | ModelError::OutputTooLarge => {
                    FinishOutcome::InvalidModelResponse
                }
            },
            _ => FinishOutcome::Failed,
        };
        Failure {
            outcome,
            cause,
            record,
        }
    }
}
