//! Drive queued runs of supported work to their end: the runs of events admitted from the
//! demonstration source and from the owner's notes ([`crate::notes`]), whose pinned definitions
//! use only `output`, `task`, `if` and `tool` steps.
//!
//! Each run goes through the store's real operations: a claim fences it (and binds its entry
//! step), each step's result, declared outputs and task commit with the next position in one
//! checkpoint, and `finish_run` ends it. An `if` step commits its condition's value and the
//! branch it takes; the position then moves to that arm's first step, so a resumed run follows
//! the committed branch and never evaluates the condition again. After the arm's last step the
//! run goes on with the step after the `if`.
//!
//! Runs are driven one after the other when the engine is asked to ([`drain`]): at `assistant
//! serve` start, after a demonstration invoice is admitted, and while seeding a demo home. There
//! is no background scheduler.
//!
//! A process that stops mid-run leaves its claim behind. Until the claim's lease expires, a later
//! drain leaves that run alone (another process may still be driving it); once expired, the run
//! is queued again and resumed from its last committed step, so a committed task is never
//! created twice.

use assistant_core::time::instant;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Instant;

use crate::ports::tools::declared_result;
use crate::store::definitions::{other_reader, other_reader_words};
use assistant_core::definitions::rights::NATIVE_SERVER;
use assistant_core::definitions::validator::{
    DEFAULT_TRANSFORM_CPU_MS, DEFAULT_TRANSFORM_MEMORY_BYTES, DEFAULT_TRANSFORM_OUTPUT_BYTES,
};
use assistant_core::definitions::{blocks, origin};
use assistant_core::extension::WORKFLOW_SERVER;
use assistant_core::kanban::{
    Assignee, Creator, MAX_CATEGORY, MAX_TITLE, MAX_WAITING_FOR_KEYS, MAX_WAITING_FOR_VALUE,
    TaskKind, TaskState, fits, task::Task,
};
use assistant_core::n0::{eval, schema, syntax, value};
use futures_util::stream::{FuturesUnordered, StreamExt};
use serde_json::{Map, Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokio::sync::Notify;

use super::answer;
use super::choose;
use crate::cards::{CardRules, NewCard, Subject};
use crate::engine::EngineError;
use crate::kanban::{CreateTask, TaskFind, TaskStepUpdate};
use crate::ports::actuator::EffectOutcome;
use crate::ports::agents::{AgentFailure, AgentRequest, BoundedAgentRequest, PersonaAgents};
use crate::ports::clock::Clock;
use crate::ports::tools::{PersonaTools, TextAnswer, ToolAnswer, ToolFailure, ToolRequest};
use crate::ports::transform::{TransformReply, TransformRequest};
use crate::run::{ClaimToken, END_NODE, RunError, RunPosition};
use crate::store::agent_calls::Journal;
use crate::store::drive::Pinned;
use crate::store::effects::tool::{
    DispatchRefusal, NEEDS_RULE, TEXT_TRUNCATED, ToolDispatch, ToolSettlement, ToolTarget,
};
use crate::store::{
    Store,
    checkpoint::{NodeOutput, NodeTask},
    claim::{ClaimedRun, Limits, ReclaimOutcome},
    demo::DEMO_SOURCE,
    drive::StepContext,
    runs::FinishOutcome,
    seen::{SeenMode, SeenOperation},
};
use crate::workers::checkpoint::{self, CompletedNode};

/// Who claims the runs, and for how long a claim holds without renewal. A drain finishes each
/// run well within the lease: its steps are local and immediate.
const OWNER: &str = "engine-driver";
pub(crate) const LEASE_MS: i64 = 60_000;
const LOOP_BODY_ESTIMATE_MS: i64 = 30_000;
pub(crate) const COORDINATOR: &str = "coordinator";

/// Expired claims looked at per drain and source; these runs are a handful.
const EXPIRED_BATCH: u32 = 64;

/// The sources whose runs this driver claims: their events' payloads are built by the server,
/// or carry none (the clock, the owner finishing a task, a webhook source's data-free wake).
pub(crate) const SOURCES: [&str; 7] = [
    DEMO_SOURCE,
    crate::notes::SOURCE,
    crate::store::calls::SOURCE,
    crate::clock::SOURCE,
    crate::cron::SOURCE,
    crate::owner_done::SOURCE,
    crate::webhook::SOURCE,
];

/// The sources an owner's note or a demonstration invoice is followed by a drain of: never the
/// clock's or the owner completions', whose runs their own workers drive.
pub(crate) const EVENT_SOURCES: [&str; 2] = [DEMO_SOURCE, crate::notes::SOURCE];

/// The persona calls' source alone: their runs are driven by the host's event-run loop, never by
/// the drain that follows a note or a demonstration invoice.
pub(crate) const CALL_SOURCES: [&str; 1] = [crate::store::calls::SOURCE];

/// The clock worker's source alone.
pub(crate) const CLOCK_SOURCES: [&str; 1] = [crate::clock::SOURCE];

/// The recurring clock worker's source alone.
pub(crate) const CRON_SOURCES: [&str; 1] = [crate::cron::SOURCE];

/// The owner-completion worker's source alone.
pub(crate) const OWNER_DONE_SOURCES: [&str; 1] = [crate::owner_done::SOURCE];

/// The webhook worker's source alone.
pub(crate) const WEBHOOK_SOURCES: [&str; 1] = [crate::webhook::SOURCE];

/// Called with a run id after its last checkpoint and before `finish_run`. Returning `false`
/// stops the drain there, leaving the run claimed, as a process that died at that point would
/// (crash tests).
pub(crate) type BeforeFinish = dyn Fn(&str) -> bool + Send + Sync;

/// Called with a run id and the id of the step about to run. Returning `false` stops the drain
/// there, leaving the run claimed at that step, as a process that died before it would (crash
/// tests).
pub(crate) type BeforeStep = dyn Fn(&str, &str) -> bool + Send + Sync;

/// The runs a drain claims: those an event from one of its sources started, one at a time per
/// workflow. Every other run stays queued for its own worker.
struct DemoWork(Vec<String>);

impl Limits for DemoWork {
    fn parallel_limit(&self, _: &str) -> Option<u32> {
        Some(1)
    }
    fn claims_source(&self, source: Option<&str>) -> bool {
        source.is_some_and(|source| self.0.iter().any(|allowed| allowed == source))
    }
}

fn store_error(reason: impl std::fmt::Display) -> EngineError {
    EngineError::Store(reason.to_string())
}

fn run_error(error: RunError) -> EngineError {
    store_error(format!("run: {error:?}"))
}

/// What the host gave the engine to run steps with: its MCP tools, its personas, its N1 worker
/// and the signal waking the automatic-task loop after a task step commits.
#[derive(Clone, Default)]
pub(crate) struct HostPorts {
    pub(crate) tools: Option<Arc<dyn PersonaTools>>,
    pub(crate) agents: Option<Arc<dyn PersonaAgents>>,
    pub(crate) models: Option<Arc<dyn crate::ports::models::Models>>,
    pub(crate) transforms: Option<Arc<dyn crate::ports::transform::TransformRunner>>,
    pub(crate) board_changed: Option<Arc<Notify>>,
    /// Canned `ask` answers and `call` outputs of a test-case run; none in production.
    pub(crate) canned: Option<Arc<CannedSteps>>,
}

/// What a test-case run answers in place of the owner and of a called workflow, by step id.
/// An `ask` step gets the option chosen (`None`: a refusal); a `call` step the outputs its
/// child produced. Neither reaches a card or a child run.
#[derive(Debug, Default)]
pub(crate) struct CannedSteps {
    pub(crate) asks: BTreeMap<String, Option<String>>,
    pub(crate) calls: BTreeMap<String, Value>,
    /// A replay stops at a list that has items: it has no answer to give. An empty one goes on.
    pub(crate) stops_at_lists: bool,
}

/// Requeue the expired claims of the runs `sources` started, expire the pending step cards past
/// their deadline, then drive every queued one of them to its end; returns how many runs it
/// finished. The hooks stop the drain at a chosen point (tests).
pub(crate) async fn drain(
    store: &Store,
    clock: Arc<dyn Clock>,
    ports: HostPorts,
    sources: &'static [&'static str],
    rules: &CardRules,
    before_finish: Option<&BeforeFinish>,
    before_step: Option<&BeforeStep>,
) -> Result<u64, EngineError> {
    let ids: Vec<String> = sources.iter().map(|source| (*source).to_owned()).collect();
    drain_ids(store, clock, ports, ids, rules, before_finish, before_step).await
}

/// Drive the queued runs of one installed source whose id is dynamic (an HTTP input source).
pub(crate) async fn drain_source(
    store: &Store,
    clock: Arc<dyn Clock>,
    ports: HostPorts,
    source_id: String,
    rules: &CardRules,
    before_finish: Option<&BeforeFinish>,
    before_step: Option<&BeforeStep>,
) -> Result<u64, EngineError> {
    drain_ids(
        store,
        clock,
        ports,
        vec![source_id],
        rules,
        before_finish,
        before_step,
    )
    .await
}

async fn drain_ids(
    store: &Store,
    clock: Arc<dyn Clock>,
    ports: HostPorts,
    sources: Vec<String>,
    rules: &CardRules,
    before_finish: Option<&BeforeFinish>,
    before_step: Option<&BeforeStep>,
) -> Result<u64, EngineError> {
    // An expired ask card counts as a refusal: mark it so and requeue its run, so a run that
    // waited for an owner who never answered resumes on its own route, without the owner.
    let now = crate::run::clock_ms(clock.as_ref()).map_err(run_error)?;
    if let Err(error) = store.expire_step_cards(now).await {
        tracing::error!(%error, "expiring overdue step cards failed; they are retried next drain");
    }
    let mut expired = Vec::new();
    for source in &sources {
        // Another source's expired claim belongs to its own recovery.
        expired.extend(
            store
                .expired_runs(EXPIRED_BATCH, Some(source.clone()), clock.clone())
                .await
                .map_err(run_error)?,
        );
    }
    for run_id in expired {
        let outcome = store
            .reclaim_expired(
                run_id.clone(),
                OWNER.into(),
                LEASE_MS,
                clock.clone(),
                COORDINATOR.into(),
            )
            .await;
        match outcome {
            // One run that cannot be requeued must not keep every other run from being driven:
            // it stays as it is, and the next drain tries it again.
            Err(error) => tracing::error!(
                run_id = %run_id,
                error = ?error,
                "requeuing an expired run failed; the drain goes on without it"
            ),
            // No step this driver runs starts an effect, so this is a run another path wrote.
            // Its verification belongs to effect recovery; it must not stop every other run.
            Ok(ReclaimOutcome::Verify { hold, .. }) => tracing::warn!(
                run_id = hold.run_id(),
                "the run has an effect to verify; this driver does not verify effects, so the \
                 run stays held until effect recovery runs"
            ),
            Ok(_) => {}
        }
    }
    // Several runs at once, so one long step does not hold back every other workflow; `Limits`
    // still gives each workflow one run at a time, in order.
    let mut finished = 0;
    let work = Arc::new(DemoWork(sources));
    let mut going = FuturesUnordered::new();
    // A hook stands for a process that dies at that point, in the middle of one run.
    let at_once = if before_finish.is_some() || before_step.is_some() {
        1
    } else {
        DRIVEN_AT_ONCE
    };
    let (mut stopped, mut failed) = (false, None);
    loop {
        while !stopped && going.len() < at_once {
            match claim(store, &clock, &work).await {
                Ok(Some(claimed)) => going.push(drive(
                    store,
                    claimed,
                    clock.clone(),
                    &ports,
                    rules,
                    before_finish,
                    before_step,
                )),
                Ok(None) => break,
                Err(error) => {
                    stopped = true;
                    failed.get_or_insert(error);
                }
            }
        }
        if going.is_empty() {
            break;
        }
        // What is admitted or woken while the others go on is taken up without waiting for them.
        let driven = tokio::select! {
            driven = going.next() => driven,
            () = tokio::time::sleep(LOOK_AGAIN) => continue,
        };
        match driven {
            Some(Ok(Driven::Finished)) => finished += 1,
            Some(Ok(Driven::Lost | Driven::Waited)) | None => {}
            Some(Ok(Driven::Stopped)) => stopped = true,
            // The others go on; the drain answers with the first failure once they ended.
            Some(Err(error)) => {
                tracing::error!(%error, "driving a run failed; the drain goes on without it");
                failed.get_or_insert(error);
            }
        }
    }
    failed.map_or(Ok(finished), Err)
}

/// Wakes what may go on and claims the next run of these sources.
async fn claim(
    store: &Store,
    clock: &Arc<dyn Clock>,
    work: &Arc<DemoWork>,
) -> Result<Option<ClaimedRun>, EngineError> {
    let now = || crate::run::clock_ms(clock.as_ref()).map_err(run_error);
    store.wake_schedules(now()?, Some(&work.0)).await?;
    store.wake_workflow_call_parents(now()?).await?;
    store
        .claim_next(OWNER.into(), LEASE_MS, clock.clone(), work.clone())
        .await
        .map_err(run_error)
}

/// How driving one run ended.
enum Driven {
    Finished,
    /// The claim was superseded or expired under the driver: the run is another's now.
    Lost,
    /// The run released its worker: into `waiting` until its ask card is answered or expires, or
    /// back into the queue until its paused persona is resumed.
    Waited,
    /// [`BeforeFinish`] stopped the drain.
    Stopped,
}

/// How a run ends. [`drive`] hands each ending to [`end`], which alone ends a run.
enum Ending {
    /// No step is left.
    Succeeded,
    /// The run ends at its step, with nothing in its path to say why.
    Outcome(FinishOutcome),
    /// The run fails at its step under a stable name, recorded in its path: an owner reads which
    /// rule stopped the step, not only that one did.
    Coded {
        code: String,
        detail: Value,
        started: Instant,
    },
    /// The decision model gave no answer: `record` holds what the call spent.
    NoDecision {
        outcome: FinishOutcome,
        record: String,
        started: Instant,
    },
}

impl Ending {
    fn coded(code: &str, detail: Value, started: Instant) -> Self {
        Self::Coded {
            code: code.to_owned(),
            detail,
            started,
        }
    }

    fn unfit(reason: &str, started: Instant) -> Self {
        Self::coded(UNFIT, json!({"reason": reason}), started)
    }
}

/// What a step came to. [`drive`] alone commits it, records it or ends the run with it.
enum StepEnd<'a> {
    /// The step's work, to commit with the run's next position.
    Done {
        done: Box<StepDone>,
        next: Option<&'a str>,
        iteration: u64,
    },
    /// The step committed its result and the run's next position itself (a tool call).
    Recorded(Value),
    Ended(Ending),
    /// The workflow's persona was paused: the run goes back to the queue at this step.
    Held,
    /// The driver leaves the run as it stands: parked, stopped, or another's now.
    Left(Driven),
}

impl<'a> StepEnd<'a> {
    fn result(result: Value, next: Option<&'a str>, iteration: u64) -> Self {
        Self::of(Some(StepDone::result(result)), next, iteration)
    }

    /// A step without work to commit could not run: the run fails there.
    fn of(done: Option<StepDone>, next: Option<&'a str>, iteration: u64) -> Self {
        match done {
            Some(done) => Self::Done {
                done: Box::new(done),
                next,
                iteration,
            },
            None => Self::ended(FinishOutcome::Failed),
        }
    }

    fn ended(outcome: FinishOutcome) -> Self {
        Self::Ended(Ending::Outcome(outcome))
    }

    fn coded(code: &str, detail: Value, started: Instant) -> Self {
        Self::Ended(Ending::coded(code, detail, started))
    }
}

/// What a step reads: `now` (the event time), `event`, typed from its approved kind, and the
/// committed results of the run's earlier steps by step id.
struct Reading {
    occurred: OffsetDateTime,
    triggering_time: i64,
    event: Option<value::Value>,
    results: BTreeMap<String, value::Value>,
    loop_items: Option<Vec<value::Value>>,
    loop_results: BTreeMap<String, BTreeMap<i64, value::Value>>,
}

impl Reading {
    fn env(&self) -> eval::Env {
        let mut values = self.results.clone();
        if let Some(event) = &self.event {
            values.insert("event".to_owned(), event.clone());
        }
        eval::Env::new(values, self.occurred)
    }

    /// Record `node`'s committed `result`, typed as the definition declares its result; a step
    /// without a readable result, or a result that does not decode, is left out, so an expression
    /// reading it fails its step instead of reading something else.
    fn record(&mut self, definition: &Value, node: &str, iteration: i64, result: &Value) {
        let Some(located) = blocks::locate(&definition["steps"], node) else {
            return;
        };
        // A routed find's result is readable only on its `one` route; another outcome binds
        // nothing under the step's id, so a resumed run sees the same thing as a live one.
        if located.step.get("find_tasks").is_some()
            && result.get("outcome").and_then(Value::as_str) != Some("one")
        {
            self.results.remove(node);
            return;
        }
        let loop_step = blocks::all(&definition["steps"])
            .into_iter()
            .find(|s| s.get("loop").is_some());
        if located.step.get("loop").is_some() {
            self.loop_items = result
                .get("items")
                .and_then(Value::as_array)
                .and_then(|items| items.iter().map(json_value).collect::<Option<Vec<_>>>());
            return;
        }
        let outputs = definition["outputs"]
            .as_object()
            .cloned()
            .unwrap_or_default();
        if located.step.get("call").is_some() {
            if blocks::readable(node)
                && let Some(value) = json_value(result)
            {
                self.results.insert(node.to_owned(), value);
            }
            return;
        }
        // The item the owner chose is read like a loop's item: as the value it is.
        let value = if located.step.pointer("/ask/choose").is_some() {
            // An id the language gives a meaning of its own (`now`, `dates`) keeps it.
            let Some(value) = result
                .get("item")
                .and_then(|item| json_value(&json!({"item": item})))
                .filter(|_| blocks::readable(node))
            else {
                return;
            };
            value
        } else {
            let Some(ty) = blocks::result_type(located.step, &outputs) else {
                return;
            };
            // The engine computed this result itself: a large finite float it wrote is read back
            // as that float, never refused like outside integer text.
            match value::Value::from_committed_json(result, &ty) {
                Ok(value) => value,
                Err(error) => {
                    tracing::warn!(
                        step = node,
                        error = %error.message,
                        "a committed step result does not decode; later reads of it fail their step"
                    );
                    return;
                }
            }
        };
        if loop_step.is_some_and(|step| {
            blocks::all(&step["loop"]["do"])
                .iter()
                .any(|body| body["id"] == node)
        }) {
            self.loop_results
                .entry(node.to_owned())
                .or_default()
                .insert(iteration, value);
        } else {
            self.results.insert(node.to_owned(), value);
        }
    }

    fn loop_scope(&mut self, step: &Value, iteration: i64, active: bool) -> bool {
        let body = &step["loop"]["do"];
        for node in blocks::all(body) {
            let Some(id) = node["id"].as_str() else {
                return false;
            };
            let rows = self.loop_results.get(id);
            let value = if active {
                rows.and_then(|rows| rows.get(&iteration)).cloned()
            } else {
                Some(value::Value::List(
                    rows.into_iter().flat_map(|r| r.values().cloned()).collect(),
                ))
            };
            if let Some(value) = value {
                self.results.insert(id.to_owned(), value);
            } else {
                self.results.remove(id);
            }
        }
        let Some(binding) = step["loop"]["as"].as_str() else {
            return false;
        };
        if active {
            let Some(item) = usize::try_from(iteration)
                .ok()
                .and_then(|i| self.loop_items.as_ref()?.get(i))
                .cloned()
            else {
                return false;
            };
            self.results.insert(binding.to_owned(), item);
        } else {
            self.results.remove(binding);
        }
        true
    }
}

fn json_value(json: &Value) -> Option<value::Value> {
    Some(match json {
        Value::Null => value::Value::None,
        Value::Bool(v) => value::Value::Bool(*v),
        Value::Number(n) => n
            .as_i64()
            .map(value::Value::Int)
            .or_else(|| n.as_f64().map(value::Value::Float))?,
        Value::String(v) => value::Value::Str(v.clone()),
        Value::Array(items) => {
            value::Value::List(items.iter().map(json_value).collect::<Option<_>>()?)
        }
        Value::Object(fields) => value::Value::Object(
            fields
                .iter()
                .map(|(k, v)| Some((k.clone(), json_value(v)?)))
                .collect::<Option<_>>()?,
        ),
    })
}

/// Read `context`'s event: its time, and its payload decoded against the approved kind's payload
/// schema when the kind has one. `None` when the event is not one this driver runs.
fn reading(context: &StepContext) -> Option<Reading> {
    if !SOURCES.contains(&context.source_id.as_str())
        && !context.source_id.starts_with(crate::source::ID_PREFIX)
    {
        return None;
    }
    let occurred = OffsetDateTime::parse(&context.occurred, &Rfc3339).ok()?;
    let triggering_time = instant::to_ms(occurred)?;
    let kind: Option<Value> = context
        .kind
        .as_deref()
        .and_then(|text| serde_json::from_str(text).ok());
    let event = if context.source_id == crate::store::calls::SOURCE {
        let definition: Value = serde_json::from_str(&context.definition).ok()?;
        let payload_type = schema::from_schema(definition.pointer("/callable/input")?).ok()?;
        let payload: Value = serde_json::from_str(context.payload.as_deref()?).ok()?;
        let event_type =
            schema::Type::Object(BTreeMap::from([("payload".to_owned(), payload_type)]));
        Some(value::Value::from_json(&json!({"payload": payload}), &event_type).ok()?)
    } else {
        match kind.as_ref().and_then(|kind| kind.get("payload")) {
            None => None,
            Some(payload_schema) => {
                let payload_type = schema::from_schema(payload_schema).ok()?;
                let payload: Value = serde_json::from_str(context.payload.as_deref()?).ok()?;
                let event_type =
                    schema::Type::Object(BTreeMap::from([("payload".to_owned(), payload_type)]));
                Some(value::Value::from_json(&json!({"payload": payload}), &event_type).ok()?)
            }
        }
    };
    Some(Reading {
        occurred,
        triggering_time,
        event,
        results: BTreeMap::new(),
        loop_items: None,
        loop_results: BTreeMap::new(),
    })
}

/// The run's server-owned facts a task step records: who created it and the source label.
struct Origin<'a> {
    run_id: &'a str,
    workflow_id: &'a str,
    persona: &'a str,
    label: Option<String>,
    /// The names of the run's definition whose value comes from outside it.
    outside: BTreeSet<String>,
}

/// What a step did, ready for its checkpoint.
struct StepDone {
    result: Value,
    outputs: Vec<NodeOutput>,
    task: Option<NodeTask>,
    task_update: Option<TaskStepUpdate>,
    seen: Option<SeenOperation>,
}

impl StepDone {
    /// A step whose whole effect is its own result: an output, a branch, a decision, a loop.
    fn result(result: Value) -> Self {
        Self {
            result,
            outputs: Vec::new(),
            task: None,
            task_update: None,
            seen: None,
        }
    }
}

/// The longest key a `seen` step may remember, in characters after trimming. An empty or longer
/// key fails the run under `seen_key_invalid` before any membership is read or added.
const MAX_SEEN_KEY: usize = 200;

/// A `seen` step: evaluate its key expression to text, trim it and check its bounds. The
/// membership result is computed by the checkpoint transaction, so only the operation travels
/// with the step's placeholder result.
fn seen_step(step: &Value, reading: &Reading) -> Result<Option<StepDone>, &'static str> {
    let Some(seen) = step.get("seen").and_then(Value::as_object) else {
        return Ok(None);
    };
    let mode = match seen.get("mode").and_then(Value::as_str) {
        Some("check") => SeenMode::Check,
        Some("add") => SeenMode::Add,
        _ => return Ok(None),
    };
    let Some(expression) = seen.get("key") else {
        return Ok(None);
    };
    let env = reading.env();
    let Some(Value::String(text)) = evaluate(expression, &env) else {
        return Ok(None);
    };
    let key = text.trim().to_owned();
    if !fits(&key, MAX_SEEN_KEY) {
        return Err("seen_key_invalid");
    }
    Ok(Some(StepDone {
        result: Value::Null,
        outputs: Vec::new(),
        task: None,
        task_update: None,
        seen: Some(SeenOperation {
            set: seen["set"].as_str().unwrap_or_default().to_owned(),
            key,
            mode,
        }),
    }))
}

/// What a step did, ready for its checkpoint; `None` when the step cannot run (an unsupported
/// executor or an expression that fails).
fn execute(step: &Value, reading: &Reading, origin: &Origin<'_>) -> Option<StepDone> {
    let env = reading.env();
    if let Some(writes) = step.get("output").and_then(Value::as_object) {
        let outputs = writes
            .iter()
            .map(|(name, expression)| {
                Some(NodeOutput {
                    name: name.clone(),
                    value: evaluate(expression, &env)?.to_string(),
                    triggering_time: reading.triggering_time,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        let result = Value::Object(
            outputs
                .iter()
                .map(|o| {
                    (
                        o.name.clone(),
                        serde_json::from_str(&o.value).unwrap_or(Value::Null),
                    )
                })
                .collect(),
        );
        return Some(StepDone {
            result,
            outputs,
            task: None,
            task_update: None,
            seen: None,
        });
    }
    if step.pointer("/task/update").is_some() {
        return update_step(step.get("task")?, &env, origin);
    }
    None
}

/// A `task.create` step: the task and the result to commit with it, or `None` when the step
/// cannot run. A `waiting_for` value that is not usable text fails the step under its own stable
/// code so the owner sees which rule stopped it.
fn create_step(
    step: &Value,
    reading: &Reading,
    origin: &Origin<'_>,
    iteration: i64,
) -> Result<Option<StepDone>, &'static str> {
    let Some(create) = step.pointer("/task/create").and_then(Value::as_object) else {
        return Ok(None);
    };
    let env = reading.env();
    let waiting_for = waiting_for(create, &env)?.map(Value::Object);
    let after = after_list(create, &env)?;
    Ok(build_task(
        step,
        create,
        &env,
        origin,
        iteration,
        waiting_for,
        after,
    ))
}

/// The evaluated predecessors of a create step: each named expression gives one task id, and
/// the 1 to 8 ids must be distinct, non-empty and free of surrounding whitespace. Any other
/// value fails the step under `task_after_invalid` before a task is written.
fn after_list(step: &Map<String, Value>, env: &eval::Env) -> Result<Vec<String>, &'static str> {
    let Some(value) = step.get("after") else {
        return Ok(Vec::new());
    };
    let items = value.as_array().ok_or("task_after_invalid")?;
    let mut ids = Vec::with_capacity(items.len());
    for expression in items {
        let text = match evaluate(expression, env) {
            Some(Value::String(text)) => text,
            _ => return Err("task_after_invalid"),
        };
        ids.push(text);
    }
    assistant_core::kanban::valid_dependencies(&ids).map_err(|_| "task_after_invalid")?;
    if ids.is_empty() {
        return Err("task_after_invalid");
    }
    Ok(ids)
}

/// The evaluated structured wait of a create or find step: each named expression must give text,
/// and after trimming the value must be 1 to [`MAX_WAITING_FOR_VALUE`] characters. Any other
/// value fails the step under `task_waiting_for_invalid` before a task is written or read.
fn waiting_for(
    step: &Map<String, Value>,
    env: &eval::Env,
) -> Result<Option<Map<String, Value>>, &'static str> {
    let Some(value) = step.get("waiting_for") else {
        return Ok(None);
    };
    let object = value.as_object().ok_or("task_waiting_for_invalid")?;
    if object.is_empty() || object.len() > MAX_WAITING_FOR_KEYS {
        return Err("task_waiting_for_invalid");
    }
    let mut pairs = Map::new();
    for (key, expression) in object {
        let text = match evaluate(expression, env) {
            Some(Value::String(text)) => text,
            _ => return Err("task_waiting_for_invalid"),
        };
        let text = text.trim().to_owned();
        if !fits(&text, MAX_WAITING_FOR_VALUE) {
            return Err("task_waiting_for_invalid");
        }
        pairs.insert(key.clone(), Value::String(text));
    }
    Ok(Some(pairs))
}

/// Build the task a `task.create` step commits: a `waiting` task when it names a structured wait,
/// a `todo` task otherwise.
fn build_task(
    step: &Value,
    create: &Map<String, Value>,
    env: &eval::Env,
    origin: &Origin<'_>,
    iteration: i64,
    waiting_for: Option<Value>,
    after: Vec<String>,
) -> Option<StepDone> {
    let assignee = match create.get("assignee")?.as_str()? {
        "owner" => Assignee::Owner,
        other => match other.strip_prefix("persona:") {
            Some(id) if !id.is_empty() => Assignee::Persona(id.to_owned()),
            _ => return None,
        },
    };
    let title = match evaluate(create.get("title")?, env)? {
        Value::String(title) if fits(&title, MAX_TITLE) => title.trim().to_owned(),
        _ => return None,
    };
    let category = create.get("category")?.as_str()?;
    if !fits(category, MAX_CATEGORY) {
        return None;
    }
    let data = create
        .get("data")?
        .as_object()?
        .iter()
        .map(|(name, expression)| Some((name.clone(), evaluate(expression, env)?)))
        .collect::<Option<Map<String, Value>>>()?;
    // Outside text is a title, projected data or waiting value computed from the triggering
    // event, a tool, a called workflow, or a step fed by one; a literal, `now` or the engine's
    // own ids are not, whoever created the task is.
    let reads_outside = |expression: &Value| origin::reads_outside(expression, &origin.outside);
    let external_text = reads_outside(create.get("title")?)
        || create.get("data")?.as_object()?.values().any(reads_outside)
        || create
            .get("waiting_for")
            .and_then(Value::as_object)
            .is_some_and(|waiting| waiting.values().any(reads_outside));
    let auto_start = create.get("start").and_then(Value::as_str) == Some("auto");
    let result_request = create.get("send_result").and_then(Value::as_str) == Some("telegram");
    let node = step.get("id")?.as_str()?;
    let task_id = crate::ids::step_task(origin.run_id, node, iteration);
    let creator = Creator::Workflow {
        linked_persona: origin.persona.to_owned(),
    };
    let state = if waiting_for.is_some() {
        TaskState::Waiting
    } else {
        TaskState::Todo
    };
    let task = Task {
        id: task_id.clone(),
        title,
        description: format!("Créée par le workflow « {} ».", origin.workflow_id),
        kind: TaskKind::Task,
        category: category.trim().to_owned(),
        state,
        assignee,
        creator: creator.clone(),
        parent: None,
        required_rights: vec![],
        due_at_ms: None,
        expires_at_ms: None,
        data: Some(Value::Object(data)),
        source_label: origin.label.clone(),
        result: None,
        evidence: vec![],
        waiting_for,
        block_reason: None,
        wake_reason: None,
        lock: None,
        last_lock_generation: 0,
        ever_terminal: false,
        revision: 0,
    };
    let task = NodeTask {
        create: CreateTask {
            task,
            creator,
            coordinator: COORDINATOR.into(),
            incident: None,
            result_request,
            after,
        },
        external_text,
        auto_start,
    };
    Some(StepDone {
        result: json!({"task_id": task_id, "revision": 0}),
        outputs: Vec::new(),
        task: Some(task),
        task_update: None,
        seen: None,
    })
}

/// The largest result a task step records on the task it updates.
const MAX_TASK_RESULT: usize = 4000;

/// Why a find step cannot be answered. A waiting pair that is not usable text has its own stable
/// code; any other unusable field ends the run as a plain failure.
enum FindFailure {
    WaitingForInvalid,
    Unusable(String),
}

/// The ids a find step's literal fields select, in id order. A field that is not text, or a state
/// the domain does not have, makes the step unusable rather than empty: a typo must not read as
/// "no such task".
fn find_step(
    store: &Store,
    find: &Value,
    env: &eval::Env,
) -> Result<Vec<(String, u64)>, FindFailure> {
    let find_object = find
        .as_object()
        .ok_or_else(|| FindFailure::Unusable("a find step is not an object".into()))?;
    let literal = |name: &str| match find.get(name) {
        None => Ok(None),
        Some(expression) => match evaluate(expression, env) {
            Some(Value::String(text)) if !text.trim().is_empty() => {
                Ok(Some(text.trim().to_owned()))
            }
            _ => Err(FindFailure::Unusable(format!(
                "the {name} a find step names is not text"
            ))),
        },
    };
    let state = literal("state")?;
    if state
        .as_deref()
        .is_some_and(|state| TaskState::from_name(state).is_none())
    {
        return Err(FindFailure::Unusable(
            "a find step names a state the domain does not have".into(),
        ));
    }
    let waiting_for = waiting_for(find_object, env)
        .map_err(|_| FindFailure::WaitingForInvalid)?
        .map(|pairs| {
            pairs
                .into_iter()
                .map(|(key, value)| (key, value.as_str().unwrap_or_default().to_owned()))
                .collect()
        })
        .unwrap_or_default();
    store
        .find_task_ids(TaskFind {
            state,
            assignee: literal("assignee")?,
            category: literal("category")?,
            waiting_for,
        })
        .map_err(|error| {
            FindFailure::Unusable(format!("a find step could not read tasks: {error}"))
        })
}

/// A step that moves an existing task: the target id and state are expressions over what the
/// steps before it committed, so a definition closes the invoice a search or a decision named.
/// `None` when the id or the state is not text, or the state is not one the domain has.
fn update_step(update: &Value, env: &eval::Env, origin: &Origin<'_>) -> Option<StepDone> {
    let task_id = match evaluate(update.get("update")?, env)? {
        Value::String(id) if !id.trim().is_empty() && fits(&id, MAX_TITLE) => id,
        _ => return None,
    };
    let state = match evaluate(update.get("state")?, env)? {
        Value::String(state) if TaskState::from_name(&state).is_some() => state,
        _ => return None,
    };
    let expected_revision = match update.get("revision") {
        Some(expression) => match evaluate(expression, env)? {
            Value::Number(number) => Some(number.as_u64()?),
            _ => return None,
        },
        None => None,
    };
    let result = match update.get("result") {
        Some(expression) => match evaluate(expression, env)? {
            Value::String(text) if fits(&text, MAX_TASK_RESULT) => Some(text.trim().to_owned()),
            _ => return None,
        },
        None => None,
    };
    Some(StepDone {
        result: json!({"task_id": task_id, "state": state}),
        outputs: Vec::new(),
        task: None,
        task_update: Some(TaskStepUpdate {
            task_id,
            target: TaskState::from_name(&state)?,
            expected_revision,
            result,
            external_text: update
                .get("result")
                .is_some_and(|result| origin::reads_outside(result, &origin.outside)),
            acting_persona: origin.persona.to_owned(),
        }),
        seen: None,
    })
}

/// An `if` step's condition: its value, or why it has none. A condition that does not parse,
/// fails to evaluate or gives anything but a bool fails its step; it is never taken as false.
fn condition(expression: &Value, env: &eval::Env) -> Result<bool, String> {
    let text = expression.as_str().ok_or("the condition is not text")?;
    let expr = syntax::parse(text, &syntax::Limits::default())
        .map_err(|error| format!("the condition does not parse: {}", error.message))?;
    match eval::evaluate(&expr, env, &eval::Limits::default()) {
        Ok(value::Value::Bool(value)) => Ok(value),
        // The value may quote outside text: the log says only that it is not a bool.
        Ok(_) => Err("the condition gave a value that is not a bool".into()),
        Err(error) => Err(format!("the condition failed: {}", error.message)),
    }
}

/// An N0 expression's value as JSON, or `None` when it does not parse or evaluate.
fn evaluate(expression: &Value, env: &eval::Env) -> Option<Value> {
    let expr = syntax::parse(expression.as_str()?, &syntax::Limits::default()).ok()?;
    eval::evaluate(&expr, env, &eval::Limits::default())
        .ok()?
        .to_json()
        .ok()
}

/// An N0 expression's value, or `None` when it does not parse or evaluate. Unlike [`evaluate`],
/// the value keeps its dates and datetimes, which [`value_to_json`] serialises to text: the
/// worker's `source` carries a date as `YYYY-MM-DD` and a datetime as RFC 3339.
pub(super) fn evaluate_value(expression: &Value, env: &eval::Env) -> Option<value::Value> {
    let expr = syntax::parse(expression.as_str()?, &syntax::Limits::default()).ok()?;
    eval::evaluate(&expr, env, &eval::Limits::default()).ok()
}

/// An N0 value as JSON: like [`value::Value::to_json`], except a date becomes `YYYY-MM-DD` text
/// and a datetime RFC 3339 text, the forms the engine commits a date in and the worker reads it
/// in. `None` only for a NaN or infinite float, which the checker already refuses.
pub(super) fn value_to_json(value: &value::Value) -> Option<Value> {
    use time::format_description::well_known::Iso8601;
    Some(match value {
        value::Value::None => Value::Null,
        value::Value::Bool(v) => Value::Bool(*v),
        value::Value::Int(n) => Value::from(*n),
        value::Value::Float(f) => Value::Number(serde_json::Number::from_f64(*f)?),
        value::Value::Str(s) => Value::String(s.clone()),
        value::Value::Date(d) => Value::String(d.format(&Iso8601::DATE).ok()?),
        value::Value::DateTime(dt) => Value::String(dt.format(&Rfc3339).ok()?),
        value::Value::List(items) => {
            Value::Array(items.iter().map(value_to_json).collect::<Option<_>>()?)
        }
        value::Value::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(k, v)| Some((k.clone(), value_to_json(v)?)))
                .collect::<Option<_>>()?,
        ),
    })
}

/// How an `ask` step resolved on its card's state.
enum AskStep {
    /// A card was created (or is still pending): the run is now `waiting`, worker released.
    Waited,
    /// The owner chose this option: continue into `on_answer[option]`. With a list, the option is
    /// the number of the item and the item comes with it, as the card froze it.
    Answered(String, Option<Value>),
    /// The list to choose from was empty: continue into `on_refused` without a card.
    Nothing,
    /// The owner refused, or the card expired: continue into `on_refused`.
    Refused,
    /// The card was withdrawn: the run it asked for was cancelled.
    Cancelled,
    /// The context could not be shown: the run fails without a card.
    Failed(FinishOutcome),
    /// The list could not be offered: the run fails without a card, saying why.
    Code(&'static str),
    /// The claim was lost under the driver.
    Lost,
}

/// A test case's canned answer to an `ask` step: the chosen option when the step offers it, a
/// refusal for `None`; an option the step does not offer fails the run as a card would refuse it.
fn canned_ask(ask: &Value, choice: Option<&str>, env: &eval::Env) -> AskStep {
    if ask.get("choose").is_some() {
        let items = match prepare(ask, env) {
            Ok((_, Some(listed))) => listed.items,
            Ok((_, None)) => return AskStep::Failed(FinishOutcome::Failed),
            Err(AskStep::Nothing) if choice.is_some() => return AskStep::Code(choose::UNLISTED),
            Err(step) => return step,
        };
        let item = choice
            .and_then(|number| number.parse::<usize>().ok())
            .and_then(|number| number.checked_sub(1))
            .and_then(|index| items.get(index));
        return match (choice, item) {
            (Some(number), Some(item)) => AskStep::Answered(number.to_owned(), Some(item.clone())),
            (Some(_), None) => AskStep::Code(choose::UNLISTED),
            (None, _) => AskStep::Refused,
        };
    }
    let Some(option) = choice else {
        return AskStep::Refused;
    };
    let offered = ask["options"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|offer| offer.as_str() == Some(option));
    if offered {
        AskStep::Answered(option.to_owned(), None)
    } else {
        AskStep::Failed(FinishOutcome::Failed)
    }
}

/// The most bytes an `ask` step's evaluated context may take, serialised: a card shows a short,
/// whole question, never an unbounded dump of event data.
const MAX_ASK_CONTEXT_BYTES: usize = 16 * 1024;

/// What a question needs before it can be put: its context and, to choose from, its list. The list
/// is settled first: an empty one asks nothing, so a context that could not be shown is never
/// read. A run, a test case and a replay all prepare a list here.
fn prepare(ask: &Value, env: &eval::Env) -> Result<(Value, Option<choose::Listed>), AskStep> {
    let listed = match ask.get("choose") {
        Some(choose) => match choose::listed(choose, env) {
            Ok(listed) if listed.items.is_empty() => return Err(AskStep::Nothing),
            Ok(listed) => Some(listed),
            Err(code) => return Err(AskStep::Code(code)),
        },
        None => None,
    };
    let context = evaluate_value(ask.get("context").unwrap_or(&Value::Null), env)
        .and_then(|value| value_to_json(&value))
        .filter(|context| context.to_string().len() <= MAX_ASK_CONTEXT_BYTES);
    match context {
        Some(context) => Ok((context, listed)),
        None => Err(AskStep::Failed(FinishOutcome::Failed)),
    }
}

/// Park a run at its `ask` step behind a card, or read the card that already answers it. The
/// context is evaluated here: a value that does not evaluate, or whose JSON does not fit a card,
/// fails the run without a card, exactly as an invalid expression would.
async fn drive_ask(
    store: &Store,
    token: &ClaimToken,
    at: &RunPosition,
    ask: &Value,
    reading: &Reading,
    clock: Arc<dyn Clock>,
    rules: &CardRules,
) -> Result<AskStep, EngineError> {
    let (context, listed) = match prepare(ask, &reading.env()) {
        Ok(prepared) => prepared,
        Err(step) => return Ok(step),
    };
    let options: Vec<String> = match &listed {
        Some(listed) => (1..=listed.items.len()).map(|n| n.to_string()).collect(),
        None => ask["options"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
    };
    let urgent = ask.get("urgent").and_then(Value::as_bool).unwrap_or(false);
    let mut request = json!({"context": context, "options": options});
    if urgent {
        request["urgent"] = json!(true);
    }
    if let Some(listed) = listed {
        request["choose"] = json!({
            "items": listed.items, "shown": listed.shown, "unshown": listed.unshown
        });
    }
    let iteration = u64::try_from(at.iteration).unwrap_or_default();
    let card = NewCard {
        id: crate::engine::fresh_id("card", clock.now()),
        request_id: format!("ask:{}:{}:{iteration}", token.run_id(), at.next_node),
        subject: Subject::Step {
            run_id: token.run_id().to_owned(),
            node_id: at.next_node.clone(),
            iteration,
        },
        request,
        options,
        urgent,
    };
    match store.run_ask(clock, rules, token, card).await {
        Ok(crate::store::cards::AskResolved::Wait) => Ok(AskStep::Waited),
        Ok(crate::store::cards::AskResolved::Answered(option, request)) => {
            // The item is read from the card, never from the list as computed now.
            let item = option
                .parse::<usize>()
                .ok()
                .and_then(|number| number.checked_sub(1))
                .and_then(|index| request.pointer(&format!("/choose/items/{index}")))
                .cloned();
            Ok(AskStep::Answered(option, item))
        }
        Ok(crate::store::cards::AskResolved::Refused) => Ok(AskStep::Refused),
        Ok(crate::store::cards::AskResolved::Withdrawn) => Ok(AskStep::Cancelled),
        Err(RunError::StaleClaim) => Ok(AskStep::Lost),
        Err(error) => Err(run_error(error)),
    }
}

/// Leave the run at its position for the resume of its paused persona.
async fn hold(
    store: &Store,
    token: &ClaimToken,
    clock: Arc<dyn Clock>,
) -> Result<Driven, EngineError> {
    match store.release_claim(token.clone(), clock).await {
        Ok(true) => Ok(Driven::Waited),
        Ok(false) => Ok(Driven::Lost),
        Err(error) => Err(run_error(error)),
    }
}

/// Run a claimed run's remaining steps from its stored position, then finish it. A step that
/// cannot run ends its run as failed; the caller goes on with the next run.
async fn drive(
    store: &Store,
    claimed: ClaimedRun,
    clock: Arc<dyn Clock>,
    ports: &HostPorts,
    rules: &CardRules,
    before_finish: Option<&BeforeFinish>,
    before_step: Option<&BeforeStep>,
) -> Result<Driven, EngineError> {
    let token = claimed.token;
    let mut expires_at = claimed.expires_at;
    let mut run = match checkpoint::resume(store, &token, expires_at, clock.clone()).await {
        Ok(run) => run,
        Err(RunError::StaleClaim) => return Ok(Driven::Lost),
        Err(error) => return Err(run_error(error)),
    };
    let position = |run: &crate::run::Run| {
        run.position()
            .cloned()
            .ok_or_else(|| run_error(RunError::InvalidTransition))
    };
    let (at, ending) = 'run: {
        let context = store.step_context(token.run_id().to_owned())?;
        let parsed = context.as_ref().and_then(|context| {
            let definition: Value = serde_json::from_str(&context.definition).ok()?;
            Some((definition, reading(context)?))
        });
        let Some((context, (definition, mut reading))) = context.zip(parsed) else {
            break 'run (position(&run)?, Ending::Outcome(FinishOutcome::Failed));
        };
        let label = context
            .kind
            .as_deref()
            .and_then(|text| serde_json::from_str::<Value>(text).ok())
            .and_then(|kind| kind["label"].as_str().map(str::to_owned));
        let origin = Origin {
            run_id: token.run_id(),
            workflow_id: &context.workflow_id,
            persona: definition["persona"].as_str().unwrap_or_default(),
            label,
            outside: origin::outside_names(&definition),
        };
        // A resumed run reads what its earlier steps committed, never a recomputation: a task step
        // before the stop is not run again to learn its task's id.
        for (node, iteration, result) in store.node_results(token.run_id().to_owned())? {
            if let Ok(result) = serde_json::from_str::<Value>(&result) {
                reading.record(&definition, &node, iteration, &result);
            }
        }
        let steps = &definition["steps"];
        let loop_step = blocks::all(steps)
            .into_iter()
            .find(|step| step.get("loop").is_some());
        loop {
            let at = position(&run)?;
            // Every step, and the end, waits on the owner's cancellation: a run cancelled once
            // admitted commits no further step, output or success, whatever its steps are.
            let now = crate::run::clock_ms(clock.as_ref()).map_err(run_error)?;
            let generation = token.stored_generation().map_err(run_error)?;
            match store.pinned_at(
                token.run_id().to_owned(),
                token.owner().to_owned(),
                generation,
                at.next_node.clone(),
                at.iteration,
                now,
            )? {
                Pinned::Stale => return Ok(Driven::Lost),
                Pinned::CancelRequested => {
                    break 'run (at, Ending::Outcome(FinishOutcome::Cancelled));
                }
                // No step starts for a paused persona; a run with none left only has to be ended.
                Pinned::PersonaPaused if at.next_node != END_NODE => {
                    return hold(store, &token, clock).await;
                }
                // A withdrawn version is each step kind's own check: an agent turn and a tool call
                // refuse then.
                Pinned::PersonaPaused | Pinned::Withdrawn | Pinned::Ready => {}
            }
            if at.remaining_ms <= 0 {
                break 'run (at, Ending::Outcome(FinishOutcome::TimedOut));
            }
            if at.next_node == END_NODE {
                break 'run (at, Ending::Succeeded);
            }
            // Before the first step: a run that could not end would spend its persona's turns first.
            if at.iteration == 0
                && steps[0]["id"] == at.next_node.as_str()
                && let Some(tools) = ports.tools.as_deref()
                && let Some(reason) = blocks::all(&definition["steps"])
                    .into_iter()
                    .filter_map(|step| step.get("tool"))
                    .find_map(|tool| tools.unfit(tool))
            {
                let started = clock.monotonic_now();
                break 'run (at, Ending::unfit(&reason, started));
            }
            let Some(located) = blocks::locate(steps, &at.next_node) else {
                break 'run (at, Ending::Outcome(FinishOutcome::Failed));
            };
            let started = clock.monotonic_now();
            if let Some(hook) = before_step
                && !hook(token.run_id(), &at.next_node)
            {
                return Ok(Driven::Stopped);
            }
            let work_elapsed = clock
                .monotonic_now()
                .checked_duration_since(started)
                .unwrap_or_default();
            if work_elapsed.as_millis() >= u128::try_from(at.remaining_ms).unwrap_or(0) {
                break 'run (at, Ending::Outcome(FinishOutcome::TimedOut));
            }
            if let Some(loop_step) = loop_step {
                let body = &loop_step["loop"]["do"];
                let in_body = blocks::all(body)
                    .iter()
                    .any(|step| step["id"] == at.next_node);
                if reading.loop_items.is_some() {
                    if !reading.loop_scope(loop_step, at.iteration, in_body) {
                        break 'run (at, Ending::Outcome(FinishOutcome::Failed));
                    }
                    if in_body
                        && expires_at.saturating_sub(
                            crate::run::clock_ms(clock.as_ref()).map_err(run_error)?,
                        ) <= LOOP_BODY_ESTIMATE_MS
                    {
                        expires_at = match store
                            .renew_claim(token.clone(), LEASE_MS, clock.clone())
                            .await
                        {
                            Ok(expiry) => expiry,
                            Err(RunError::StaleClaim) => return Ok(Driven::Lost),
                            Err(error) => return Err(run_error(error)),
                        };
                    }
                }
            }
            let mut next = located.then;
            let mut next_iteration = u64::try_from(at.iteration).unwrap_or_default();
            let reached = 'step: {
                if let Some(tool) = located.step.get("tool") {
                    let Some((next, next_iteration)) = loop_back(
                        steps,
                        loop_step,
                        &at,
                        &reading,
                        located.then,
                        u64::try_from(at.iteration).unwrap_or_default(),
                    ) else {
                        break 'step StepEnd::ended(FinishOutcome::Failed);
                    };
                    let call = ToolCall {
                        tool,
                        next_node: next.unwrap_or(END_NODE).to_owned(),
                        next_iteration: i64::try_from(next_iteration)
                            .map_err(|_| run_error(RunError::IterationMismatch))?,
                        persona: origin.persona,
                        expires_at,
                    };
                    let tools = ports.tools.as_deref();
                    match call_tool(store, &token, &at, call, &reading, tools, clock.clone())
                        .await?
                    {
                        ToolStep::Committed(result) => {
                            break 'step StepEnd::Recorded(result);
                        }
                        ToolStep::Failed(outcome) => {
                            break 'step StepEnd::ended(outcome);
                        }
                        ToolStep::Unfit(reason) => {
                            break 'step StepEnd::Ended(Ending::unfit(&reason, started));
                        }
                        ToolStep::Code(code) => {
                            break 'step StepEnd::coded(code, json!({"reason": code}), started);
                        }
                        // The run is stopped with an incident: it has ended for this drain.
                        ToolStep::Stopped => break 'step StepEnd::Left(Driven::Finished),
                        ToolStep::Lost => break 'step StepEnd::Left(Driven::Lost),
                        ToolStep::Held => break 'step StepEnd::Held,
                    }
                }
                // Whoever's data this run carries, its own persona's or a caller's, no step hands it
                // to another model than the one that persona keeps to: calls admitted and versions
                // approved before included.
                if ["agent", "decide", "call", "task"]
                    .iter()
                    .any(|kind| located.step.get(kind).is_some())
                    && let Some(agents) = ports.agents.as_deref()
                {
                    let mut carried = store.callers_of(token.run_id().to_owned())?;
                    carried.push(origin.persona.to_owned());
                    let handed =
                        serde_json::json!({"persona": origin.persona, "steps": [located.step]});
                    let mut callees = std::collections::BTreeMap::new();
                    for found in store.active_workflows()? {
                        if let Some(id) = found["id"].as_str() {
                            callees.insert(id.to_owned(), found.clone());
                        }
                    }
                    let refused = carried.iter().find_map(|persona| {
                        let only = agents.only_model(persona)?;
                        let (_, model) =
                            other_reader(&handed, persona, &only, &callees, &|persona| {
                                agents.kept_to(persona)
                            })?;
                        Some(other_reader_words(persona, &only, &model))
                    });
                    if let Some(reason) = refused {
                        break 'step StepEnd::Ended(Ending::unfit(&reason, started));
                    }
                }
                if let Some(agent) = located.step.get("agent") {
                    let turn = AgentTurn {
                        agent,
                        persona: origin.persona,
                        expires_at: &mut expires_at,
                    };
                    let agents = ports.agents.as_deref();
                    match ask_agent(store, &token, &at, turn, &reading, agents, clock.clone())
                        .await?
                    {
                        AgentStep::Answered(answer) => {
                            break 'step StepEnd::result(answer, next, next_iteration);
                        }
                        AgentStep::Failed(outcome) => {
                            break 'step StepEnd::ended(outcome);
                        }
                        AgentStep::Mismatch(fault) => {
                            let code = "agent_result_mismatch";
                            break 'step StepEnd::coded(
                                code,
                                json!({"reason": code, "fault": fault}),
                                started,
                            );
                        }
                        AgentStep::Code(code) => {
                            break 'step StepEnd::coded(code, json!({"reason": code}), started);
                        }
                        AgentStep::Lost => break 'step StepEnd::Left(Driven::Lost),
                        AgentStep::Held => break 'step StepEnd::Held,
                    }
                }
                if let Some(ask) = located.step.get("ask") {
                    if ask.get("choose").is_some()
                        && ports.canned.as_ref().is_some_and(|c| c.stops_at_lists)
                        && prepare(ask, &reading.env()).is_ok()
                    {
                        break 'step StepEnd::Left(Driven::Stopped);
                    }
                    let asked = match ports
                        .canned
                        .as_deref()
                        .and_then(|c| c.asks.get(&at.next_node))
                    {
                        Some(choice) => canned_ask(ask, choice.as_deref(), &reading.env()),
                        None => {
                            drive_ask(store, &token, &at, ask, &reading, clock.clone(), rules)
                                .await?
                        }
                    };
                    match asked {
                        AskStep::Waited => break 'step StepEnd::Left(Driven::Waited),
                        AskStep::Answered(option, item) => {
                            let arm = if item.is_some() { "chosen" } else { &option };
                            next = ask
                                .pointer("/on_answer")
                                .and_then(Value::as_object)
                                .and_then(|answers| answers.get(arm))
                                .and_then(blocks::first)
                                .or(next);
                            let mut result = json!({"answer": option});
                            if let Some(item) = item {
                                result["item"] = item;
                                reading.record(&definition, &at.next_node, at.iteration, &result);
                            }
                            break 'step StepEnd::result(result, next, next_iteration);
                        }
                        AskStep::Nothing => {
                            next = ask.pointer("/on_refused").and_then(blocks::first).or(next);
                            break 'step StepEnd::result(json!({"found": 0}), next, next_iteration);
                        }
                        AskStep::Code(code) => {
                            break 'step StepEnd::coded(code, json!({"reason": code}), started);
                        }
                        AskStep::Refused => {
                            next = ask.pointer("/on_refused").and_then(blocks::first).or(next);
                            break 'step StepEnd::result(json!({}), next, next_iteration);
                        }
                        AskStep::Cancelled => {
                            break 'step StepEnd::ended(FinishOutcome::Cancelled);
                        }
                        AskStep::Lost => break 'step StepEnd::Left(Driven::Lost),
                        AskStep::Failed(outcome) => {
                            break 'step StepEnd::ended(outcome);
                        }
                    }
                } else {
                    let done = if let Some(schedule) = located.step.get("schedule") {
                        use crate::store::drive::{ScheduleDeadline, Scheduled};
                        let schedule = schedule.clone();
                        let env = reading.env();
                        let result = store
                            .schedule_step(
                                token.clone(),
                                (at.next_node.clone(), at.iteration),
                                clock.clone(),
                                move || {
                                    if let Some(minutes) = schedule["in_minutes"]
                                        .as_i64()
                                        .filter(|n| (1..=43_200).contains(n))
                                    {
                                        return ScheduleDeadline::Relative(minutes * 60_000);
                                    }
                                    let value = evaluate(&schedule["at"], &env);
                                    value
                                        .as_ref()
                                        .and_then(Value::as_str)
                                        .and_then(|text| OffsetDateTime::parse(text, &Rfc3339).ok())
                                        .and_then(instant::to_ms_up)
                                        .map_or(
                                            ScheduleDeadline::Invalid,
                                            ScheduleDeadline::Absolute,
                                        )
                                },
                            )
                            .await
                            .map_err(run_error)?;
                        match result {
                            Scheduled::Ready => Some(StepDone::result(json!({}))),
                            Scheduled::Parked => break 'step StepEnd::Left(Driven::Waited),
                            Scheduled::Lost => break 'step StepEnd::Left(Driven::Lost),
                            Scheduled::Cancelled => {
                                break 'step StepEnd::ended(FinishOutcome::Cancelled);
                            }
                            Scheduled::TooFar | Scheduled::Invalid => {
                                let code = if matches!(result, Scheduled::TooFar) {
                                    "schedule_too_far"
                                } else {
                                    "schedule_at_invalid"
                                };
                                break 'step StepEnd::coded(code, json!({}), started);
                            }
                        }
                    } else if let Some(outputs) = ports
                        .canned
                        .as_deref()
                        .filter(|_| located.step.get("call").is_some())
                        .and_then(|c| c.calls.get(&at.next_node))
                    {
                        Some(StepDone::result(json!({"outputs": outputs})))
                    } else if let Some(call) = located.step.get("call") {
                        use crate::store::calls::CallOutcome;
                        let workflow = call["workflow"].as_str().unwrap_or_default();
                        let env = reading.env();
                        let arguments = call["arguments"].as_object().and_then(|fields| {
                            fields
                                .iter()
                                .map(|(name, expr)| {
                                    Some((
                                        name.clone(),
                                        value_to_json(&evaluate_value(expr, &env)?)?,
                                    ))
                                })
                                .collect::<Option<serde_json::Map<_, _>>>()
                        });
                        let Some(arguments) = arguments else {
                            break 'step StepEnd::coded(
                                "invalid_workflow_call_arguments",
                                json!({}),
                                started,
                            );
                        };
                        match store
                            .call_from_run(
                                token.clone(),
                                at.next_node.clone(),
                                origin.persona.into(),
                                workflow.into(),
                                Value::Object(arguments),
                                clock.clone(),
                            )
                            .await?
                        {
                            CallOutcome::Parked => break 'step StepEnd::Left(Driven::Waited),
                            CallOutcome::CancelRequested => {
                                break 'step StepEnd::ended(FinishOutcome::Cancelled);
                            }
                            CallOutcome::WaitExpired { run_id } => {
                                break 'step StepEnd::coded(
                                    "workflow_call_wait_expired",
                                    json!({"run_id":run_id}),
                                    started,
                                );
                            }
                            CallOutcome::Duplicate { .. } | CallOutcome::Admitted { .. } => {
                                let request =
                                    crate::ids::call_request(token.run_id(), &at.next_node);
                                let Some(child) = store.workflow_call_state(
                                    origin.persona.into(),
                                    request,
                                    workflow.into(),
                                )?
                                else {
                                    break 'step StepEnd::coded(
                                        "workflow_call_missing",
                                        json!({}),
                                        started,
                                    );
                                };
                                if child.state != "succeeded" {
                                    break 'step StepEnd::coded(
                                        "workflow_call_child_failed",
                                        json!({"run_id": child.run_id, "state": child.state,
                                    "cause": child.failure_cause}),
                                        started,
                                    );
                                }
                                if !store.nested_outputs_match(
                                    token.run_id(),
                                    &at.next_node,
                                    &child,
                                )? {
                                    break 'step StepEnd::coded(
                                        "workflow_call_output_mismatch",
                                        json!({"run_id": child.run_id}),
                                        started,
                                    );
                                }
                                Some(StepDone::result(json!({"outputs": child.outputs})))
                            }
                            CallOutcome::Refused(reason) if reason == "stale_parent_claim" => {
                                break 'step StepEnd::Left(Driven::Lost);
                            }
                            CallOutcome::Refused(reason) => {
                                break 'step StepEnd::coded(
                                    reason.split(':').next().unwrap_or("workflow_call_refused"),
                                    json!({"reason": reason}),
                                    started,
                                );
                            }
                            CallOutcome::Conflict => {
                                break 'step StepEnd::coded(
                                    "workflow_call_conflict",
                                    json!({}),
                                    started,
                                );
                            }
                        }
                    } else if let Some(transform) = located.step.get("transform") {
                        // One supervised worker process per transform: the runner spawns it and blocks on its
                        // stdout, so it is called off the async runtime. An absent runner, a failed worker, a
                        // breached limit or a result outside the declared shape ends the run here under its
                        // stable code; never a retry, never an in-process fallback.
                        let Some(runner) = ports.transforms.clone() else {
                            break 'step StepEnd::coded(
                                "transform_unavailable",
                                json!({}),
                                started,
                            );
                        };
                        let env = reading.env();
                        let arguments = transform["arguments"].as_object().and_then(|arguments| {
                            arguments
                                .iter()
                                .map(|(name, expression)| {
                                    Some((
                                        name.clone(),
                                        value_to_json(&evaluate_value(expression, &env)?)?,
                                    ))
                                })
                                .collect::<Option<Map<String, Value>>>()
                        });
                        // An argument that does not evaluate fails the step as any other expression failure
                        // would: plain failed, without a call and without a fallback.
                        let Some(arguments) = arguments else {
                            break 'step StepEnd::ended(FinishOutcome::Failed);
                        };
                        let program = transform["program"].as_str().unwrap_or_default().to_owned();
                        let cpu_ms = transform
                            .pointer("/limits/cpu_ms")
                            .and_then(Value::as_u64)
                            .unwrap_or(DEFAULT_TRANSFORM_CPU_MS as u64);
                        let memory_bytes = transform
                            .pointer("/limits/memory_bytes")
                            .and_then(Value::as_u64)
                            .unwrap_or(DEFAULT_TRANSFORM_MEMORY_BYTES as u64);
                        let output_bytes = transform
                            .pointer("/limits/output_bytes")
                            .and_then(Value::as_u64)
                            .unwrap_or(DEFAULT_TRANSFORM_OUTPUT_BYTES as u64);
                        let result_bound = usize::try_from(output_bytes).unwrap_or(usize::MAX);
                        // A panicking runner is a crashed worker, never a panic in the engine.
                        let request = TransformRequest {
                            source: Value::Object(arguments),
                            program,
                            cpu_ms,
                            memory_bytes,
                            output_bytes,
                        };
                        let reply = match tokio::task::spawn_blocking(move || runner.run(request))
                            .await
                        {
                            Ok(reply) => reply,
                            Err(error) => {
                                tracing::warn!(
                                    run_id = token.run_id(),
                                    step = %at.next_node,
                                    error = %error,
                                    "the transform runner panicked; the run fails as a crashed worker"
                                );
                                break 'step StepEnd::coded(
                                    "transform_worker_crashed",
                                    json!({}),
                                    started,
                                );
                            }
                        };
                        match reply {
                            // Keep only the declared fields, each of its declared type, before any checkpoint:
                            // a worker's result is outside data, checked here exactly like a tool's.
                            TransformReply::Result(value) => {
                                match declared_result(&value, &transform["result"], result_bound) {
                                    Some(result) => Some(StepDone::result(result)),
                                    None => {
                                        break 'step StepEnd::coded(
                                            "transform_result_invalid",
                                            json!({}),
                                            started,
                                        );
                                    }
                                }
                            }
                            TransformReply::Failed { code, message } => {
                                tracing::warn!(
                                    run_id = token.run_id(),
                                    step = %at.next_node,
                                    code = crate::ports::transform::failure_code(code),
                                    %message,
                                    "the transform worker failed"
                                );
                                break 'step StepEnd::coded(
                                    crate::ports::transform::failure_code(code),
                                    json!({}),
                                    started,
                                );
                            }
                        }
                    } else if let Some(decide) = located.step.get("decide") {
                        use crate::ports::models::{
                            DecideRequest, Decision, ModelError, OutputBounds,
                        };
                        let Some(models) = ports.models.as_deref() else {
                            break 'step StepEnd::ended(FinishOutcome::OutsideServiceUnavailable);
                        };
                        let model = located.step["model"].as_str().unwrap_or_default();
                        let arguments = match decide.get("arguments") {
                            Some(value) => value.as_object().and_then(|arguments| {
                                arguments
                                    .iter()
                                    .map(|(name, expression)| {
                                        Some((name.clone(), evaluate(expression, &reading.env())?))
                                    })
                                    .collect::<Option<Map<String, Value>>>()
                            }),
                            None => Some(Map::new()),
                        };
                        let Some(state) = arguments
                            .map(|args| Value::Object(args).to_string())
                            .filter(|data| data.len() <= MAX_AGENT_DATA_BYTES)
                        else {
                            break 'step StepEnd::ended(FinishOutcome::Failed);
                        };
                        let now = crate::run::clock_ms(clock.as_ref()).map_err(run_error)?;
                        if expires_at.saturating_sub(now) <= LEASE_MARGIN_MS + 60_000 {
                            expires_at = match store
                                .renew_claim(token.clone(), LEASE_MS, clock.clone())
                                .await
                            {
                                Ok(expiry) => expiry,
                                Err(RunError::StaleClaim) => {
                                    break 'step StepEnd::Left(Driven::Lost);
                                }
                                Err(error) => return Err(run_error(error)),
                            };
                        }
                        let now = crate::run::clock_ms(clock.as_ref()).map_err(run_error)?;
                        let elapsed = clock
                            .monotonic_now()
                            .checked_duration_since(started)
                            .unwrap_or_default();
                        let left = at
                            .remaining_ms
                            .saturating_sub(i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX));
                        let budget = 60_000_i64.min(left).min(
                            expires_at
                                .saturating_sub(now)
                                .saturating_sub(LEASE_MARGIN_MS),
                        );
                        if budget <= 0 {
                            break 'step StepEnd::ended(FinishOutcome::TimedOut);
                        }
                        let answers = &decide["answers"];
                        let Some(branches) = answers.as_object() else {
                            break 'step StepEnd::ended(FinishOutcome::Failed);
                        };
                        if !models.supports(model) {
                            break 'step StepEnd::ended(FinishOutcome::OutsideServiceUnavailable);
                        }
                        match store.pinned_at(
                            token.run_id().to_owned(),
                            token.owner().to_owned(),
                            token.stored_generation().map_err(run_error)?,
                            at.next_node.clone(),
                            at.iteration,
                            now,
                        )? {
                            Pinned::Stale => break 'step StepEnd::Left(Driven::Lost),
                            Pinned::CancelRequested => {
                                break 'step StepEnd::ended(FinishOutcome::Cancelled);
                            }
                            Pinned::PersonaPaused => break 'step StepEnd::Held,
                            Pinned::Withdrawn => {
                                break 'step StepEnd::ended(FinishOutcome::Revoked);
                            }
                            Pinned::Ready => {}
                        }
                        let names: Vec<String> = branches
                            .keys()
                            .filter(|name| name.as_str() != "unsure")
                            .cloned()
                            .collect();
                        let request = DecideRequest {
                            model: model.to_owned(),
                            question: decide["question"].as_str().unwrap_or_default().to_owned(),
                            state,
                            answers: names.clone(),
                            bounds: OutputBounds {
                                max_tokens: std::num::NonZeroU32::new(64).unwrap(),
                                max_bytes: std::num::NonZeroUsize::new(16 * 1024).unwrap(),
                            },
                            timeout: std::time::Duration::from_millis(budget as u64),
                        };
                        let call =
                            tokio::time::timeout(request.timeout, models.decide(request.clone()))
                                .await;
                        let call = match call {
                            Ok(call) => request.validate_decision(call),
                            Err(_) => {
                                break 'step StepEnd::ended(FinishOutcome::TimedOut);
                            }
                        };
                        let now = crate::run::clock_ms(clock.as_ref()).map_err(run_error)?;
                        match store.pinned_at(
                            token.run_id().to_owned(),
                            token.owner().to_owned(),
                            token.stored_generation().map_err(run_error)?,
                            at.next_node.clone(),
                            at.iteration,
                            now,
                        )? {
                            Pinned::Stale => break 'step StepEnd::Left(Driven::Lost),
                            Pinned::CancelRequested => {
                                break 'step StepEnd::ended(FinishOutcome::Cancelled);
                            }
                            Pinned::Withdrawn => {
                                break 'step StepEnd::ended(FinishOutcome::Revoked);
                            }
                            // A pause cuts no step being executed: the decision is kept.
                            Pinned::PersonaPaused | Pinned::Ready => {}
                        }
                        let name = match call.result {
                            Ok(Decision::Answer(index)) => &names[index],
                            Ok(Decision::Unsure) => "unsure",
                            Err(error) => {
                                tracing::warn!(run_id = token.run_id(), step = %at.next_node, ?error, "decision model failed");
                                let outcome = match error {
                                    ModelError::Timeout => FinishOutcome::TimedOut,
                                    ModelError::Unavailable => {
                                        FinishOutcome::OutsideServiceUnavailable
                                    }
                                    ModelError::InvalidResponse | ModelError::OutputTooLarge => {
                                        FinishOutcome::InvalidModelResponse
                                    }
                                };
                                let record = json!({"model":model,"usage":{"input_tokens":call.usage.input_tokens,"output_tokens":call.usage.output_tokens},"elapsed_ms":call.elapsed.as_millis().min(u128::from(u64::MAX)) as u64,"error":format!("{error:?}")}).to_string();
                                break 'step StepEnd::Ended(Ending::NoDecision {
                                    outcome,
                                    record,
                                    started,
                                });
                            }
                        };
                        next = blocks::first(&answers[name]).or(next);
                        Some(StepDone::result(
                            json!({"decision":name,"model":model,"usage":{"input_tokens":call.usage.input_tokens,"output_tokens":call.usage.output_tokens},"elapsed_ms":call.elapsed.as_millis().min(u128::from(u64::MAX)) as u64}),
                        ))
                    } else if let Some(loop_def) = located.step.get("loop") {
                        match evaluate(&loop_def["over"], &reading.env()) {
                            Some(Value::Array(mut items)) => {
                                let Some(max) = loop_def["max"]
                                    .as_u64()
                                    .and_then(|n| usize::try_from(n).ok())
                                    .filter(|n| (1..=100).contains(n))
                                else {
                                    break 'step StepEnd::ended(FinishOutcome::Failed);
                                };
                                items.truncate(max);
                                if !items.is_empty() {
                                    next = blocks::first(&loop_def["do"]);
                                }
                                next_iteration = 0;
                                Some(StepDone::result(json!({"items": items})))
                            }
                            _ => None,
                        }
                    } else if let Some(find_tasks) = located
                        .step
                        .pointer("/find_tasks")
                        .and_then(Value::as_object)
                    {
                        let criteria: Map<String, Value> = find_tasks
                            .iter()
                            .filter(|(name, _)| {
                                !["none", "one", "several"].contains(&name.as_str())
                            })
                            .map(|(name, value)| (name.clone(), value.clone()))
                            .collect();
                        let ids = match find_step(store, &Value::Object(criteria), &reading.env()) {
                            Ok(ids) => ids,
                            Err(FindFailure::WaitingForInvalid) => {
                                tracing::warn!(
                                    run_id = token.run_id(),
                                    step = %at.next_node,
                                    code = "task_waiting_for_invalid",
                                    "a routed find step's waiting_for is not usable text; nothing is read or chosen and the run fails there"
                                );
                                break 'step StepEnd::coded(
                                    "task_waiting_for_invalid",
                                    json!({}),
                                    started,
                                );
                            }
                            Err(FindFailure::Unusable(reason)) => {
                                tracing::warn!(
                                    run_id = token.run_id(),
                                    step = %at.next_node,
                                    %reason,
                                    "a routed find step's fields are unusable; the run fails there"
                                );
                                break 'step StepEnd::ended(FinishOutcome::Failed);
                            }
                        };
                        let outcome = match ids.as_slice() {
                            [] => "none",
                            [_] => "one",
                            _ => "several",
                        };
                        next = blocks::first(&located.step["find_tasks"][outcome]).or(next);
                        Some(StepDone::result(match ids.first() {
                            Some((task_id, revision)) if ids.len() == 1 => {
                                json!({"outcome": "one", "task_id": task_id, "revision": revision})
                            }
                            _ => json!({"outcome": outcome}),
                        }))
                    } else if let Some(find) = located.step.pointer("/task/find") {
                        let ids = match find_step(store, find, &reading.env()) {
                            Ok(ids) => ids,
                            Err(FindFailure::WaitingForInvalid) => {
                                tracing::warn!(
                                    run_id = token.run_id(),
                                    step = %at.next_node,
                                    code = "task_waiting_for_invalid",
                                    "a find step's waiting_for is not usable text; nothing is read or chosen and the run fails there"
                                );
                                break 'step StepEnd::coded(
                                    "task_waiting_for_invalid",
                                    json!({}),
                                    started,
                                );
                            }
                            Err(FindFailure::Unusable(reason)) => {
                                tracing::warn!(
                                    run_id = token.run_id(),
                                    step = %at.next_node,
                                    %reason,
                                    "a find step's fields are unusable; the run fails there"
                                );
                                break 'step StepEnd::ended(FinishOutcome::Failed);
                            }
                        };
                        match ids.first() {
                            None => {
                                tracing::warn!(
                                    run_id = token.run_id(),
                                    step = %at.next_node,
                                    code = "task_not_found",
                                    "no task matches the find step; nothing is created and the run fails there"
                                );
                                break 'step StepEnd::coded("task_not_found", json!({}), started);
                            }
                            Some((task_id, revision)) if ids.len() == 1 => Some(StepDone::result(
                                json!({"task_id": task_id, "revision": revision}),
                            )),
                            Some(_) => {
                                // Several candidates are never narrowed: the definition asked for one task
                                // and a read may not pick. The list goes with the name for the owner.
                                tracing::warn!(
                                    run_id = token.run_id(),
                                    step = %at.next_node,
                                    code = "task_ambiguous",
                                    matches = ids.len(),
                                    "several tasks match the find step; none is chosen and the run fails there"
                                );
                                break 'step StepEnd::coded(
                                    "task_ambiguous",
                                    json!({"candidates": ids.iter().map(|(id, _)| id).take(10).collect::<Vec<_>>(), "matches": ids.len()}),
                                    started,
                                );
                            }
                        }
                    } else if located.step.pointer("/task/create").is_some() {
                        match create_step(located.step, &reading, &origin, at.iteration) {
                            Ok(done) => done,
                            Err(code) => {
                                tracing::warn!(
                                    run_id = token.run_id(),
                                    step = %at.next_node,
                                    code,
                                    "a create step's field is not usable; nothing is created and the run fails there"
                                );
                                break 'step StepEnd::coded(code, json!({}), started);
                            }
                        }
                    } else if located.step.get("seen").is_some() {
                        match seen_step(located.step, &reading) {
                            Ok(done) => done,
                            Err(code) => {
                                tracing::warn!(
                                    run_id = token.run_id(),
                                    step = %at.next_node,
                                    code,
                                    "a seen step's key is empty or too long; nothing is remembered and the run fails there"
                                );
                                break 'step StepEnd::coded(code, json!({}), started);
                            }
                        }
                    } else {
                        match located.step.get("if") {
                            Some(expression) => match condition(expression, &reading.env()) {
                                Ok(value) => {
                                    let taken = blocks::branch(value);
                                    next = blocks::first(&located.step[taken]).or(next);
                                    Some(StepDone::result(
                                        json!({"condition": value, "branch": taken}),
                                    ))
                                }
                                Err(reason) => {
                                    tracing::warn!(
                                        run_id = token.run_id(),
                                        step = %at.next_node,
                                        %reason,
                                        "an if step's condition has no truth value; the run fails there"
                                    );
                                    None
                                }
                            },
                            None => execute(located.step, &reading, &origin),
                        }
                    };
                    StepEnd::of(done, next, next_iteration)
                }
            };
            let (done, next, next_iteration) = match reached {
                StepEnd::Done {
                    done,
                    next,
                    iteration,
                } => (done, next, iteration),
                StepEnd::Recorded(result) => {
                    reading.record(&definition, &at.next_node, at.iteration, &result);
                    run = match checkpoint::resume(store, &token, expires_at, clock.clone()).await {
                        Ok(run) => run,
                        Err(RunError::StaleClaim) => return Ok(Driven::Lost),
                        Err(error) => return Err(run_error(error)),
                    };
                    continue;
                }
                StepEnd::Ended(ending) => break 'run (at, ending),
                StepEnd::Held => return hold(store, &token, clock).await,
                StepEnd::Left(driven) => return Ok(driven),
            };
            let StepDone {
                result,
                outputs,
                task,
                task_update,
                seen,
            } = *done;
            let Some((next, next_iteration)) =
                loop_back(steps, loop_step, &at, &reading, next, next_iteration)
            else {
                break 'run (at, Ending::Outcome(FinishOutcome::Failed));
            };
            let next_node = next.unwrap_or(END_NODE).to_owned();
            let writes_task = task.is_some() || task_update.is_some();
            let committed = checkpoint::checkpoint(
                store,
                &mut run,
                &token,
                CompletedNode {
                    node_id: at.next_node.clone(),
                    result: result.to_string(),
                    next_node,
                    next_iteration,
                    outputs,
                    task,
                    task_update,
                    seen,
                },
                started,
                clock.clone(),
            )
            .await;
            match committed {
                Ok(result) => {
                    let value = serde_json::from_str::<Value>(&result).unwrap_or(Value::Null);
                    reading.record(&definition, &at.next_node, at.iteration, &value);
                    if writes_task && let Some(changed) = &ports.board_changed {
                        changed.notify_one();
                    }
                }
                Err(RunError::StaleClaim) => return Ok(Driven::Lost),
                Err(RunError::AllowanceExhausted) => {
                    run = match checkpoint::resume(store, &token, expires_at, clock.clone()).await {
                        Ok(run) => run,
                        Err(RunError::StaleClaim) => return Ok(Driven::Lost),
                        Err(error) => return Err(run_error(error)),
                    };
                    let at = position(&run)?;
                    break 'run (at, Ending::Outcome(FinishOutcome::TimedOut));
                }
                // The task was refused (already there, or against the task rules): the run kept its
                // position, which is read again under the fence before the run ends as failed.
                Err(RunError::TaskRefused) => {
                    run = match checkpoint::resume(store, &token, expires_at, clock.clone()).await {
                        Ok(run) => run,
                        Err(RunError::StaleClaim) => return Ok(Driven::Lost),
                        Err(error) => return Err(run_error(error)),
                    };
                    let at = position(&run)?;
                    break 'run (at, Ending::Outcome(FinishOutcome::Failed));
                }
                // An update the store refused leaves the task as it was and the run where it was.
                // The refusal's name is the run's last node result, so the owner reads which rule
                // stopped the step, not only that one did.
                Err(RunError::TaskUpdateRefused(refusal)) => {
                    run = match checkpoint::resume(store, &token, expires_at, clock.clone()).await {
                        Ok(run) => run,
                        Err(RunError::StaleClaim) => return Ok(Driven::Lost),
                        Err(error) => return Err(run_error(error)),
                    };
                    let at = position(&run)?;
                    tracing::warn!(
                        run_id = token.run_id(),
                        step = %at.next_node,
                        code = refusal.code(),
                        "a task step's update was refused; the task is unchanged and the run fails there"
                    );
                    break 'run (at, Ending::coded(refusal.code(), json!({}), started));
                }
                Err(error) => return Err(run_error(error)),
            }
        }
    };
    end(store, &token, &at, clock, ending, before_finish).await
}

/// Where a run goes after the step `at.next_node` committed with successor `next` and
/// `iteration`: a step inside a loop body whose successor is the loop step itself advances to
/// the next iteration (starting again at the body's first step), or leaves the loop after the
/// loop step with iteration 0. Anything else keeps `next` and the iteration. `None` when the
/// loop's checkpointed items are missing, which fails the run.
fn loop_back<'a>(
    steps: &'a Value,
    loop_step: Option<&'a Value>,
    at: &RunPosition,
    reading: &Reading,
    next: Option<&'a str>,
    iteration: u64,
) -> Option<(Option<&'a str>, u64)> {
    let Some(loop_step) = loop_step else {
        return Some((next, iteration));
    };
    if next != loop_step["id"].as_str()
        || !blocks::all(&loop_step["loop"]["do"])
            .iter()
            .any(|step| step["id"] == at.next_node)
    {
        return Some((next, iteration));
    }
    let items = reading.loop_items.as_ref()?;
    let next_iteration = iteration.saturating_add(1);
    if usize::try_from(next_iteration)
        .ok()
        .is_some_and(|i| i < items.len())
    {
        Some((blocks::first(&loop_step["loop"]["do"]), next_iteration))
    } else {
        let after = blocks::locate(steps, loop_step["id"].as_str().unwrap_or_default())
            .and_then(|located| located.then);
        Some((after, 0))
    }
}

/// End the run at `at` as `ending` says.
async fn end(
    store: &Store,
    token: &ClaimToken,
    at: &RunPosition,
    clock: Arc<dyn Clock>,
    ending: Ending,
    before_finish: Option<&BeforeFinish>,
) -> Result<Driven, EngineError> {
    match ending {
        Ending::Succeeded => {
            let succeeded = FinishOutcome::Succeeded;
            finish(store, token, succeeded, at, clock, before_finish).await
        }
        Ending::Outcome(outcome) => finish(store, token, outcome, at, clock, None).await,
        Ending::Coded {
            code,
            detail,
            started,
        } => finish_with_code(store, token, at, started, clock, &code, detail).await,
        Ending::NoDecision {
            outcome,
            record,
            started,
        } => finish_without_decision(store, token, at, started, clock, outcome, record).await,
    }
}

async fn finish_without_decision(
    store: &Store,
    token: &ClaimToken,
    at: &RunPosition,
    started: Instant,
    clock: Arc<dyn Clock>,
    outcome: FinishOutcome,
    record: String,
) -> Result<Driven, EngineError> {
    let elapsed = clock
        .monotonic_now()
        .checked_duration_since(started)
        .ok_or_else(|| run_error(RunError::InvalidClock))?;
    let elapsed_ms = i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX);
    match store
        .finish_run_with_result(
            token.clone(),
            outcome,
            (at.next_node.clone(), at.iteration),
            COORDINATOR.into(),
            clock,
            Some((
                record,
                elapsed_ms,
                at.remaining_ms.saturating_sub(elapsed_ms).max(0),
                None,
            )),
        )
        .await
    {
        Ok(()) => Ok(Driven::Finished),
        Err(RunError::StaleClaim | RunError::InvalidTransition) => Ok(Driven::Lost),
        Err(error) => Err(run_error(error)),
    }
}

/// End the run at the step it could not finish, recording why under a stable name in the run's
/// last node result: an owner reads which rule stopped the step, not only that one did.
async fn finish_with_code(
    store: &Store,
    token: &ClaimToken,
    at: &RunPosition,
    started: Instant,
    clock: Arc<dyn Clock>,
    code: &str,
    detail: Value,
) -> Result<Driven, EngineError> {
    let elapsed = clock
        .monotonic_now()
        .checked_duration_since(started)
        .unwrap_or_default();
    let elapsed_ms = i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX);
    let outcome = if code == UNFIT {
        FinishOutcome::OutsideServiceUnavailable
    } else {
        FinishOutcome::Failed
    };
    let failure_cause = if code == UNFIT {
        detail["reason"].as_str().map(str::to_owned)
    } else if code == "workflow_call_child_failed" {
        detail["run_id"].as_str().map(|run| {
            let state = detail["state"].as_str().unwrap_or("unknown");
            format!("child workflow run {run} ended {state}")
        })
    } else if code == "workflow_call_wait_expired" {
        detail["run_id"]
            .as_str()
            .map(|run| format!("{code}: child workflow run {run}"))
    } else if let Some(fault) = detail["fault"].as_str() {
        Some(format!("{code}: {fault}"))
    } else if detail.get("reason").is_some()
        || matches!(
            code,
            "workflow_call_output_mismatch" | "schedule_too_far" | "schedule_at_invalid"
        )
    {
        Some(code.to_owned())
    } else {
        None
    };
    let mut error = json!({"error": code});
    if let (Some(fields), Some(detail)) = (error.as_object_mut(), detail.as_object()) {
        fields.extend(detail.clone());
    }
    match store
        .finish_run_with_result(
            token.clone(),
            outcome,
            (at.next_node.clone(), at.iteration),
            COORDINATOR.into(),
            clock,
            Some((
                error.to_string(),
                elapsed_ms,
                at.remaining_ms.saturating_sub(elapsed_ms).max(0),
                failure_cause,
            )),
        )
        .await
    {
        Ok(()) => Ok(Driven::Finished),
        Err(RunError::StaleClaim | RunError::InvalidTransition) => Ok(Driven::Lost),
        Err(error) => Err(run_error(error)),
    }
}

async fn finish(
    store: &Store,
    token: &ClaimToken,
    outcome: FinishOutcome,
    position: &RunPosition,
    clock: Arc<dyn Clock>,
    before_finish: Option<&BeforeFinish>,
) -> Result<Driven, EngineError> {
    if let Some(hook) = before_finish
        && !hook(token.run_id())
    {
        return Ok(Driven::Stopped);
    }
    match store
        .finish_run(
            token.clone(),
            outcome,
            position.next_node.clone(),
            position.iteration,
            COORDINATOR.into(),
            clock,
        )
        .await
    {
        Ok(()) => Ok(Driven::Finished),
        Err(RunError::StaleClaim) => Ok(Driven::Lost),
        Err(error) => Err(run_error(error)),
    }
}

/// How one private replay run ended under the production driver.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReplayDriven {
    /// The driver finished the run (its final state is read from the store).
    Finished,
    /// The driver stopped before the step the hook declined, leaving the run claimed.
    Stopped,
    /// The claim was lost under the driver.
    Lost,
    /// The run parked on a card (the replay hook blocks ask steps before this).
    Waited,
}

/// Run one private replay run through the production driver with no host ports: the hook can
/// stop before steps the replay will not execute, and no tool, persona, model or transform is
/// ever called.
pub(crate) async fn replay_drive(
    store: &Store,
    claimed: ClaimedRun,
    clock: Arc<dyn Clock>,
    rules: &CardRules,
    before_step: &BeforeStep,
) -> Result<ReplayDriven, EngineError> {
    simulated_drive(
        store,
        claimed,
        clock,
        HostPorts {
            canned: Some(Arc::new(CannedSteps {
                stops_at_lists: true,
                ..CannedSteps::default()
            })),
            ..HostPorts::default()
        },
        rules,
        before_step,
    )
    .await
}

/// Run one private run through the production driver with the given ports: a test-case run
/// passes canned ports, so every external step is answered from its fixture.
pub(crate) async fn simulated_drive(
    store: &Store,
    claimed: ClaimedRun,
    clock: Arc<dyn Clock>,
    ports: HostPorts,
    rules: &CardRules,
    before_step: &BeforeStep,
) -> Result<ReplayDriven, EngineError> {
    match drive(
        store,
        claimed,
        clock,
        &ports,
        rules,
        None,
        Some(before_step),
    )
    .await?
    {
        Driven::Finished => Ok(ReplayDriven::Finished),
        Driven::Stopped => Ok(ReplayDriven::Stopped),
        Driven::Lost => Ok(ReplayDriven::Lost),
        Driven::Waited => Ok(ReplayDriven::Waited),
    }
}

/// What a tool step needs besides the run: the step's `tool` object, where the run goes after
/// it (node and iteration), the workflow's persona and when the claim expires.
struct ToolCall<'a> {
    tool: &'a Value,
    next_node: String,
    next_iteration: i64,
    persona: &'a str,
    expires_at: i64,
}

/// How a tool step ended.
enum ToolStep {
    /// The answer's declared fields, committed with the run's next position.
    Committed(Value),
    /// Nothing usable: the run fails at the step, as `Revoked` when the call was withheld (the
    /// version's right, the persona's grant or a permission rule), `OutsideServiceUnavailable`
    /// when the tool could not be reached, and `Failed` otherwise (an argument, an error answer,
    /// an answer without the declared result). The first two leave the workflow's failure
    /// streak alone.
    Failed(FinishOutcome),
    /// The answer's text is not one the step declared: the run fails at the step with this code
    /// in its path, so the owner reads why.
    Code(&'static str),
    /// The outcome is unknown: the run was stopped with an incident; the call is never resent.
    Stopped,
    /// The workflow's persona was paused before anything was recorded or sent.
    Held,
    /// The claim was lost under the driver.
    Lost,
    /// An extension no longer offers its tool as the step expects it: why, in the owner's words.
    Unfit(String),
}

/// The code of a run that ends because an extension no longer fits one of its steps: its cause
/// is the sentence the owner reads. It does not count towards the failures that stop a workflow,
/// which runs again once the extension fits, or once it is revised.
const UNFIT: &str = "extension_unfit";

/// Time kept between a call's deadline and the claim's expiry, so the second commit lands
/// while the claim still holds.
const LEASE_MARGIN_MS: i64 = 5_000;

/// The most runs one drain drives at once.
const DRIVEN_AT_ONCE: usize = 4;
/// How often a drain waiting on its runs looks for another to take.
const LOOK_AGAIN: std::time::Duration = std::time::Duration::from_millis(250);

/// The most a step's stored result takes, serialised.
const MAX_TOOL_RESULT_BYTES: usize = 64 * 1024;

/// Why an answer that came back gives the step nothing: what is recorded on its call, and the
/// code shown in the run's path, when there is one.
struct Unusable {
    code: Option<&'static str>,
    reason: &'static str,
}

const fn unusable(reason: &'static str) -> Unusable {
    Unusable { code: None, reason }
}

/// The declared fields of a structured answer.
fn structured_answer(answer: ToolAnswer, declared: &Value) -> Result<Value, Unusable> {
    if answer.is_error {
        return Err(unusable("the tool answered with an error"));
    }
    let Some(structured) = answer.structured else {
        return Err(unusable("the answer holds no structured content"));
    };
    declared_result(&structured, declared, MAX_TOOL_RESULT_BYTES)
        .ok_or(unusable("the answer does not hold the declared result"))
}

/// The bounded text of an answer, as `declared` keeps it: whole, or cut at a character and
/// marked `truncated`. The text is outside data and is stored as a string whatever it holds.
fn text_answer(answer: TextAnswer, declared: &Value) -> Result<Value, Unusable> {
    if answer.is_error {
        return Err(unusable("the tool answered with an error"));
    }
    let Some(mut text) = answer.text else {
        return Err(Unusable {
            code: Some("tool_text_missing"),
            reason: "the answer holds no text",
        });
    };
    const TOO_LONG: Unusable = Unusable {
        code: Some("tool_text_too_long"),
        reason: "the answer's text is longer than declared",
    };
    let max = declared["max_bytes"]
        .as_u64()
        .and_then(|max| usize::try_from(max).ok())
        .unwrap_or(0);
    let truncated = answer.cut || text.len() > max;
    if truncated && declared["too_long"] != "truncate" {
        return Err(TOO_LONG);
    }
    text.truncate(text.floor_char_boundary(max));
    let kept = json!({"text": text, "truncated": truncated});
    if kept.to_string().len() > MAX_TOOL_RESULT_BYTES {
        return Err(TOO_LONG);
    }
    Ok(kept)
}

/// `outcome` with its answer read by `read`; a call that gave none stays as it is.
fn read_answer<T>(
    outcome: EffectOutcome<T, ToolFailure>,
    read: impl FnOnce(T) -> Result<Value, Unusable>,
) -> EffectOutcome<Result<Value, Unusable>, ToolFailure> {
    match outcome {
        EffectOutcome::Succeeded(answer) => EffectOutcome::Succeeded(read(answer)),
        EffectOutcome::Failed(failure) => EffectOutcome::Failed(failure),
        EffectOutcome::InDoubt => EffectOutcome::InDoubt,
    }
}

/// Run one tool step: evaluate its arguments, record the call as dispatching under the run's
/// claim and the version's right (the permit), call the host outside any transaction within
/// the run's allowance and the claim's lease, then record what it came to, once.
async fn call_tool(
    store: &Store,
    token: &ClaimToken,
    at: &RunPosition,
    call: ToolCall<'_>,
    reading: &Reading,
    tools: Option<&dyn PersonaTools>,
    clock: Arc<dyn Clock>,
) -> Result<ToolStep, EngineError> {
    let refuse = |outcome: FinishOutcome, reason: &str| {
        tracing::warn!(
            run_id = token.run_id(),
            step = %at.next_node,
            reason,
            "the tool step fails before any call"
        );
        Ok(ToolStep::Failed(outcome))
    };
    let Some(tools) = tools else {
        return refuse(
            FinishOutcome::OutsideServiceUnavailable,
            "the host gave no tools",
        );
    };
    let env = reading.env();
    let arguments = call.tool["arguments"].as_object().and_then(|arguments| {
        arguments
            .iter()
            .map(|(name, expression)| Some((name.clone(), evaluate(expression, &env)?)))
            .collect::<Option<Map<String, Value>>>()
    });
    let Some(arguments) = arguments else {
        return refuse(FinishOutcome::Failed, "an argument does not evaluate");
    };
    if let Some(reason) = tools.unfit(call.tool) {
        return Ok(ToolStep::Unfit(reason));
    }
    let now = crate::run::clock_ms(clock.as_ref()).map_err(run_error)?;
    let budget = at.remaining_ms.min(
        call.expires_at
            .saturating_sub(now)
            .saturating_sub(LEASE_MARGIN_MS),
    );
    let Some(budget) = u64::try_from(budget).ok().filter(|ms| *ms > 0) else {
        return refuse(
            FinishOutcome::Failed,
            "no time is left in the run's allowance or the claim's lease",
        );
    };
    let native = call.tool.get("native").and_then(Value::as_str);
    let (server, name) = match native {
        Some(name) => (NATIVE_SERVER, name),
        None => (
            call.tool["server"].as_str().unwrap_or_default(),
            call.tool["name"].as_str().unwrap_or_default(),
        ),
    };
    let effect_id = crate::ids::tool_effect(token.run_id(), &at.next_node, at.iteration);
    let extension = server.starts_with(WORKFLOW_SERVER);
    let class = match (native, extension) {
        (Some(_), _) => "read",
        (None, false) => "non_idempotent",
        (None, true) if call.tool["access"] == "read" => "read",
        (None, true) => "idempotent",
    };
    let dispatch = ToolDispatch {
        class,
        token: token.clone(),
        effect_id: effect_id.clone(),
        node_id: at.next_node.clone(),
        iteration: at.iteration,
        tool: match native {
            Some(name) => ToolTarget::Native(name.to_owned()),
            None => ToolTarget::Mcp(format!("{server}/{name}")),
        },
    };
    let permit = match store.begin_tool_effect(dispatch, clock.clone()).await {
        Ok(Ok(permit)) => permit,
        Ok(Err(DispatchRefusal::Cancelled)) => {
            return refuse(FinishOutcome::Cancelled, "the owner cancelled the run");
        }
        // Said by the transaction that would have recorded the call, after every other refusal.
        Ok(Err(DispatchRefusal::Withdrawn("the workflow's persona is paused"))) => {
            return Ok(ToolStep::Held);
        }
        Ok(Err(DispatchRefusal::Withdrawn(reason))) => {
            return refuse(FinishOutcome::Revoked, reason);
        }
        Ok(Err(DispatchRefusal::Attempted)) => {
            return refuse(
                FinishOutcome::Failed,
                "this step's call was already attempted",
            );
        }
        Err(RunError::StaleClaim) => return Ok(ToolStep::Lost),
        Err(error) => return Err(run_error(error)),
    };
    let timeout = std::time::Duration::from_millis(budget);
    let request = ToolRequest {
        persona: call.persona.to_owned(),
        requester: token.run_id().to_owned(),
        server: server.to_owned(),
        name: name.to_owned(),
        step: extension.then(|| call.tool.clone()),
        arguments,
        timeout,
    };
    let started = clock.monotonic_now();
    // The host gives up at `timeout`; this bound only covers a host that does not.
    let bound = timeout + std::time::Duration::from_millis(1_000);
    let outcome = match call.tool.get("text") {
        Some(declared) => read_answer(
            tokio::time::timeout(bound, tools.perform_text(permit, request))
                .await
                .unwrap_or(EffectOutcome::InDoubt),
            |answer| text_answer(answer, declared),
        ),
        None => read_answer(
            tokio::time::timeout(
                bound,
                crate::steps::actions::execute_tool(tools, permit, request),
            )
            .await
            .unwrap_or(EffectOutcome::InDoubt),
            |answer| structured_answer(answer, &call.tool["result"]),
        ),
    };
    let elapsed = clock
        .monotonic_now()
        .checked_duration_since(started)
        .unwrap_or_default();
    let mut committed = None;
    let mut failed = FinishOutcome::Failed;
    let mut code = None;
    let mut unfit = None;
    let settlement = match outcome {
        EffectOutcome::Succeeded(Ok(result)) => {
            let settlement = ToolSettlement::Sent {
                outcome: if call.tool.get("text").is_some() && result["truncated"] == true {
                    TEXT_TRUNCATED
                } else {
                    "answered"
                },
                result: result.to_string(),
                next_node: call.next_node,
                next_iteration: call.next_iteration,
                elapsed,
            };
            committed = Some(result);
            settlement
        }
        EffectOutcome::Succeeded(Err(unusable)) => {
            code = unusable.code;
            ToolSettlement::Unusable(unusable.reason.into())
        }
        EffectOutcome::Failed(ToolFailure::Refused(reason)) => {
            failed = FinishOutcome::Revoked;
            ToolSettlement::Refused(reason)
        }
        EffectOutcome::Failed(ToolFailure::NeedsRule(rule)) => {
            failed = FinishOutcome::Revoked;
            ToolSettlement::Refused(format!("{NEEDS_RULE}{rule}"))
        }
        EffectOutcome::Failed(ToolFailure::Unavailable(reason)) => {
            failed = FinishOutcome::OutsideServiceUnavailable;
            ToolSettlement::Refused(reason)
        }
        EffectOutcome::Failed(ToolFailure::NoAnswer(reason)) => {
            failed = FinishOutcome::OutsideServiceUnavailable;
            ToolSettlement::Failed(reason)
        }
        EffectOutcome::Failed(ToolFailure::Invalid(reason)) => ToolSettlement::Refused(reason),
        EffectOutcome::Failed(ToolFailure::Unfit(reason)) => {
            unfit = Some(reason.clone());
            ToolSettlement::Refused(reason)
        }
        EffectOutcome::Failed(ToolFailure::Rejected(code)) => {
            ToolSettlement::Failed(format!("the server rejected the call (JSON-RPC {code})"))
        }
        // A native tool a step may call only reads: without an answer nothing is in doubt.
        EffectOutcome::InDoubt if native.is_some() => {
            failed = FinishOutcome::OutsideServiceUnavailable;
            ToolSettlement::Failed("the native tool gave no answer in time".into())
        }
        // Nothing left Bosco, and the step is never resent: nothing to ask the owner about.
        EffectOutcome::InDoubt if extension => {
            ToolSettlement::Failed("the extension gave no answer in time".into())
        }
        EffectOutcome::InDoubt => ToolSettlement::Unknown {
            reason: "MCP tool call outcome unknown; it is never sent again".into(),
            coordinator: COORDINATOR.into(),
        },
    };
    let stopped = matches!(settlement, ToolSettlement::Unknown { .. });
    match store
        .settle_tool(token.clone(), effect_id, settlement, clock)
        .await
    {
        Ok(()) => {}
        Err(RunError::StaleClaim) => return Ok(ToolStep::Lost),
        Err(error) => return Err(run_error(error)),
    }
    if let Some(reason) = unfit {
        return Ok(ToolStep::Unfit(reason));
    }
    Ok(match committed {
        Some(result) => ToolStep::Committed(result),
        None if stopped => ToolStep::Stopped,
        None => {
            tracing::warn!(
                run_id = token.run_id(),
                step = %at.next_node,
                "the tool call did not give a usable answer; the run fails at its step"
            );
            code.map_or(ToolStep::Failed(failed), ToolStep::Code)
        }
    })
}

/// What an agent step needs besides the run: the step's `agent` object, the workflow's persona
/// and when the claim expires.
struct AgentTurn<'a> {
    agent: &'a Value,
    persona: &'a str,
    expires_at: &'a mut i64,
}

/// How an agent step ended.
enum AgentStep {
    /// No object of its answers is the declared result; why, in the owner's words.
    Mismatch(String),
    /// The persona's finished answer, to commit with the run's next position.
    Answered(Value),
    Code(&'static str),
    /// No answer: the run ends at the step, as `OutsideServiceUnavailable` when the persona
    /// cannot be reached, `Revoked` when the workflow no longer runs at this version or a
    /// pause refused a call after one that may have acted, `Cancelled` when the owner cancelled
    /// the run, `TimedOut` when the step's deadline passed, `Failed` otherwise.
    Failed(FinishOutcome),
    /// The claim was lost, or the turn was cut off: the run is left to its next claim, and its
    /// turn, which did nothing, runs again then.
    Lost,
    /// The persona was paused before the turn, or the pause refused a call of a turn that only
    /// read: the turn runs again at the resume.
    Held,
}

/// The most bytes an agent step's projected data may take, serialised.
const MAX_AGENT_DATA_BYTES: usize = 16 * 1024;

/// The most bytes an agent's answer may take.
const MAX_AGENT_ANSWER_BYTES: usize = 16 * 1024;

/// Run one agent step: project its arguments, check that the persona is served and that the
/// run still holds its claim at its pinned version, then ask the persona once, within the
/// step's timeout, the run's allowance and the claim's lease. Nothing is stored here: the
/// answer is committed by the run's ordinary checkpoint.
async fn ask_agent(
    store: &Store,
    token: &ClaimToken,
    at: &RunPosition,
    turn: AgentTurn<'_>,
    reading: &Reading,
    agents: Option<&dyn PersonaAgents>,
    clock: Arc<dyn Clock>,
) -> Result<AgentStep, EngineError> {
    let tools: Vec<String> = turn.agent["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    let max_turns = turn.agent["max_turns"]
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(1);
    let result = turn.agent.get("result");
    let bounded = !tools.is_empty() || max_turns > 1 || result.is_some();
    if bounded {
        let unknown = store.agent_calls(
            token.run_id().to_owned(),
            at.next_node.clone(),
            at.iteration,
            true,
        )?;
        if let Some(seq) = unknown {
            return Ok(AgentStep::Failed(FinishOutcome::AgentEffectUnknown(seq)));
        }
    }
    let fail = |outcome: FinishOutcome, reason: &str| {
        tracing::warn!(
            run_id = token.run_id(),
            step = %at.next_node,
            reason,
            "the agent step gives no answer"
        );
        Ok(AgentStep::Failed(outcome))
    };
    let Some(agents) = agents else {
        return fail(
            FinishOutcome::OutsideServiceUnavailable,
            "the host gave no personas",
        );
    };
    if !agents.serves(turn.persona) {
        return fail(
            FinishOutcome::OutsideServiceUnavailable,
            "the workflow's persona is not served now",
        );
    }
    let env = reading.env();
    let arguments = turn.agent["arguments"].as_object().and_then(|arguments| {
        arguments
            .iter()
            .map(|(name, expression)| Some((name.clone(), evaluate(expression, &env)?)))
            .collect::<Option<Map<String, Value>>>()
    });
    let Some(arguments) = arguments else {
        return fail(FinishOutcome::Failed, "an argument does not evaluate");
    };
    let data = Value::Object(arguments).to_string();
    if data.len() > MAX_AGENT_DATA_BYTES {
        return fail(FinishOutcome::Failed, "the projected data is too large");
    }
    let now = crate::run::clock_ms(clock.as_ref()).map_err(run_error)?;
    let step_ms = turn.agent["timeout_s"]
        .as_i64()
        .unwrap_or(0)
        .saturating_mul(1_000);
    if bounded
        && step_ms.min(at.remaining_ms)
            > turn
                .expires_at
                .saturating_sub(now)
                .saturating_sub(LEASE_MARGIN_MS)
    {
        match store
            .renew_claim(
                token.clone(),
                step_ms.min(at.remaining_ms).saturating_add(LEASE_MARGIN_MS),
                clock.clone(),
            )
            .await
        {
            Ok(expiry) => *turn.expires_at = expiry,
            Err(RunError::StaleClaim) => return Ok(AgentStep::Lost),
            Err(error) => return Err(run_error(error)),
        }
    }
    let budget = step_ms.min(at.remaining_ms).min(
        turn.expires_at
            .saturating_sub(now)
            .saturating_sub(LEASE_MARGIN_MS),
    );
    let Some(budget) = u64::try_from(budget).ok().filter(|ms| *ms > 0) else {
        return fail(
            FinishOutcome::TimedOut,
            "no time is left in the run's allowance or the claim's lease",
        );
    };
    // One deadline for everything from here: the checks below, the host's preparation and the
    // model's answer. An answer after it is never taken.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(budget);
    let generation = token.stored_generation().map_err(run_error)?;
    match store.pinned_at(
        token.run_id().to_owned(),
        token.owner().to_owned(),
        generation,
        at.next_node.clone(),
        at.iteration,
        now,
    )? {
        Pinned::Stale => return Ok(AgentStep::Lost),
        Pinned::CancelRequested => {
            return fail(FinishOutcome::Cancelled, "the owner cancelled the run");
        }
        Pinned::Withdrawn => {
            return fail(
                FinishOutcome::Revoked,
                "the workflow is no longer enabled at this run's version",
            );
        }
        Pinned::PersonaPaused => return Ok(AgentStep::Held),
        Pinned::Ready => {}
    }
    let timeout = deadline.saturating_duration_since(tokio::time::Instant::now());
    if timeout.is_zero() {
        return fail(FinishOutcome::TimedOut, "the step's deadline passed");
    }
    let request = AgentRequest {
        persona: turn.persona.to_owned(),
        goal: format!(
            "{}{}",
            turn.agent["goal"].as_str().unwrap_or_default(),
            result.map(answer::instruction).unwrap_or_default()
        ),
        data,
        max_output_tokens: turn.agent["max_output_tokens"].as_u64().unwrap_or(1),
        max_answer_bytes: MAX_AGENT_ANSWER_BYTES,
        timeout,
    };
    // The host gives up at the same deadline; this bound holds a host that does not to it.
    let journal = bounded.then(|| {
        Arc::new(Journal {
            store: store.clone(),
            token: token.clone(),
            step: at.next_node.clone(),
            iteration: at.iteration,
            clock: clock.clone(),
            active: Default::default(),
            refusal: Default::default(),
            result: result.map(|schema| (schema.clone(), MAX_AGENT_ANSWER_BYTES)),
        })
    });
    let future = if let Some(journal) = &journal {
        agents.run_bounded(BoundedAgentRequest {
            turn: request,
            run_id: token.run_id().to_owned(),
            step_id: at.next_node.clone(),
            tools,
            max_turns,
            observer: journal.clone(),
        })
    } else {
        agents.run(request)
    };
    let answer = tokio::time::timeout_at(deadline, future)
        .await
        .unwrap_or(Err(AgentFailure::TimedOut));
    if let Some(reason) = journal.as_ref().and_then(|j| j.refusal.lock().ok()?.take()) {
        // The journal refuses a call for a pause as for a withdrawn version. The run being still
        // allowed at its version, it was a pause, lifted since or not: the turn may run again
        // unless one of its calls may have acted.
        if matches!(reason, Pinned::Withdrawn | Pinned::PersonaPaused)
            && matches!(
                store.pinned_at(
                    token.run_id().to_owned(),
                    token.owner().to_owned(),
                    generation,
                    at.next_node.clone(),
                    at.iteration,
                    crate::run::clock_ms(clock.as_ref()).map_err(run_error)?,
                )?,
                Pinned::PersonaPaused | Pinned::Ready
            )
            && store
                .agent_calls(
                    token.run_id().to_owned(),
                    at.next_node.clone(),
                    at.iteration,
                    true,
                )?
                .is_none()
        {
            return Ok(AgentStep::Held);
        }
        return match reason {
            Pinned::CancelRequested => {
                fail(FinishOutcome::Cancelled, "the owner cancelled the run")
            }
            Pinned::Withdrawn | Pinned::PersonaPaused => {
                fail(FinishOutcome::Revoked, "the workflow grant was withdrawn")
            }
            _ => Ok(AgentStep::Lost),
        };
    }
    if answer == Err(AgentFailure::Cancelled) {
        return Ok(AgentStep::Lost);
    }
    if bounded {
        let unknown = store.agent_calls(
            token.run_id().to_owned(),
            at.next_node.clone(),
            at.iteration,
            false,
        )?;
        if unknown.is_some() {
            return Ok(AgentStep::Failed(FinishOutcome::Failed));
        }
    }
    match (answer, result) {
        (Ok(answer), Some(schema)) => Ok(
            match answer::read(&answer, schema, MAX_AGENT_ANSWER_BYTES) {
                Ok(result) => AgentStep::Answered(json!({"result":result})),
                Err(fault) => AgentStep::Mismatch(fault.words()),
            },
        ),
        (Ok(answer), None)
            if !answer.trim().is_empty() && answer.len() <= MAX_AGENT_ANSWER_BYTES =>
        {
            Ok(AgentStep::Answered(json!({"answer":answer})))
        }
        (Ok(_), None) => fail(FinishOutcome::Failed, "the answer is blank or too long"),
        (Err(AgentFailure::Unavailable), _) => fail(
            FinishOutcome::OutsideServiceUnavailable,
            "the persona cannot be reached",
        ),
        (Err(AgentFailure::Cancelled), _) => Ok(AgentStep::Lost),
        (Err(AgentFailure::TimedOut), _) => {
            fail(FinishOutcome::TimedOut, "the step's deadline passed")
        }
        (Err(AgentFailure::TurnLimitReached), _) => Ok(AgentStep::Code("agent_turn_limit")),
        (Err(AgentFailure::OutputLimit), _) => Ok(AgentStep::Code("agent_output_limit")),
        (Err(AgentFailure::AnswerOutOfBounds), Some(_)) => {
            Ok(AgentStep::Code("agent_result_mismatch"))
        }
        (Err(AgentFailure::AnswerOutOfBounds), None) => {
            fail(FinishOutcome::Failed, "the answer is blank or too long")
        }
        (Err(AgentFailure::Rejected(reason)), _) => fail(FinishOutcome::Failed, reason),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Given a declared result shape with three nested containers and an answer carrying an
    //   undeclared token and secret, a missing required object, wrong types, or invalid JSON kinds
    // When each answer is projected onto the declared shape at its exact size bound and one byte
    //   less, and primitive answers are projected as `number` and `integer`
    // Then the projection drops undeclared properties before the size check, refuses every
    //   malformed answer, and preserves primitive JSON text exactly
    #[test]
    fn declared_result_projects_nested_objects_bounds_the_projection_and_keeps_primitives() {
        let shape = json!({"x": {"type": "array", "items": {
            "type": "object", "required": ["a"],
            "properties": {"a": {"type": "object", "properties": {"b": {"type": "integer"}}}}
        }}});
        let raw = json!({"x": [{
            "token": "z".repeat(70_000),
            "a": {"b": 0, "secret": 1}
        }]});
        let want = json!({"x": [{"a": {"b": 0}}]});
        let size = want.to_string().len();
        assert_eq!(declared_result(&raw, &shape, size), Some(want));
        assert_eq!(declared_result(&raw, &shape, size - 1), None);
        for value in [
            json!(null),
            json!([null]),
            json!([{}]),
            json!([{"a": null}]),
            json!([{"a": {"b": false}}]),
        ] {
            assert_eq!(declared_result(&json!({"x": value}), &shape, 65_536), None);
        }
        for value in [json!(12), json!(12.0), json!(12.5)] {
            let raw = json!({"x": value.clone()});
            for kind in ["number", "integer"] {
                let result = declared_result(&raw, &json!({"x": {"type": kind}}), 65_536);
                let expected = (kind == "number" || value.is_i64()).then(|| raw.to_string());
                assert_eq!(result.map(|kept| kept.to_string()), expected);
            }
        }
    }

    // Given one claimed run per code a step can end its run with, and the detail that goes with it
    // When each run is ended under that code
    // Then the run is failed, and its cause, its path's record and what it counts towards the
    //   workflow's failure streak are exactly what the owner read before
    #[tokio::test]
    #[allow(clippy::disallowed_types)] // reads back what was written, beside the store
    async fn each_failure_code_writes_its_cause_record_and_streak() {
        use crate::test_support::clock::ControlledClock;

        // (code, detail, record, cause, streak): the cause `failure` and the streak 1 are those
        // of a plain failure, the streak 0 that of a run not counted against its workflow.
        let mut rows: Vec<(&str, Value, String, String, i64)> = Vec::new();
        let mut row = |code, detail, record: &str, cause: &str, streak| {
            rows.push((code, detail, record.to_owned(), cause.to_owned(), streak));
        };
        row(
            "extension_unfit",
            json!({"reason": "Le courrier n'offre plus « lire »."}),
            r#"{"error":"extension_unfit","reason":"Le courrier n'offre plus « lire »."}"#,
            "Le courrier n'offre plus « lire ».",
            0,
        );
        // The code is its own reason and cause.
        for code in [
            "tool_text_missing",
            "tool_text_too_long",
            "agent_result_mismatch",
            "agent_turn_limit",
            "agent_output_limit",
            "choose_unshowable",
            "choose_too_many",
            "choose_no_title",
            "choose_too_large",
            "choose_fixture_unlisted",
        ] {
            let record = format!(r#"{{"error":"{code}","reason":"{code}"}}"#);
            row(code, json!({"reason": code}), &record, code, 1);
        }
        row(
            "agent_result_mismatch",
            json!({"reason": "agent_result_mismatch", "fault": "no object"}),
            r#"{"error":"agent_result_mismatch","fault":"no object","reason":"agent_result_mismatch"}"#,
            "agent_result_mismatch: no object",
            1,
        );
        for code in ["schedule_too_far", "schedule_at_invalid"] {
            row(
                code,
                json!({}),
                &format!(r#"{{"error":"{code}"}}"#),
                code,
                1,
            );
        }
        row(
            "workflow_call_wait_expired",
            json!({"run_id": "c1"}),
            r#"{"error":"workflow_call_wait_expired","run_id":"c1"}"#,
            "workflow_call_wait_expired: child workflow run c1",
            1,
        );
        row(
            "workflow_call_child_failed",
            json!({"run_id": "c1", "state": "timed_out", "cause": "timeout"}),
            r#"{"cause":"timeout","error":"workflow_call_child_failed","run_id":"c1","state":"timed_out"}"#,
            "child workflow run c1 ended timed_out",
            1,
        );
        row(
            "workflow_call_output_mismatch",
            json!({"run_id": "c1"}),
            r#"{"error":"workflow_call_output_mismatch","run_id":"c1"}"#,
            "workflow_call_output_mismatch",
            1,
        );
        // A refused call: the code is the reason's first word, and so is the cause.
        for (code, reason) in [
            ("invalid_request", "invalid_request"),
            ("unavailable", "unavailable"),
            ("workflow_call_cycle", "workflow_call_cycle"),
            (
                "workflow_call_depth_exceeded",
                "workflow_call_depth_exceeded",
            ),
            ("invalid_input", "invalid_input: arguments"),
            ("invalid_input", "invalid_input: arguments too large"),
            (
                "invalid_input",
                "invalid_input: input at `/a`: unknown field",
            ),
            ("unknown_workflow", "unknown_workflow"),
            ("no_active_version", "no_active_version"),
            ("workflow_not_enabled", "workflow_not_enabled"),
            ("workflow_paused", "workflow_paused"),
            ("persona_paused", "persona_paused"),
            ("persona_unavailable", "persona_unavailable"),
            ("not_callable", "not_callable"),
            ("unauthorized", "unauthorized"),
            ("runs_per_day_reached", "runs_per_day_reached"),
        ] {
            let record = format!(r#"{{"error":"{code}","reason":"{reason}"}}"#);
            row(code, json!({"reason": reason}), &record, code, 1);
        }
        // Named in the path only: the run's cause stays a plain failure.
        for code in [
            "invalid_workflow_call_arguments",
            "workflow_call_missing",
            "workflow_call_conflict",
            "transform_unavailable",
            "transform_invalid_task",
            "transform_error",
            "transform_time_limit",
            "transform_memory_limit",
            "transform_output_limit",
            "transform_worker_crashed",
            "transform_result_invalid",
            "task_waiting_for_invalid",
            "task_after_invalid",
            "task_not_found",
            "seen_key_invalid",
            "task_revision_changed",
            "task_revision_exhausted",
            "task_transition_refused",
        ] {
            let record = format!(r#"{{"error":"{code}"}}"#);
            row(code, json!({}), &record, "failure", 1);
        }
        row(
            "task_ambiguous",
            json!({"candidates": ["t1", "t2"], "matches": 2}),
            r#"{"candidates":["t1","t2"],"error":"task_ambiguous","matches":2}"#,
            "failure",
            1,
        );

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("codes.db");
        let store = Store::open(&path).unwrap();
        for index in 0..rows.len() {
            store
                .execute_batch_for_test(format!(
                    "INSERT INTO definition_version VALUES ('workflow','w{index}',1,'fixture','{{}}');
                     INSERT INTO workflow(id,mode,state,active_version) VALUES ('w{index}','parallel','enabled',1);
                     INSERT INTO run(id,workflow_id,definition_version,state,admission_sequence,
                         claim_owner,claim_generation,claim_expiry,next_node,remaining_allowance_ms)
                     VALUES ('r{index}','w{index}',1,'running',{index}+1,'o',1,100000,'s',50);"
                ))
                .await;
        }
        let clock = Arc::new(ControlledClock::new(
            std::time::UNIX_EPOCH + std::time::Duration::from_millis(10),
        ));
        let at = RunPosition {
            next_node: "s".into(),
            iteration: 0,
            remaining_ms: 50,
        };
        let reader = rusqlite::Connection::open(&path).unwrap();
        for (index, (code, detail, record, cause, streak)) in rows.into_iter().enumerate() {
            let token = ClaimToken::new(format!("r{index}"), "o".into(), 1).unwrap();
            let started = clock.monotonic_now();
            let driven =
                finish_with_code(&store, &token, &at, started, clock.clone(), code, detail)
                    .await
                    .unwrap();
            assert!(matches!(driven, Driven::Finished), "{code}");
            let written: (String, String, String, i64) = reader
                .query_row(
                    "SELECT r.state, r.failure_cause, n.result, w.failure_streak FROM run r
                     JOIN node_result n ON n.run_id=r.id JOIN workflow w ON w.id=r.workflow_id
                     WHERE r.id=?1",
                    [format!("r{index}")],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .unwrap();
            assert_eq!(written, ("failed".into(), cause, record, streak), "{code}");
        }
    }
}
