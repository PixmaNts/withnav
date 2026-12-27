//! Read-only replay inputs and the inert private preview of a pending workflow modification. The
//! engine validates the limit, snapshots the candidate and the retained inputs, then hands them to
//! the private worker once the read transaction is released; the owner-only host route consumes
//! the report here. Nothing is activated, persisted or executed outside the private copy.

use serde_json::Value;

use super::{Engine, EngineError, diagnostic};
use crate::store::seen::SeenMode;
use crate::store::simulation::{MAX_REPLAY_INPUTS, ReplaySnapshotOutcome};

/// What a selected retained input cannot supply to a replay.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReplayInputUnavailable {
    /// Retention removed the event payload; its identity and content digest remain.
    MissingPayload,
    /// The stored event time is not an RFC 3339 instant a replay clock can use.
    InvalidEventTime,
    /// The stored event fields no longer match the retained content digest.
    ChangedContent,
}

/// Why a replayed run stopped before reaching the end of the proposed definition.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReplayPartialReason {
    /// The run would wait at a schedule step.
    WouldWait,
    Tool,
    Model,
    Persona,
    Transform,
    Unsupported,
}

/// How one replayed event ended.
#[derive(Clone, Debug, PartialEq)]
pub enum ReplayEventOutcome {
    /// The production driver finished the run on the proposed definition.
    Completed,
    /// A deterministic step failed; `code` is a closed stable code when the driver recorded one.
    Failed {
        step_id: Option<String>,
        code: Option<String>,
    },
    /// The run reached an `ask` step: it would ask the owner; no card was created.
    WouldAsk {
        step_id: String,
        options: Vec<String>,
    },
    /// The run stopped before external or unsupported work; earlier effects were kept.
    Partial {
        step_id: String,
        reason: ReplayPartialReason,
    },
}

impl ReplayEventOutcome {
    /// Whether this event stopped before the definition's route finished.
    pub(crate) fn is_partial(&self) -> bool {
        matches!(self, Self::Partial { .. } | Self::WouldAsk { .. })
    }
}

/// One declared output written by a replayed event. `value` is absent when its JSON exceeded the
/// bounded preview size.
#[derive(Clone, Debug, PartialEq)]
pub struct ReplayOutputEffect {
    pub name: String,
    pub value: Option<Value>,
}

/// What a task step did in the private state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReplayTaskEffectKind {
    Created,
    Updated,
}

/// One simulated task write: identity, state and action only, never the task's title or data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplayTaskEffect {
    pub id: String,
    pub action: ReplayTaskEffectKind,
    pub state: String,
}

/// One simulated seen-key check or add: the set, mode and boolean result, never the key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplaySeenEffect {
    pub set: String,
    pub(crate) mode: SeenMode,
    pub result: bool,
}

impl ReplaySeenEffect {
    /// Whether the step added the key rather than only checking it.
    pub fn adds_key(&self) -> bool {
        matches!(self.mode, SeenMode::Add)
    }
}

/// One replayed event and the effects its run would have on the private state.
#[derive(Clone, Debug, PartialEq)]
pub struct ReplayEventReport {
    pub(crate) admission_id: i64,
    pub admission_sequence: i64,
    pub kind: String,
    pub(crate) kind_version: i64,
    /// The sender's event time, exactly as admitted: the clock of this event's replay.
    pub occurred: String,
    pub outcome: ReplayEventOutcome,
    pub outputs: Vec<ReplayOutputEffect>,
    pub tasks: Vec<ReplayTaskEffect>,
    pub seen: Vec<ReplaySeenEffect>,
    /// The effects list or a value was cut by the bounded preview.
    pub truncated: bool,
}

/// An inert preview of the pending modification over its retained inputs.
#[derive(Clone, Debug, PartialEq)]
pub struct ReplayReport {
    pub proposal: String,
    pub workflow_id: String,
    pub base_version: i64,
    pub proposed_version: i64,
    /// When the read snapshot was taken, Unix milliseconds.
    pub snapshot_ms: i64,
    pub events: Vec<ReplayEventReport>,
    /// At least one event stopped on an unsupported step or would ask the owner.
    pub partial: bool,
    /// Some event summary was cut by the bounded preview.
    pub truncated: bool,
    /// More matching retained events existed before the oldest included event.
    pub history_truncated: bool,
}

/// What asking for an offline preview found.
#[derive(Clone, Debug, PartialEq)]
pub enum ReplayOutcome {
    /// The candidate has retained inputs and was replayed over them in admission order.
    Preview(Box<ReplayReport>),
    /// The candidate is a valid pending modification, but no retained input matches it.
    NoHistory {
        proposal: String,
        workflow_id: String,
        base_version: i64,
        proposed_version: i64,
        snapshot_ms: i64,
    },
    /// A retained input cannot be replayed as it was admitted (missing or changed data).
    InputUnavailable {
        admission_id: i64,
        reason: ReplayInputUnavailable,
    },
    /// No open proposal of a version has this id.
    Missing,
    /// It does not modify an active workflow.
    NotModification,
    /// The proposal can no longer be accepted as it is.
    Blocked(Vec<assistant_api::web::Diagnostic>),
    StateTooLarge,
}

impl Engine {
    /// The recent retained inputs a simulation would replay for the open workflow modification
    /// `proposal`, at most `limit` (1 to `MAX_REPLAY_INPUTS`) in ascending
    /// admission order. Read-only; nothing is activated, expired or dispatched.
    pub(crate) fn replay_input_snapshot(
        &self,
        proposal: &str,
        limit: u32,
    ) -> Result<ReplaySnapshotOutcome, EngineError> {
        if !(1..=MAX_REPLAY_INPUTS).contains(&limit) {
            return Err(EngineError::Invalid(vec![diagnostic(
                "limit",
                "between 1 and 50",
            )]));
        }
        // An inert host carries no live port handles: replay validation never probes tool,
        // persona, model or transform capability. Stored canonical definitions already carry
        // their filled decision model, so the parse default is not a capability claim.
        let host = crate::store::definitions::Host {
            personas: self.personas(),
            tools: None,
            agents: None,
            models: None,
            transforms: None,
            decision_model: assistant_core::definitions::DEFAULT_DECISION_MODEL.to_owned(),
        };
        Ok(self
            .store
            .replay_input_snapshot(proposal.to_owned(), limit, host, self.now_ms())?)
    }

    /// Replay the workflow modification `proposal` offers over its recent
    /// retained inputs, privately and sequentially in admission order. The candidate, inputs and
    /// relevant current state are read in one snapshot, released before a private in-memory
    /// store executes them; no live state or external port is touched.
    pub async fn replay_pending_modification(
        &self,
        proposal: &str,
        limit: u32,
    ) -> Result<ReplayOutcome, EngineError> {
        match self.replay_input_snapshot(proposal, limit)? {
            ReplaySnapshotOutcome::Ready(snapshot) => {
                let snapshot = *snapshot;
                if snapshot.inputs.is_empty() {
                    return Ok(ReplayOutcome::NoHistory {
                        proposal: snapshot.proposal,
                        workflow_id: snapshot.workflow_id,
                        base_version: snapshot.base_version,
                        proposed_version: snapshot.proposed_version,
                        snapshot_ms: snapshot.snapshot_ms,
                    });
                }
                let report = crate::workers::simulation::replay(snapshot).await?;
                Ok(ReplayOutcome::Preview(Box::new(report)))
            }
            ReplaySnapshotOutcome::InputUnavailable {
                admission_id,
                reason,
            } => Ok(ReplayOutcome::InputUnavailable {
                admission_id,
                reason: match reason {
                    crate::store::simulation::ReplayInputUnavailable::MissingPayload => {
                        ReplayInputUnavailable::MissingPayload
                    }
                    crate::store::simulation::ReplayInputUnavailable::InvalidEventTime => {
                        ReplayInputUnavailable::InvalidEventTime
                    }
                    crate::store::simulation::ReplayInputUnavailable::ChangedContent => {
                        ReplayInputUnavailable::ChangedContent
                    }
                },
            }),
            ReplaySnapshotOutcome::Missing => Ok(ReplayOutcome::Missing),
            ReplaySnapshotOutcome::NotWorkflow | ReplaySnapshotOutcome::NotModification => {
                Ok(ReplayOutcome::NotModification)
            }
            ReplaySnapshotOutcome::Blocked(why) => Ok(ReplayOutcome::Blocked(why)),
            ReplaySnapshotOutcome::StateTooLarge => Ok(ReplayOutcome::StateTooLarge),
        }
    }
}

#[cfg(test)]
mod tests;
