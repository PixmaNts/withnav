//! Switching the model of a live conversation inside the runtime, the way
//! `/compact` runs: between turns, at once when idle and after the running
//! turn otherwise. The runtime owns the actor, so nothing else touches the
//! conversation while the target is resolved, measured and installed.
//!
//! The session service supplies a [`ModelSwitch`] (resolve an alias, commit
//! the choice to the store), so the bus never imports the service or the
//! store. Nothing is installed unless the store acknowledged the choice.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use serde_json::{Value, json};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;
use ulid::Ulid;

use super::{RuntimeStatus, SelectedVariant};
use crate::agent::actor::AgentActor;
use crate::agent::context::{ContextLimits, ContextTracker};
use crate::bus::event::{
    CommandResult, EventEnvelope, EventKind, ModelChangeReason, ModelChanged, ModelIdentity,
};
use crate::bus::sequencer::{Candidate, Sequencer};
use crate::provider::catalog::ModelResolution;
use crate::provider::config::{ProviderConfig, ReasoningHistory, Variants};
use crate::provider::openai::Producer;
use std::sync::Arc as StdArc;

/// Why a switch refused while the agent waits for a human.
pub const PENDING_MODEL_ERROR: &str = "the agent is waiting for an answer or a decision: reply to its question or \
     decide on its permission request first, then switch model";

/// A boxed future, for the callbacks the service supplies.
pub type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;

/// What it takes to move the conversation to another alias.
#[derive(Debug, Clone)]
pub struct ModelTarget {
    pub warning: Option<String>,
    pub provenance: Option<crate::session::store::SelectionProvenance>,
    pub source: String,
    pub variant_source: String,
    pub agent: Option<Arc<crate::agent::definitions::AgentDefinition>>,
    pub override_value: Option<(Option<String>, crate::session::VariantChoice)>,
    pub alias: String,
    pub provider: ProviderConfig,
    pub api_key: String,
    /// The model name sent on the wire.
    pub model: String,
    pub reasoning_history: ReasoningHistory,
    /// Whether the target accepts images, as its resolution says; `None`: unknown.
    pub images: Option<bool>,
    pub max_tokens: Option<u64>,
    pub max_message_tokens: Option<u64>,
    /// The target's own default variant.
    pub variant: SelectedVariant,
    /// The saved resolution the conversation keeps from now on.
    pub resolution: ModelResolution,
    /// The limits of the target, without the rules and skills sources.
    pub limits: ContextLimits,
    pub previous: ModelIdentity,
    pub new: ModelIdentity,
    /// Whether the target is the same provider, model, API and endpoint as
    /// the one in use.
    pub same_identity: bool,
    /// What the target offers as variants, and whether that is known.
    pub offer: Variants,
    pub offer_known: bool,
}

impl ModelTarget {
    /// The model the target sends to, as the owner of opaque reasoning it may
    /// receive: the provider config and wire model name the actor adopts on
    /// install.
    pub fn producer(&self) -> Producer {
        Producer::chat_completions(&self.provider.base_url, &self.model)
    }
}

/// The settings `models.json` gives now for the model a conversation already runs on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelSettings {
    /// Whether the model accepts images; `None`: unknown.
    pub images: Option<bool>,
    pub max_tokens: Option<u64>,
    pub max_message_tokens: Option<u64>,
    pub budget: crate::agent::context::Budget,
    /// Where the window came from.
    pub window_source: String,
}

/// Rereads [`ModelSettings`]; `None` when they are those the conversation has, or cannot be
/// read, or belong to another model. The error says why the model cannot be used with them.
pub type RereadSettings =
    dyn Fn() -> BoxFuture<Result<Option<ModelSettings>, crate::error::ServerError>> + Send + Sync;

/// The store write of a switch: the target, the reasoning floor and the
/// sequenced `model.changed`.
pub type CommitFn = dyn Fn(
        ModelTarget,
        usize,
        Option<StagedCheckpoint>,
        Arc<Vec<EventEnvelope>>,
        Install,
        CancellationToken,
    ) -> BoxFuture<Result<(), String>>
    + Send
    + Sync;

/// What the runtime installs for the new selection (the variant it applies and
/// the context gauge). The service runs it, once the store write is durable,
/// in the same step in which it installs its own view of the selection, so
/// readers never see one without the other. It must not block.
pub type Install = Box<dyn FnOnce() + Send>;

#[derive(Debug, Clone)]
pub struct StagedCheckpoint {
    pub transcript: Vec<crate::provider::openai::ChatMessage>,
    pub checkpoint: crate::agent::compaction::Compaction,
}

/// The service's side of a switch.
pub struct ModelSwitch {
    /// The alias the conversation talks to now.
    pub current_alias: Box<dyn Fn() -> String + Send + Sync>,
    /// Resolves an alias like a new session does: its window, its offer, its
    /// default variant. The refusal text says why it cannot be used.
    pub resolve:
        Box<dyn Fn(SelectionRequest) -> BoxFuture<Result<ModelTarget, String>> + Send + Sync>,
    /// What the settings of the model in use say now, already saved with the conversation.
    /// `None` for a subagent: it works inside its parent's turn, on the settings that turn has.
    pub settings: Option<Box<RereadSettings>>,
    /// The revision the next selection will carry.
    pub next_revision: Box<dyn Fn() -> u64 + Send + Sync>,
    /// Stores the choice, the reasoning floor and the sequenced `model.changed`
    /// envelope in ONE transaction and returns once it is durable. The
    /// service's own view of the model changes with it.
    pub commit: Box<CommitFn>,
}

/// The shared form of [`ModelSwitch`].
pub type ModelSwitcher = Arc<ModelSwitch>;

#[cfg(any(test, feature = "test-support"))]
type SwitchObserver = Box<dyn FnOnce(&AgentActor) + Send>;
#[cfg(any(test, feature = "test-support"))]
static SWITCH_OBSERVERS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<Ulid, SwitchObserver>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

/// Debug-only, one-shot observation of the actual actor after a successful
/// switch, before its completion is returned (not the service projection).
#[cfg(any(test, feature = "test-support"))]
pub fn observe_selection_install(
    operation: Ulid,
    observer: impl FnOnce(&AgentActor) + Send + 'static,
) {
    SWITCH_OBSERVERS
        .lock()
        .unwrap()
        .insert(operation, Box::new(observer));
}

pub(super) struct SwitcherCell(pub(super) ModelSwitcher);

impl std::fmt::Debug for SwitcherCell {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ModelSwitch")
    }
}

/// What a finished switch (or a no-op) did; `data` is the `data` of the
/// command result before `applies` is added.
#[derive(Debug, Clone, PartialEq)]
pub struct Switched {
    data: Value,
}

impl Switched {
    pub fn wire(&self, applies: &str) -> Value {
        let mut data = self.data.clone();
        data["applies"] = json!(applies);
        data
    }
}

/// The runtime's answer to a switch request. The runtime has already
/// published the request's `command.result` when it answers.
#[derive(Debug, Clone, PartialEq)]
pub enum ModelReply {
    Done(Switched),
    /// A turn is running: it runs when that turn ends.
    Deferred,
    Refused(String),
}

/// One request on the control channel.
#[derive(Debug)]
pub struct ModelRequest {
    pub alias: String,
    pub selection: SelectionRequest,
    pub operation_id: Ulid,
    pub reply: oneshot::Sender<ModelReply>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SelectionRequest {
    pub alias: String,
    pub target_agent: Option<String>,
    pub requesting_agent: String,
    pub command: String,
    pub variant: Option<crate::session::VariantChoice>,
}

/// Gives `actor` the current settings of its model, at the start of a turn. A conversation used to
/// keep those it opened with: a model ticked for images in Bosco's Administration still got the
/// mention « cannot see images » in place of the picture (2026-12-23). A smaller window is only
/// installed here; the turn then compacts or refuses as for any request over its budget.
pub(super) async fn refresh_settings(
    actor: &mut AgentActor,
    status: &RuntimeStatus,
    sequencer: &Sequencer,
) -> Result<(), crate::error::ServerError> {
    let switcher = status.controls.switcher();
    let Some(reread) = switcher.as_ref().and_then(|s| s.settings.as_ref()) else {
        return Ok(());
    };
    let Some(settings) = reread().await? else {
        return Ok(());
    };
    actor.images = settings.images;
    actor.max_tokens = settings.max_tokens;
    actor.compaction_max_message_tokens = settings.max_message_tokens;
    if let Some(snapshot) = status.set_context_budget(settings.budget, settings.window_source)
        && let Ok(payload) = serde_json::to_value(&snapshot)
    {
        let _ = sequencer.publish(Candidate::new(EventKind::ContextUpdated, payload));
    }
    Ok(())
}

fn identity_json(identity: &ModelIdentity) -> Value {
    json!(identity)
}

/// Moves `actor` to the model `alias`. Nothing about the selection changes
/// unless the target fits and the store acknowledged the choice.
///
/// A conversation that is larger than the target's input budget is compacted
/// first, by the model it is on now (the target may be too small to read it),
/// aiming at the target's budget and writing the checkpoint under the target's
/// terms.
///
/// The checkpoint and destination selection commit together. Store failure or
/// cancellation before commit leaves the actor and original checkpoint untouched.
pub(crate) async fn run(
    actor: &mut AgentActor,
    status: &StdArc<RuntimeStatus>,
    sequencer: &Sequencer,
    cancel: &CancellationToken,
    request: &SelectionRequest,
    operation_id: Ulid,
) -> Result<Switched, String> {
    let alias = &request.alias;
    if cancel.is_cancelled() {
        return Err(super::compact::CANCELLED.to_string());
    }
    if actor.has_pending() || status.progress_parked() {
        return Err(PENDING_MODEL_ERROR.to_string());
    }
    let switcher = status
        .controls
        .switcher()
        .ok_or_else(|| "this session cannot switch model".to_string())?;
    // From here until the choice is installed or given up, no agent, variant
    // or compaction request lands.
    let _switching = status.selection.begin_switch().await;
    if !request.requesting_agent.is_empty()
        && status.selection.current().id.as_str() != request.requesting_agent
    {
        return Err("the requesting agent changed before the selection could apply".into());
    }
    let target = (switcher.resolve)(request.clone()).await?;
    if target.previous == target.new
        || (request.command == "model"
            && target.previous.model == target.new.model
            && target.previous.agent == target.new.agent
            && target.previous.variant == target.new.variant)
    {
        return Ok(Switched {
            data: json!({"changed": false, "agent": target.previous.agent, "model": target.previous.model, "variant": target.previous.variant, "selection": target.previous}),
        });
    }
    // Reasoning is only replayed to the identity that produced it: against
    // another one (or a model that omits it) the whole history so far is
    // projected without it. The check measures exactly that projection.
    let from_message = actor.transcript.len();
    let floor = if !target.same_identity || target.reasoning_history == ReasoningHistory::Omit {
        from_message
    } else {
        actor.reasoning_floor
    };
    let budget = target.limits.budget.input_budget;
    // The model the projection is measured for: the target's, which the
    // actor adopts on install (same provider config and wire model name), never
    // the still-current actor's, whose opaque reasoning the target must not see.
    let destination = target.producer();
    let old_role = actor.role.clone();
    let old_compaction = actor.compaction.clone();
    // Measure destination policy without installing it on the live actor.
    let destination_role = target.agent.clone().or_else(|| old_role.clone());
    let breakdown = destination_breakdown(
        actor,
        destination_role.as_ref(),
        floor,
        (&destination, target.images),
        old_compaction.as_ref(),
    );
    let mut compacted = None;
    let mut staged = None;
    if breakdown.total() > budget {
        let summarized = compact_for_target(
            actor,
            status,
            cancel,
            &target,
            floor,
            budget,
            destination_role.as_ref(),
        )
        .await?;
        if destination_breakdown(
            actor,
            destination_role.as_ref(),
            floor,
            (&destination, target.images),
            Some(&summarized.compaction),
        )
        .total()
            > budget
        {
            return Err(format!(
                "the conversation still does not fit {alias}'s window after a compaction: \
                 choose a model with a larger context window, or start a new conversation"
            ));
        }
        compacted = Some(summarized.done);
        staged = Some(StagedCheckpoint {
            transcript: actor.transcript.clone(),
            checkpoint: summarized.compaction,
        });
    }
    // A session that is stopping commits nothing: the stop wins.
    if cancel.is_cancelled() {
        return Err(super::compact::CANCELLED.to_string());
    }
    let window = target.resolution.bounds.context_window;
    let mut changed = serde_json::to_value(ModelChanged {
        operation_id: Some(operation_id),
        revision: (switcher.next_revision)(),
        reason: match request.command.as_str() {
            "agent" => ModelChangeReason::Agent,
            "variant" => ModelChangeReason::Variant,
            _ => ModelChangeReason::Switch,
        },
        previous: Some(target.previous.clone()),
        new: target.new.clone(),
        variant: target.variant.as_ref().map(|(name, _)| name.clone()),
        window,
        input_budget: budget,
        from_message: from_message as u64,
    })
    .unwrap_or(Value::Null);
    if let Some(warning) = &target.warning {
        changed["warning"] = json!(warning);
    }
    // The new gauge is built before the write, against the destination
    // projection, and installed with the selection.
    let limits = target
        .limits
        .clone()
        .with_sources(&actor.rules, &actor.skills);
    let tracker = ContextTracker::new(
        limits,
        destination_breakdown(
            actor,
            destination_role.as_ref(),
            floor,
            (&destination, target.images),
            staged
                .as_ref()
                .map(|s| &s.checkpoint)
                .or(old_compaction.as_ref()),
        ),
    );
    let snapshot = tracker.snapshot().clone();
    // The destination's offer is installed with the selection: after the commit, before the
    // switch's events are published, so a reader of them sees the new tools and a switch that
    // fails to commit leaves the previous offer in place.
    let offer = RuntimeStatus::offer_for(actor, destination_role.as_deref());
    let install: Install = {
        let (status, variant, role) =
            (status.clone(), target.variant.clone(), target.agent.clone());
        Box::new(move || {
            status.replace_variant(variant);
            status.replace_context(tracker);
            status.install_offer(offer);
            if let Some(role) = role {
                status.selection.install_selected(role);
            }
        })
    };
    // The selection (row, resolution, variant, floor) and its event are
    // written in one transaction; the event reaches the stream only once it
    // is durable, and nothing below runs when it is not.
    let commit = {
        let (switcher, target, checkpoint, token) = (
            switcher.clone(),
            target.clone(),
            staged.clone(),
            cancel.clone(),
        );
        Box::new(move |envelopes: Arc<Vec<EventEnvelope>>| {
            (switcher.commit)(target, floor, checkpoint, envelopes, install, token)
        })
    };
    let mut candidates = Vec::new();
    if let Some(done) = &compacted {
        candidates.push(Candidate::new(EventKind::ContextCompacted, json!({"reason":"switch", "generation":done.generation, "through_message":done.through_message, "pruned":done.pruned, "estimate_before":done.estimate_before, "estimate_after":done.estimate_after})));
    }
    candidates.push(Candidate::new(EventKind::ModelChanged, changed));
    if request.command == "agent" {
        candidates.push(Candidate::new(EventKind::SessionAgentChanged, json!({"agent": destination_role.as_ref().map(|r| r.id.as_str()), "previous": old_role.as_ref().map(|r| r.id.as_str())})));
    }
    if let Err(e) = sequencer.commit_batch_acked(candidates, commit).await {
        return Err(format!("the model switch could not be saved: {e}"));
    }
    status.controls.before_switch_swap().await;

    actor.reasoning_floor = floor;
    actor.role = destination_role;
    if let Some(staged) = staged {
        actor.compaction = Some(staged.checkpoint);
    }
    actor.provider = target.provider.clone();
    actor.api_key = target.api_key.clone();
    actor.model = target.model.clone();
    actor.reasoning_history = target.reasoning_history;
    actor.images = target.images;
    actor.max_tokens = target.max_tokens;
    actor.compaction_max_message_tokens = target.max_message_tokens;
    actor.variant = target.variant.clone().map(|(_, variant)| variant);
    #[cfg(any(test, feature = "test-support"))]
    {
        let observer = SWITCH_OBSERVERS.lock().unwrap().remove(&operation_id);
        if let Some(observer) = observer {
            observer(actor);
        }
    }
    let variant_name = target.variant.as_ref().map(|(name, _)| name.clone());

    if let Ok(payload) = serde_json::to_value(&snapshot) {
        let _ = sequencer.publish(Candidate::new(EventKind::ContextUpdated, payload));
    }
    Ok(Switched {
        data: json!({
            "warning": target.warning,
            "model": target.new.model,
            "agent": target.new.agent,
            "previous_agent": target.previous.agent,
            "selection": target.new,
            "changed": true,
            "previous": if request.command == "agent" { json!(target.previous.agent) } else { identity_json(&target.previous) },
            "new": identity_json(&target.new),
            "variant": variant_name,
            "offered": target.offer.keys().collect::<Vec<_>>(),
            "window": window,
            "input_budget": budget,
            "from_message": from_message,
            "compacted": compacted.map(|done| json!({
                "generation": done.generation,
                "estimate_before": done.estimate_before,
                "estimate_after": done.estimate_after,
            })),
        }),
    })
}

/// Compacts the conversation with the model it is on now, so that it fits
/// `budget`, the input budget of the model it is about to move to. The
/// estimate is the destination's: its reasoning policy applies (`floor`).
///
/// When the model it is on cannot answer (a revoked key, an outage, a rate
/// limit: often the very reason for switching), the destination writes the
/// summary instead, so the Captain is not stuck on a broken model. Only a
/// provider failure falls back: a plan that cannot fit would not fit either way,
/// and a stop is a stop. The destination reads the part to summarize through its
/// own window, so that is the budget the request must fit on that retry.
async fn compact_for_target(
    actor: &AgentActor,
    status: &StdArc<RuntimeStatus>,
    cancel: &CancellationToken,
    target: &ModelTarget,
    floor: usize,
    budget: u64,
    role: Option<&Arc<crate::agent::definitions::AgentDefinition>>,
) -> Result<super::compact::Summarized, String> {
    use super::compact::{Failure, Goal, Writer, summarize_with_components, summarize_written_by};
    use crate::agent::compaction::{Aim, CompactionError};

    let alias = target.alias.as_str();
    let source_budget = status
        .context_snapshot()
        .map(|snapshot| snapshot.input_budget)
        .ok_or_else(|| "this session has no context budget".to_string())?;
    // The transcript as the destination reads it.
    let seen_by_target = actor.planning_transcript_for(floor, &target.producer(), target.images);
    let goal = Goal {
        focus: None,
        aim: Aim::Fit,
        destination_budget: budget,
        source_budget,
    };
    let refused = |why: String| {
        format!(
            "the conversation does not fit {alias}'s window and cannot be compacted to fit it: \
             {why}"
        )
    };
    let message = destination_message(actor, role);
    let tools = actor.effective_tool_schemas_for_role(role.map(Arc::as_ref));
    let session_goal = actor.goal_message();
    let components = || crate::agent::compaction::Components {
        contract: &actor.host.contract,
        system_prompt: message.as_deref(),
        rules: actor.rules.message(),
        skills: actor.effective_skills_catalog_for_role(role.map(Arc::as_ref)),
        tools: &tools,
        goal: session_goal.as_deref(),
    };
    let mut written =
        summarize_with_components(actor, status, cancel, &seen_by_target, goal, components()).await;
    if let Err(Failure::Compaction(CompactionError::Provider(why))) = &written {
        tracing::warn!(%why, alias, "the current model cannot write the switch summary; the destination does");
        let variant = target.variant.as_ref().map(|(_, variant)| variant);
        let writer = Writer {
            provider: &target.provider,
            api_key: target.api_key.clone(),
            model: &target.model,
            variant,
            max_tokens: target.max_tokens,
        };
        let destination_goal = Goal {
            source_budget: budget,
            ..goal
        };
        written = summarize_written_by(
            actor,
            writer,
            cancel,
            &seen_by_target,
            destination_goal,
            components(),
        )
        .await;
    }
    written.map_err(|e| match e {
        Failure::Compaction(CompactionError::Cancelled) => super::compact::CANCELLED.to_string(),
        Failure::Compaction(
            e @ (CompactionError::Capacity { .. }
            | CompactionError::NothingToCompact
            | CompactionError::SummaryInputTooLarge { .. }
            | CompactionError::SummaryChunkTooLarge { .. }),
        ) => refused(e.to_string()),
        other => format!("the compaction before the switch failed: {other}"),
    })
}

fn destination_breakdown(
    actor: &AgentActor,
    role: Option<&Arc<crate::agent::definitions::AgentDefinition>>,
    floor: usize,
    (destination, images): (&Producer, Option<bool>),
    compaction: Option<&crate::agent::compaction::Compaction>,
) -> crate::agent::context::Breakdown {
    let message = destination_message(actor, role);
    let transcript = actor.project_transcript(floor, destination);
    let history = crate::agent::compaction::effective_history(&transcript, compaction);
    let goal = actor.goal_message();
    let tools = actor.effective_tool_schemas_for_role(role.map(Arc::as_ref));
    crate::agent::compaction::Components {
        contract: &actor.host.contract,
        system_prompt: message.as_deref(),
        rules: actor.rules.message(),
        skills: actor.effective_skills_catalog_for_role(role.map(Arc::as_ref)),
        tools: &tools,
        goal: goal.as_deref(),
    }
    .estimate(&actor.request_history_for(history, images))
}

fn destination_message(
    actor: &AgentActor,
    role: Option<&Arc<crate::agent::definitions::AgentDefinition>>,
) -> Option<String> {
    let message = crate::agent::actor::compose_role_message(
        role.map(|r| r.prompt.as_str()),
        actor.system_prompt.as_deref(),
    );
    let roots: Vec<_> = actor
        .scratch_roots
        .iter()
        .filter(|root| root.is_dir())
        .map(|root| root.display().to_string())
        .collect();
    if roots.is_empty() {
        message
    } else {
        Some(format!(
            "{}\nTemporary scratch roots (private first, recommended): {}",
            message.as_deref().unwrap_or(""),
            roots.join(", ")
        ))
    }
}

fn result(
    operation_id: Ulid,
    outcome: &Result<Switched, String>,
    applies: &str,
    command: &str,
) -> Candidate {
    let result = match outcome {
        Ok(done) => CommandResult {
            operation_id,
            name: command.to_string(),
            ok: true,
            data: Some(CommandResult::bound_data(done.wire(applies))),
            error: None,
        },
        Err(why) => CommandResult {
            operation_id,
            name: command.to_string(),
            ok: false,
            data: None,
            error: Some(why.clone()),
        },
    };
    Candidate::new(
        EventKind::CommandResult,
        serde_json::to_value(result).unwrap_or(Value::Null),
    )
}

/// Publishes the `command.result` of a request that ran between turns, then
/// answers the caller. A result that cannot be published (the session closed)
/// leaves the request unanswered, which the caller reports as stopping.
pub(super) async fn answer(
    status: &RuntimeStatus,
    sequencer: &Sequencer,
    request: ModelRequest,
    outcome: Result<Switched, String>,
) {
    status.controls.before_result().await;
    if sequencer
        .publish_acked(result(
            request.operation_id,
            &outcome,
            "now",
            &request.selection.command,
        ))
        .await
        .is_err()
    {
        return;
    }
    let _ = request.reply.send(match outcome {
        Ok(done) => ModelReply::Done(done),
        Err(why) => ModelReply::Refused(why),
    });
}

/// Accepts a request that arrived while a turn runs: the acceptance is
/// published, acknowledged, before the caller is told.
pub(super) async fn accept_deferred(sequencer: &Sequencer, request: ModelRequest) -> bool {
    let payload = serde_json::to_value(CommandResult {
        operation_id: request.operation_id,
        name: request.selection.command.clone(),
        ok: true,
        data: Some(CommandResult::bound_data(
            json!({ "accepted": true, "applies": "after_turn", "agent": request.selection.requesting_agent, "model": request.alias }),
        )),
        error: None,
    })
    .unwrap_or(Value::Null);
    if sequencer
        .publish_acked(Candidate::new(EventKind::CommandResult, payload))
        .await
        .is_err()
    {
        return false;
    }
    let _ = request.reply.send(ModelReply::Deferred);
    true
}

/// Tells the stream how a request that waited for the turn ended.
pub(super) fn report(sequencer: &Sequencer, operation_id: Ulid, outcome: Result<Switched, String>) {
    let _ = sequencer.publish(result(operation_id, &outcome, "after_turn", "model"));
}
