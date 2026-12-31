//! What a conversation waits on: a text or a choice, a secret, or a permission for one held call.
//! The actor keeps it ([`AgentActor::pending`]); here are its one end without the call running,
//! and how a restored conversation finds it again in its history.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::actor::AgentActor;
use super::permissions::PermissionRequest;
use super::response::{ASK_TOOL, HumanRequest};
use crate::provider::ToolCall;
use crate::provider::openai::ChatMessage;
use crate::tools::secret::REQUEST_SECRET_TOOL;

/// What the model reads for a call that may have been running when the process ended: whether it
/// ran is unknown, and a send or a write made again could be made twice.
pub(crate) const UNFINISHED: &str = "interrupted: the session ended before this call finished; \
     it may have been done. If it changes something, check before doing it again";

/// What the model reads for a call that was only waiting, for an answer or for a permission: it
/// did not act. Stored transcripts of earlier versions also hold it for a call cut while running.
pub(crate) const UNFINISHED_WAITING: &str =
    "interrupted: the session ended before this call finished; it may not have run";

/// What the model reads for a question the owner ignored.
pub(crate) const NO_ANSWER: &str = "no answer: this is neither a yes nor a no, and nothing was \
                                    done. Ask again if you still need it.";

#[derive(Debug, Clone, PartialEq)]
pub enum Question {
    /// A written message or a choice is the result of its `ask` call.
    Ask(Box<HumanRequest>),
    /// The secrets route settles its `request_secret` call.
    Secret(Box<HumanRequest>),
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
    /// What an answer names: a permission's request id, else the call that asked.
    pub(crate) fn id(&self) -> String {
        match self {
            Self::Ask(request) | Self::Secret(request) => request.tool_call_id.clone(),
            Self::Permission { request, .. } => request.id.to_string(),
        }
    }

    pub(crate) fn about(request: HumanRequest) -> Self {
        if request.kind.as_deref() == Some(crate::secrets::SECRET_KIND) {
            Self::Secret(Box::new(request))
        } else {
            Self::Ask(Box::new(request))
        }
    }

    #[cfg(test)]
    pub(crate) fn ask(tool_call_id: &str) -> Self {
        Self::about(crate::agent::response::human_request_from(&ToolCall {
            id: tool_call_id.into(),
            name: crate::agent::response::ASK_TOOL.into(),
            args: Value::Null,
            args_valid: true,
        }))
    }

    /// Whether the call `id` still waits for this question.
    fn holds(&self, id: &str) -> bool {
        match self {
            Self::Ask(request) | Self::Secret(request) => request.tool_call_id == id,
            Self::Permission {
                call,
                remaining_calls,
                ..
            } => call.id == id || remaining_calls.iter().any(|call| call.id == id),
        }
    }
}

/// The `resume` of a `permission.requested`, where questions are kept.
#[derive(Serialize, Deserialize)]
pub(crate) struct KeptRequest {
    pub request: PermissionRequest,
    pub destination: Option<PathBuf>,
    pub steps_left: usize,
}

impl AgentActor {
    /// Ends the question without running anything: the model reads `said` for each call it
    /// held. Ignored, withdrawn and replaced by a message all come here.
    pub(crate) fn end_question(&mut self, said: &str) {
        let held: Vec<String> = match self.pending.take() {
            None => return,
            Some(Question::Ask(request) | Question::Secret(request)) => {
                vec![request.tool_call_id]
            }
            Some(Question::Permission {
                request,
                call,
                remaining_calls,
                ..
            }) => {
                self.cancel_pending_decision(&request);
                std::iter::once(call)
                    .chain(remaining_calls)
                    .map(|call| call.id)
                    .collect()
            }
        };
        for id in held {
            self.push_result(id, said);
        }
    }

    /// A message does not answer a permission or secret request: it ignores it. An `ask` is
    /// left: the text is its answer.
    pub(crate) fn ignore_unless_ask(&mut self) {
        if !matches!(self.pending, Some(Question::Ask(_))) {
            self.end_question(NO_ANSWER);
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

    /// Finds again what a restored conversation waits on: the call `kept` holds, else the
    /// human call of the last assistant message without a result. The history is used rather
    /// than the `agent.yield` event, which lacks the call id, and a dangling `ask` needs its
    /// result whatever the events say. A malformed `request_secret` is not a human call:
    /// [`Self::settle_unanswered_calls`] takes it.
    ///
    /// Returns whether a waiting question was settled with the host's refusal instead: the
    /// transcript then changed, and the caller stores it.
    pub(crate) async fn restore_question(&mut self, kept: Option<KeptRequest>) -> bool {
        self.pending = None;
        let mut waiting = self.calls_without_result();
        if let Some(kept) = kept
            && let Some(at) = waiting
                .iter()
                .position(|call| call.id == kept.request.tool_call_id)
        {
            let remaining_calls = waiting.split_off(at + 1);
            let mut call = waiting.swap_remove(at);
            if call.name == "skill" {
                // Without its content, the answer says that the skill is gone.
                let _ = super::run_loop::snapshot_skill(self, &mut call).await;
            }
            self.pending = Some(Question::Permission {
                request: Box::new(kept.request),
                call,
                remaining_calls,
                destination: kept.destination,
                steps_left: kept.steps_left,
            });
            return false;
        }
        let Some(waiting) = waiting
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
        self.pending = Some(Question::about(crate::agent::response::human_request_from(
            &waiting,
        )));
        false
    }

    /// For a restored transcript: settles, as interrupted, every call of the last assistant
    /// message that has no result and that no question holds; it is never run again. `held` is
    /// the call an expired permission request held: it and those after it never ran, nor did a
    /// call that asks. Any other may have been running. Returns how many were settled.
    pub fn settle_unanswered_calls(&mut self, held: Option<&str>) -> usize {
        let mut unanswered = self.calls_without_result();
        if let Some(question) = &self.pending {
            unanswered.retain(|call| !question.holds(&call.id));
        }
        let count = unanswered.len();
        let mut waiting = false;
        for call in unanswered {
            waiting |= held == Some(call.id.as_str());
            let asks = [ASK_TOOL, REQUEST_SECRET_TOOL].contains(&call.name.as_str());
            let said = if waiting || asks {
                UNFINISHED_WAITING
            } else {
                UNFINISHED
            };
            self.push_result(call.id, said);
        }
        count
    }
}
