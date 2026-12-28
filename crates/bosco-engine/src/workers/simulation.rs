//! Offline sequential replay of a pending workflow modification over its retained inputs.
//!
//! Each event runs through the production driver and checkpoint operations on a private
//! in-memory store seeded from one read snapshot. The driver's only host ports are absent: a step
//! that would call a tool, model, persona or transform is stopped before it, and an `ask` step is
//! recorded as "would ask" before any question is created. The private workflow is reset between
//! events so a simulated failure never invalidates it or creates an incident for later events.

use bosco_api::web::{
    ProposalPreview, ProposalPreviewEvent, ProposalPreviewOutcome, ProposalPreviewOutput,
    ProposalPreviewPartialReason, ProposalPreviewSeenEffect, ProposalPreviewSeenMode,
    ProposalPreviewTaskAction, ProposalPreviewTaskEffect,
};
use bosco_core::time::instant;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Instant, SystemTime};

use bosco_core::definitions::blocks;
use bosco_core::time::zone::OwnerZone;
use serde_json::Value;

use crate::engine::EngineError;
use crate::ports::clock::{Clock, Wait};
use crate::store::Store;
use crate::store::claim::Limits;
use crate::store::simulation::{
    ReplayInput, ReplayInputSnapshot, ReplayRunSnapshot, replay_event_ms,
};
use crate::store::workflow_views::is_stable_code;
use crate::workers::drive::{self, ReplayDriven};

/// The claim owner of a replay run; private to the in-memory store.
const OWNER: &str = "replay-driver";
/// The most outputs, tasks and seen effects listed for one replayed event.
const MAX_EFFECTS_PER_EVENT: usize = 32;
/// The largest serialized output value shown for one event output.
const MAX_OUTPUT_VALUE_BYTES: usize = 512;
/// The most ask options listed in a would-ask outcome; the validator bounds questions to four.
const MAX_ASK_OPTIONS: usize = 8;

/// What the replay blocks before the production driver executes it.
#[derive(Clone, Debug, PartialEq, Eq)]
enum BlockedStep {
    Ask(Vec<String>),
    Choose,
    Partial(ProposalPreviewPartialReason),
}

/// A private run's fixed clock: wall time is the event's own time; monotonic time only bounds
/// the run's allowance and never leaves the current process.
struct ReplayClock {
    now: SystemTime,
}

impl ReplayClock {
    fn at(occurred: &str) -> Result<Self, EngineError> {
        let millis = replay_event_ms(occurred)
            .ok_or_else(|| EngineError::Store("an event time is outside replay".into()))?;
        let now = instant::to_system_time(millis)
            .ok_or_else(|| EngineError::Store("an event time is out of range".into()))?;
        Ok(Self { now })
    }
}

impl Clock for ReplayClock {
    fn now(&self) -> SystemTime {
        self.now
    }

    fn wait_until(&self, _deadline: SystemTime) -> Wait<'_> {
        Box::pin(std::future::ready(()))
    }

    fn monotonic_now(&self) -> Instant {
        Instant::now()
    }

    fn wait_until_monotonic(&self, _deadline: Instant) -> Wait<'_> {
        Box::pin(std::future::ready(()))
    }
}

/// A sequential replay claims at most one run at a time and claims every source's run.
struct ReplayWork;

impl Limits for ReplayWork {
    fn parallel_limit(&self, _: &str) -> Option<u32> {
        Some(1)
    }

    fn claims_source(&self, _: Option<&str>) -> bool {
        true
    }
}

fn run_error(error: crate::run::RunError) -> EngineError {
    EngineError::Store(format!("run: {error:?}"))
}

fn allowance_ms(definition: &Value) -> Result<i64, EngineError> {
    definition["limits"]["allowance_s"]
        .as_i64()
        .and_then(|seconds| seconds.checked_mul(1_000))
        .filter(|millis| *millis > 0)
        .ok_or_else(|| EngineError::Store("the replay definition has no allowance".into()))
}

/// Every step the replay must not execute, bound in the candidate definition. The map is built
/// once and consulted by the production driver's before-step hook.
fn blocked_steps(definition: &Value) -> BTreeMap<String, BlockedStep> {
    let mut blocked = BTreeMap::new();
    for step in blocks::all(&definition["steps"]) {
        let Some(id) = step.get("id").and_then(Value::as_str) else {
            continue;
        };
        let entry = if let Some(ask) = step.get("ask") {
            let options = ask["options"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .take(MAX_ASK_OPTIONS)
                .map(str::to_owned)
                .collect();
            // A list is only known once computed: the driver stops there only if it has items.
            if ask.get("choose").is_some() {
                BlockedStep::Choose
            } else {
                BlockedStep::Ask(options)
            }
        } else if step.get("tool").is_some() {
            BlockedStep::Partial(ProposalPreviewPartialReason::Tool)
        } else if step.get("agent").is_some() {
            BlockedStep::Partial(ProposalPreviewPartialReason::Persona)
        } else if step.get("decide").is_some() {
            BlockedStep::Partial(ProposalPreviewPartialReason::Model)
        } else if step.get("transform").is_some() {
            BlockedStep::Partial(ProposalPreviewPartialReason::Transform)
        } else if step.get("schedule").is_some() {
            BlockedStep::Partial(ProposalPreviewPartialReason::WouldWait)
        } else if is_deterministic(step) {
            continue;
        } else {
            BlockedStep::Partial(ProposalPreviewPartialReason::Unsupported)
        };
        blocked.insert(id.to_owned(), entry);
    }
    blocked
}

/// The step kinds the production driver executes without leaving the private store.
fn is_deterministic(step: &Value) -> bool {
    ["output", "if", "task", "find_tasks", "seen", "loop"]
        .iter()
        .any(|kind| step.get(*kind).is_some())
}

/// The private run's replay report and effects.
pub(crate) async fn replay(
    snapshot: ReplayInputSnapshot,
    owner_zone: OwnerZone,
) -> Result<ProposalPreview, EngineError> {
    let allowance_ms = allowance_ms(&snapshot.definition)?;
    let blocked = Arc::new(blocked_steps(&snapshot.definition));
    let history_truncated = snapshot.truncated;
    let store = Store::replay_private_store(&snapshot)?;
    let mut events = Vec::with_capacity(snapshot.inputs.len());
    let mut partial = false;
    let mut truncated = false;
    for input in &snapshot.inputs {
        let clock = Arc::new(ReplayClock::at(&input.occurred)?);
        let run_id = store
            .enqueue_replay_run(
                input.admission_id,
                input.admission_sequence,
                snapshot.workflow_id.clone(),
                snapshot.proposed_version,
                allowance_ms,
            )
            .await?;
        let claimed = store
            .claim_next(
                OWNER.into(),
                drive::LEASE_MS,
                clock.clone(),
                Arc::new(ReplayWork),
            )
            .await
            .map_err(run_error)?
            .ok_or_else(|| EngineError::Store("a replay run was not claimable".into()))?;
        let hook = Arc::clone(&blocked);
        let before_step = move |_run_id: &str, node_id: &str| {
            matches!(hook.get(node_id), None | Some(BlockedStep::Choose))
        };
        let driven = drive::replay_drive(
            &store,
            claimed,
            clock.clone(),
            owner_zone.clone(),
            &before_step,
        )
        .await?;
        let run = store
            .replay_run_snapshot(run_id.clone())?
            .ok_or_else(|| EngineError::Store("a replay run could not be read back".into()))?;
        let event_ms = crate::run::clock_ms(clock.as_ref()).unwrap_or(snapshot.snapshot_ms);
        let outcome = match driven {
            ReplayDriven::Finished => {
                if run.state == "succeeded" {
                    ProposalPreviewOutcome::Completed
                } else {
                    let (step_id, code) = failed_detail(&run);
                    ProposalPreviewOutcome::Failed {
                        step: step_id,
                        code,
                    }
                }
            }
            ReplayDriven::Stopped => {
                let step_id = run.next_node.clone().unwrap_or_default();
                match blocked.get(&step_id) {
                    Some(BlockedStep::Ask(options)) => ProposalPreviewOutcome::WouldAsk {
                        step: step_id,
                        options: options.clone(),
                    },
                    Some(BlockedStep::Choose) => ProposalPreviewOutcome::WouldAsk {
                        step: step_id,
                        options: vec!["un élément de la liste".into(), "aucun".into()],
                    },
                    Some(BlockedStep::Partial(reason)) => ProposalPreviewOutcome::Partial {
                        step: step_id,
                        reason: *reason,
                    },
                    None => ProposalPreviewOutcome::Partial {
                        step: step_id,
                        reason: ProposalPreviewPartialReason::Unsupported,
                    },
                }
            }
            ReplayDriven::Lost => {
                return Err(EngineError::Store(
                    "a replay run lost its private claim".into(),
                ));
            }
            ReplayDriven::Waited => {
                return Err(EngineError::Store(
                    "a replay run parked on a private question".into(),
                ));
            }
        };
        if matches!(driven, ReplayDriven::Stopped) {
            store.stop_replay_run(run_id, event_ms).await?;
        }
        store
            .reset_replay_workflow(snapshot.workflow_id.clone())
            .await?;
        let report = event_report(input, outcome, &run, &snapshot.definition);
        partial |= matches!(
            report.outcome,
            ProposalPreviewOutcome::Partial { .. } | ProposalPreviewOutcome::WouldAsk { .. }
        );
        truncated |= report.truncated;
        events.push(report);
    }
    Ok(ProposalPreview {
        proposal: snapshot.proposal,
        workflow: snapshot.workflow_id,
        base_version: snapshot.base_version,
        proposed_version: snapshot.proposed_version,
        snapshot_at: instant::text_or_empty(snapshot.snapshot_ms),
        events,
        partial,
        truncated,
        history_truncated,
    })
}

/// The failing node and its closed failure code when the driver recorded genuine failure
/// metadata for the exact failing cursor (node and iteration), never an earlier step's output.
fn failed_detail(run: &ReplayRunSnapshot) -> (Option<String>, Option<String>) {
    if let Some(node) = run.next_node.as_deref() {
        for (recorded, iteration, result) in run.nodes.iter().rev() {
            if recorded != node || *iteration != run.iteration {
                continue;
            }
            let Some(value) = result
                .as_deref()
                .and_then(|text| serde_json::from_str::<Value>(text).ok())
            else {
                break;
            };
            if let Some(code) = value
                .get("error")
                .and_then(Value::as_str)
                .filter(|code| is_stable_code(code))
            {
                return (Some(node.to_owned()), Some(code.to_owned()));
            }
            break;
        }
    }
    (
        run.next_node.clone(),
        run.failure_cause
            .clone()
            .filter(|cause| is_stable_code(cause) && cause != "failure"),
    )
}

fn event_report(
    input: &ReplayInput,
    outcome: ProposalPreviewOutcome,
    run: &ReplayRunSnapshot,
    definition: &Value,
) -> ProposalPreviewEvent {
    let mut truncated = false;
    let mut outputs = Vec::new();
    for (name, value_text) in &run.outputs {
        if outputs.len() >= MAX_EFFECTS_PER_EVENT {
            truncated = true;
            break;
        }
        let value = value_text
            .as_deref()
            .and_then(|text| serde_json::from_str::<Value>(text).ok())
            .filter(|value| value.to_string().len() <= MAX_OUTPUT_VALUE_BYTES);
        if value.is_none() {
            truncated = true;
        }
        outputs.push(ProposalPreviewOutput {
            name: name.clone(),
            value,
        });
    }
    let mut tasks = Vec::new();
    let mut seen = Vec::new();
    for (node_id, _, result) in &run.nodes {
        let Some(located) = blocks::locate(&definition["steps"], node_id) else {
            continue;
        };
        let step = located.step;
        let result = result
            .as_deref()
            .and_then(|text| serde_json::from_str::<Value>(text).ok())
            .unwrap_or(Value::Null);
        if step.pointer("/task/create").is_some() {
            if let Some(id) = result.get("task_id").and_then(Value::as_str) {
                if outputs.len() + tasks.len() + seen.len() >= MAX_EFFECTS_PER_EVENT {
                    truncated = true;
                    break;
                }
                let state = if step.pointer("/task/create/waiting_for").is_some() {
                    "waiting"
                } else {
                    "todo"
                };
                tasks.push(ProposalPreviewTaskEffect {
                    id: id.to_owned(),
                    action: ProposalPreviewTaskAction::Created,
                    state: state.into(),
                });
            }
        } else if step.pointer("/task/update").is_some() {
            if let (Some(id), Some(state)) = (
                result.get("task_id").and_then(Value::as_str),
                result.get("state").and_then(Value::as_str),
            ) {
                if outputs.len() + tasks.len() + seen.len() >= MAX_EFFECTS_PER_EVENT {
                    truncated = true;
                    break;
                }
                tasks.push(ProposalPreviewTaskEffect {
                    id: id.to_owned(),
                    action: ProposalPreviewTaskAction::Updated,
                    state: state.to_owned(),
                });
            }
        } else if let Some(seen_step) = step.get("seen") {
            let (mode, field) = match seen_step.get("mode").and_then(Value::as_str) {
                Some("add") => (ProposalPreviewSeenMode::Add, "added"),
                _ => (ProposalPreviewSeenMode::Check, "seen"),
            };
            if let Some(answer) = result.get(field).and_then(Value::as_bool) {
                if outputs.len() + tasks.len() + seen.len() >= MAX_EFFECTS_PER_EVENT {
                    truncated = true;
                    break;
                }
                seen.push(ProposalPreviewSeenEffect {
                    set: seen_step
                        .get("set")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    mode,
                    result: answer,
                });
            }
        }
    }
    ProposalPreviewEvent {
        admission_sequence: input.admission_sequence,
        kind: input.kind.clone(),
        occurred: input.occurred.clone(),
        outcome,
        outputs,
        tasks,
        seen,
        truncated,
    }
}
