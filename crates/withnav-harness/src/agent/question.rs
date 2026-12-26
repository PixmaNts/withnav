//! What a conversation waits on: a text or a choice, a secret, or a permission for one held call.
//! The actor keeps it ([`AgentActor::pending`]); here are its end without the call running, and
//! how it is found again in the history of a restored conversation. Where questions are kept, a
//! permission request is found again too, from what its `permission.requested` said.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use ulid::Ulid;

use super::actor::AgentActor;
use super::permissions::PermissionRequest;
use super::response::HumanRequest;
use crate::bus::event::PermissionRequested;
use crate::provider::ToolCall;
use crate::provider::openai::ChatMessage;

/// What the model reads for a call that was waiting or running when the process ended: whether
/// it ran is unknown.
pub(crate) const UNFINISHED: &str =
    "interrupted: the session ended before this call finished; it may not have run";

/// What the model reads for a question the owner ignored.
pub(crate) const NO_ANSWER: &str = "no answer: this is neither a yes nor a no, and nothing was \
                                    done. Ask again if you still need it.";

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

    /// What `permission.requested` must also say for the request to be asked again after a
    /// restart; the history holds the calls.
    pub(crate) fn resume_note(&self) -> Option<Value> {
        let Self::Permission {
            request,
            destination,
            steps_left,
            ..
        } = self
        else {
            return None;
        };
        serde_json::to_value(ResumeNote {
            destination: destination.clone(),
            steps_left: *steps_left,
            skill_rule: request.skill_rule,
            decision_id: request.decision_id,
        })
        .ok()
    }
}

#[derive(Serialize, Deserialize)]
struct ResumeNote {
    destination: Option<PathBuf>,
    steps_left: usize,
    skill_rule: bool,
    decision_id: Option<i64>,
}

/// A permission request nothing resolved, read from its stored `permission.requested`.
pub(crate) struct StoredRequest {
    request: PermissionRequest,
    destination: Option<PathBuf>,
    steps_left: usize,
    /// The turn an answer names.
    pub turn_id: Ulid,
}

impl StoredRequest {
    pub(crate) fn read(payload: &Value) -> Option<Self> {
        let note: ResumeNote = serde_json::from_value(payload["resume"].clone()).ok()?;
        let asked: PermissionRequested = serde_json::from_value(payload.clone()).ok()?;
        let held = ToolCall {
            id: asked.tool_call_id,
            name: asked.tool,
            args: Value::Null,
            args_valid: true,
        };
        let mut request = PermissionRequest::new(&held, asked.scope, &asked.agent);
        request.id = asked.request_id;
        request.arguments = asked.arguments;
        request.reason = asked.reason;
        request.always_label = asked.always_label;
        request.requires_captain = payload["requires_captain"] == true;
        request.call_digest = payload["call_digest"].as_str()?.to_owned();
        request.skill_rule = note.skill_rule;
        request.decision_id = note.decision_id;
        Some(Self {
            request,
            destination: note.destination,
            steps_left: note.steps_left,
            turn_id: payload["turn_id"].as_str()?.parse().ok()?,
        })
    }
}

impl AgentActor {
    /// Settles every call a pending permission holds as not run. For a stop; another question is
    /// left as it is.
    pub fn interrupt_pending_permission(&mut self) {
        self.end_skill_turn();
        if matches!(self.pending, Some(Question::Permission { .. })) {
            self.close_unrun(crate::agent::run_loop::NOT_RUN);
        }
    }

    /// The owner ignores a permission or secret request. An `ask` is left: a text answers it.
    pub(crate) fn ignore_question(&mut self) {
        self.close_unrun(NO_ANSWER);
    }

    /// Ends a permission or secret request without running anything: the model reads `said` for
    /// each call it held.
    pub(super) fn close_unrun(&mut self, said: &str) {
        let held: Vec<String> = match self.pending.take() {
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
            Some(Question::Secret { tool_call_id }) => vec![tool_call_id],
            other => {
                self.pending = other;
                return;
            }
        };
        for id in held {
            self.push_result(id, said);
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

    /// Finds again what a restored conversation waits on: the call `stored` holds, else the
    /// human call of the last assistant message without a result. The history is used rather
    /// than the `agent.yield` event, which lacks the call id, and a dangling `ask` needs its
    /// result whatever the events say. A malformed `request_secret` is not a human call:
    /// [`Self::settle_unanswered_calls`] takes it.
    ///
    /// Returns whether a waiting question was settled with the host's refusal instead: the
    /// transcript then changed, and the caller stores it.
    pub(crate) async fn restore_question(&mut self, stored: Option<StoredRequest>) -> bool {
        self.pending = None;
        let mut waiting = self.calls_without_result();
        if let Some(stored) = stored
            && let Some(at) = waiting
                .iter()
                .position(|call| call.id == stored.request.tool_call_id)
        {
            let remaining_calls = waiting.split_off(at + 1);
            let call = waiting.swap_remove(at);
            self.reopen(call, remaining_calls, stored).await;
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
        self.pending = Some(Question::about(
            &crate::agent::response::human_request_from(&waiting),
        ));
        false
    }

    /// Holds `call` again, with what this process must rebuild to answer the request: a skill's
    /// content, and the rules an "Always" would save, offered only if they are the ones shown.
    async fn reopen(
        &mut self,
        mut call: ToolCall,
        remaining_calls: Vec<ToolCall>,
        stored: StoredRequest,
    ) {
        let StoredRequest {
            mut request,
            destination,
            steps_left,
            ..
        } = stored;
        if call.name == "skill" {
            // Without its content, the answer says that the skill is gone.
            let _ = super::run_loop::snapshot_skill(self, &mut call).await;
        }
        if call.name == "skill" && !request.skill_rule {
            request.reusable_approval = self.permission_store.is_some();
        } else if request.always_label.is_some() {
            let always = super::authorize::proposals(self, &call, destination.as_deref()).await;
            if super::authorize::always_label(&always) == request.always_label {
                request.reusable_approval = !always.is_empty();
                request.always = always;
            }
        }
        self.pending = Some(Question::Permission {
            request: Box::new(request),
            call,
            remaining_calls,
            destination,
            steps_left,
        });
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
