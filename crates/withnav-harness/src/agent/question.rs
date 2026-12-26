//! What a conversation waits on: a text or a choice, a secret, or a permission for one held call.
//! The actor keeps it ([`AgentActor::pending`]); here are its end without the call running, and
//! how it is found again in the history of a restored conversation.

use std::path::PathBuf;

use serde_json::Value;

use super::actor::AgentActor;
use super::permissions::PermissionRequest;
use super::response::HumanRequest;
use crate::provider::ToolCall;
use crate::provider::openai::ChatMessage;

/// What the model reads for a call that was waiting or running when the process ended: whether
/// it ran is unknown.
pub(crate) const UNFINISHED: &str =
    "interrupted: the session ended before this call finished; it may not have run";

#[derive(Debug, Clone, PartialEq)]
pub enum Question {
    /// A written message or a choice is the result of the `ask` call `tool_call_id`.
    Ask { tool_call_id: String },
    /// The secrets route settles the `request_secret` call `tool_call_id`.
    Secret { tool_call_id: String },
    /// `call` has not run: it waits for a decision on `request`, and the sibling calls of the
    /// same assistant message that follow it wait behind it.
    Permission {
        request: Box<PermissionRequest>,
        call: ToolCall,
        remaining_calls: Vec<ToolCall>,
        /// For `write` and `edit`: the canonical file the request was made for. The call runs
        /// on an approval only if it still resolves there.
        destination: Option<PathBuf>,
        /// The model steps left in the turn when the call was held.
        steps_left: usize,
    },
}

impl Question {
    pub(crate) fn about(request: &HumanRequest) -> Self {
        let tool_call_id = request.tool_call_id.clone();
        if request.kind.as_deref() == Some(crate::secrets::SECRET_KIND) {
            Self::Secret { tool_call_id }
        } else {
            Self::Ask { tool_call_id }
        }
    }

    /// Whether the call `id` still waits for this question.
    fn holds(&self, id: &str) -> bool {
        match self {
            Self::Ask { tool_call_id } | Self::Secret { tool_call_id } => tool_call_id == id,
            Self::Permission {
                call,
                remaining_calls,
                ..
            } => call.id == id || remaining_calls.iter().any(|call| call.id == id),
        }
    }
}

impl AgentActor {
    /// Settles every call a pending permission holds as not run. For a stop; a pending `ask` is
    /// left as it is.
    pub fn interrupt_pending_permission(&mut self) {
        self.end_skill_turn();
        self.close_unrun(crate::agent::run_loop::NOT_RUN);
    }

    /// Ends a permission request without running anything: the model reads `said` for each call
    /// it held. Any other question is left as it is.
    pub(super) fn close_unrun(&mut self, said: &str) {
        let Some(Question::Permission {
            request,
            call,
            remaining_calls,
            ..
        }) = self
            .pending
            .take_if(|question| matches!(question, Question::Permission { .. }))
        else {
            return;
        };
        self.cancel_pending_decision(&request);
        for call in std::iter::once(call).chain(remaining_calls) {
            self.push_result(call.id, said);
        }
    }

    /// A question nobody answers ends as `cancelled` in the decision table.
    fn cancel_pending_decision(&self, request: &PermissionRequest) {
        if let (Some(id), Some(store)) = (request.decision_id, &self.permission_store) {
            // Off the runtime thread: nothing waits on this write.
            store.detach(move |store| {
                if let Err(error) = store.update_outcome(
                    id,
                    crate::permission::decisions::Outcome::Cancelled,
                    None,
                    None,
                ) {
                    tracing::warn!(%error, "permission decision outcome not recorded");
                }
            });
        }
    }

    fn push_result(&mut self, tool_call_id: String, content: &str) {
        self.transcript.push(ChatMessage::Tool {
            tool_call_id,
            content: content.into(),
            answered_by: None,
            images: Vec::new(),
        });
    }

    /// The calls of the last assistant message that have no result, as the history holds them.
    fn calls_without_result(&self) -> Vec<ToolCall> {
        let Some(last) = self
            .transcript
            .iter()
            .rposition(|m| matches!(m, ChatMessage::Assistant { .. }))
        else {
            return Vec::new();
        };
        let ChatMessage::Assistant { tool_calls, .. } = &self.transcript[last] else {
            return Vec::new();
        };
        let answered = |id: &str| {
            self.transcript[last + 1..]
                .iter()
                .any(|m| matches!(m, ChatMessage::Tool { tool_call_id, .. } if tool_call_id == id))
        };
        tool_calls
            .iter()
            .filter(|call| !answered(&call.id))
            .map(|call| ToolCall {
                id: call.id.clone(),
                name: call.function.name.clone(),
                args: serde_json::from_str(&call.function.arguments).unwrap_or(Value::Null),
                args_valid: true,
            })
            .collect()
    }

    /// Finds again the human call a restored conversation waits on: the one of the last
    /// assistant message without a result. The history is used rather than the `agent.yield`
    /// event, which lacks the call id, and a dangling `ask` needs its result whatever the events
    /// say. A malformed `request_secret` is not a human call: [`Self::settle_unanswered_calls`]
    /// takes it.
    ///
    /// Returns whether a waiting question was settled with the host's refusal instead: the
    /// transcript then changed, and the caller stores it.
    pub fn restore_question(&mut self) -> bool {
        self.pending = None;
        let Some(waiting) = self
            .calls_without_result()
            .into_iter()
            .rfind(crate::agent::response::is_human_call)
        else {
            return false;
        };
        // A host that gates every action is asked again: a question it refuses now is settled
        // with that refusal under its own id and never waits for an answer.
        if self.host.gate.is_some() {
            let refusal = if self.tool_allowed(&waiting.name) {
                self.gate_refusal(super::host::GatePoint::Yield, &waiting, None)
            } else {
                Some(format!(
                    "tool '{}' is disabled by this session's policy",
                    waiting.name
                ))
            };
            if let Some(message) = refusal {
                super::run_loop::append_tool_result(
                    self,
                    &waiting.id,
                    &crate::tools::ToolResult::error("tool_error", message),
                );
                return true;
            }
        }
        self.pending = Some(Question::about(
            &crate::agent::response::human_request_from(&waiting),
        ));
        false
    }

    /// For a restored transcript: settles, as interrupted, every call of the last assistant
    /// message that has no result and that no question holds. Such a call was running, or held
    /// by a request that expired, when the process ended; it is never run again. Returns how
    /// many were settled.
    pub fn settle_unanswered_calls(&mut self) -> usize {
        let mut unanswered = self.calls_without_result();
        if let Some(question) = &self.pending {
            unanswered.retain(|call| !question.holds(&call.id));
        }
        let count = unanswered.len();
        for call in unanswered {
            self.push_result(call.id, UNFINISHED);
        }
        count
    }
}
