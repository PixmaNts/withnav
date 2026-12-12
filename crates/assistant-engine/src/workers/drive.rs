//! Drive queued runs of supported work to their end: the runs of events admitted from the
//! demonstration source, from the owner's notes ([`crate::notes`]) and from the mail intake's
//! invoices ([`crate::mail_events`]), whose pinned definitions
//! use only `output` and `task` steps.
//!
//! Each run goes through the store's real operations: a claim fences it (and binds its entry
//! step), each step's result, declared outputs and task commit with the next position in one
//! checkpoint, and `finish_run` ends it. Runs are driven one after the other when the engine is
//! asked to ([`drain`]): at `assistant serve` start, after a demonstration invoice is admitted,
//! and while seeding a demo home. There is no background scheduler.
//!
//! A process that stops mid-run leaves its claim behind. Until the claim's lease expires, a later
//! drain leaves that run alone (another process may still be driving it); once expired, the run
//! is queued again and resumed from its last committed step, so a committed task is never
//! created twice.

use std::collections::BTreeMap;
use std::sync::Arc;

use assistant_core::kanban::{
    Assignee, Creator, MAX_CATEGORY, MAX_TITLE, TaskKind, TaskState, fits, task::Task,
};
use assistant_core::n0::{eval, schema, syntax, value};
use serde_json::{Map, Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::engine::EngineError;
use crate::kanban::CreateTask;
use crate::ports::clock::Clock;
use crate::run::{ClaimToken, END_NODE, RunError, RunPosition};
use crate::store::{
    Store,
    checkpoint::{NodeOutput, NodeTask},
    claim::{ClaimedRun, Limits, ReclaimOutcome},
    demo::DEMO_SOURCE,
    drive::StepContext,
    runs::FinishOutcome,
};
use crate::workers::checkpoint::{self, CompletedNode};

/// Who claims the runs, and for how long a claim holds without renewal. A drain finishes each
/// run well within the lease: its steps are local and immediate.
const OWNER: &str = "engine-driver";
pub(crate) const LEASE_MS: i64 = 60_000;
const COORDINATOR: &str = "coordinator";

/// Expired claims looked at per drain and source; these runs are a handful.
const EXPIRED_BATCH: u32 = 64;

/// The sources whose runs this driver claims: their events' payloads are built by the server.
const SOURCES: [&str; 3] = [
    DEMO_SOURCE,
    crate::notes::SOURCE,
    crate::mail_events::SOURCE,
];

/// Called with a run id after its last checkpoint and before `finish_run`. Returning `false`
/// stops the drain there, leaving the run claimed, as a process that died at that point would
/// (crash tests).
pub(crate) type BeforeFinish = dyn Fn(&str) -> bool + Send + Sync;

/// The runs a drain claims: those an event from one of [`SOURCES`] started, one at a time per
/// workflow. Every other run stays queued for its own worker.
struct DemoWork;

impl Limits for DemoWork {
    fn parallel_limit(&self, _: &str) -> Option<u32> {
        Some(1)
    }
    fn claims_source(&self, source: Option<&str>) -> bool {
        source.is_some_and(|source| SOURCES.contains(&source))
    }
}

fn store_error(reason: impl std::fmt::Display) -> EngineError {
    EngineError::Store(reason.to_string())
}

fn run_error(error: RunError) -> EngineError {
    store_error(format!("run: {error:?}"))
}

/// Requeue the expired claims of supported runs, then drive every queued supported run to its
/// end; returns how many runs it finished.
pub(crate) async fn drain(
    store: &Store,
    clock: Arc<dyn Clock>,
    before_finish: Option<&BeforeFinish>,
) -> Result<u64, EngineError> {
    let mut expired = Vec::new();
    for source in SOURCES {
        // Another source's expired claim belongs to its own recovery.
        expired.extend(
            store
                .expired_runs(EXPIRED_BATCH, Some(source), clock.clone())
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
    let mut finished = 0;
    while let Some(claimed) = store
        .claim_next(OWNER.into(), LEASE_MS, clock.clone(), Arc::new(DemoWork))
        .await
        .map_err(run_error)?
    {
        match drive(store, claimed, clock.clone(), before_finish).await? {
            Driven::Finished => finished += 1,
            Driven::Lost => {}
            Driven::Stopped => break,
        }
    }
    Ok(finished)
}

/// How driving one run ended.
enum Driven {
    Finished,
    /// The claim was superseded or expired under the driver: the run is another's now.
    Lost,
    /// [`BeforeFinish`] stopped the drain.
    Stopped,
}

/// What a step reads: `now` (the event time) and `event`, typed from its approved kind.
struct Reading {
    occurred: OffsetDateTime,
    triggering_time: i64,
    event: Option<value::Value>,
    mail_kind: Option<String>,
}

impl Reading {
    fn env(&self) -> eval::Env {
        let mut values = BTreeMap::new();
        if let Some(event) = &self.event {
            values.insert("event".to_owned(), event.clone());
        }
        eval::Env::new(values, self.occurred)
    }
}

/// Read `context`'s event: its time, and its payload decoded against the approved kind's payload
/// schema when the kind has one. `None` when the event is not one this driver runs.
fn reading(context: &StepContext) -> Option<Reading> {
    if !SOURCES.contains(&context.source_id.as_str()) {
        return None;
    }
    let occurred = OffsetDateTime::parse(&context.occurred, &Rfc3339).ok()?;
    let triggering_time = i64::try_from(occurred.unix_timestamp_nanos() / 1_000_000).ok()?;
    let kind: Option<Value> = context
        .kind
        .as_deref()
        .and_then(|text| serde_json::from_str(text).ok());
    let event = match kind.as_ref().and_then(|kind| kind.get("payload")) {
        None => None,
        Some(payload_schema) => {
            let payload_type = schema::from_schema(payload_schema).ok()?;
            let payload: Value = serde_json::from_str(context.payload.as_deref()?).ok()?;
            let event_type =
                schema::Type::Object(BTreeMap::from([("payload".to_owned(), payload_type)]));
            Some(value::Value::from_json(&json!({"payload": payload}), &event_type).ok()?)
        }
    };
    Some(Reading {
        occurred,
        triggering_time,
        event,
        mail_kind: (context.source_id == crate::mail_events::SOURCE)
            .then(|| kind.as_ref()?.get("id")?.as_str().map(str::to_owned))
            .flatten(),
    })
}

/// The run's server-owned facts a task step records: who created it and the source label.
struct Origin<'a> {
    run_id: &'a str,
    workflow_id: &'a str,
    persona: &'a str,
    label: Option<String>,
}

/// What a step did, ready for its checkpoint; `None` when the step cannot run (an unsupported
/// executor, an expression that fails, a title out of bounds).
fn execute(
    step: &Value,
    reading: &Reading,
    origin: &Origin<'_>,
    iteration: i64,
) -> Option<(Value, Vec<NodeOutput>, Option<NodeTask>)> {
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
        return Some((result, outputs, None));
    }
    let create = step.pointer("/task/create")?.as_object()?;
    if create.get("assignee")? != "owner" {
        return None;
    }
    let title = match evaluate(create.get("title")?, &env)? {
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
        .map(|(name, expression)| Some((name.clone(), evaluate(expression, &env)?)))
        .collect::<Option<Map<String, Value>>>()?;
    let node = step.get("id")?.as_str()?;
    let task_id = format!("run:{}:{node}:{iteration}", origin.run_id);
    let creator = Creator::Workflow {
        linked_persona: origin.persona.to_owned(),
    };
    let action = create.get("receipt").and_then(Value::as_str);
    let payload = || {
        reading
            .event
            .as_ref()?
            .to_json()
            .ok()?
            .get("payload")
            .cloned()
    };
    let (state, waiting_for, receipt, evidence) = match (action, reading.mail_kind.as_deref()) {
        (None, _) => (TaskState::Todo, None, None, vec![]),
        (Some("wait"), Some(crate::mail_events::KIND)) => {
            let fields = payload()?;
            let evidence = format!("mail:{}", fields["message_ref"].as_str()?);
            let waiting = json!({"receipt_reference": fields["reference"], "issuer": fields["issuer"],
                "amount_cents": fields["amount_cents"].to_string()});
            (TaskState::Waiting, Some(waiting), None, vec![evidence])
        }
        (Some("match"), Some(crate::mail_events::RECEIPT_KIND)) => {
            let fields = payload()?;
            let evidence = format!("mail:{}", fields["message_ref"].as_str()?);
            (TaskState::Todo, None, Some(fields), vec![evidence])
        }
        _ => return None,
    };
    let task = Task {
        id: task_id.clone(),
        title,
        description: format!("Créée par le workflow « {} ».", origin.workflow_id),
        kind: TaskKind::Task,
        category: category.trim().to_owned(),
        state,
        assignee: Assignee::Owner,
        creator: creator.clone(),
        parent: None,
        required_rights: vec![],
        due_at_ms: None,
        expires_at_ms: None,
        data: Some(Value::Object(data)),
        source_label: origin.label.clone(),
        result: None,
        evidence,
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
        },
        // The title is computed from the event: outside text, whoever the creator is.
        external_text: true,
        receipt,
    };
    Some((json!({"task_id": task_id}), vec![], Some(task)))
}

/// An N0 expression's value as JSON, or `None` when it does not parse or evaluate.
fn evaluate(expression: &Value, env: &eval::Env) -> Option<Value> {
    let expr = syntax::parse(expression.as_str()?, &syntax::Limits::default()).ok()?;
    eval::evaluate(&expr, env, &eval::Limits::default())
        .ok()?
        .to_json()
        .ok()
}

/// Run a claimed run's remaining steps from its stored position, then finish it. A step that
/// cannot run ends its run as failed; the caller goes on with the next run.
async fn drive(
    store: &Store,
    claimed: ClaimedRun,
    clock: Arc<dyn Clock>,
    before_finish: Option<&BeforeFinish>,
) -> Result<Driven, EngineError> {
    let token = claimed.token;
    let mut run = match checkpoint::resume(store, &token, claimed.expires_at, clock.clone()).await {
        Ok(run) => run,
        Err(RunError::StaleClaim) => return Ok(Driven::Lost),
        Err(error) => return Err(run_error(error)),
    };
    let position = |run: &crate::run::Run| {
        run.position()
            .cloned()
            .ok_or_else(|| run_error(RunError::InvalidTransition))
    };
    let context = store.step_context(token.run_id().to_owned())?;
    let parsed = context.as_ref().and_then(|context| {
        let definition: Value = serde_json::from_str(&context.definition).ok()?;
        Some((definition, reading(context)?))
    });
    let Some((context, (definition, reading))) = context.zip(parsed) else {
        let at = position(&run)?;
        return finish(store, &token, FinishOutcome::Failed, &at, clock, None).await;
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
    };
    let steps = definition["steps"].as_array().cloned().unwrap_or_default();
    loop {
        let at = position(&run)?;
        if at.next_node == END_NODE {
            break;
        }
        let Some(index) = steps.iter().position(|s| s["id"] == at.next_node) else {
            return finish(store, &token, FinishOutcome::Failed, &at, clock, None).await;
        };
        let started = clock.monotonic_now();
        let Some((result, outputs, task)) = execute(&steps[index], &reading, &origin, at.iteration)
        else {
            return finish(store, &token, FinishOutcome::Failed, &at, clock, None).await;
        };
        let next_node = steps
            .get(index + 1)
            .and_then(|s| s["id"].as_str())
            .unwrap_or(END_NODE)
            .to_owned();
        let committed = checkpoint::checkpoint(
            store,
            &mut run,
            &token,
            CompletedNode {
                node_id: at.next_node.clone(),
                result: result.to_string(),
                next_node,
                next_iteration: u64::try_from(at.iteration).unwrap_or_default(),
                outputs,
                task,
            },
            started,
            clock.clone(),
        )
        .await;
        match committed {
            Ok(()) => {}
            Err(RunError::StaleClaim) => return Ok(Driven::Lost),
            // The task was refused (already there, or against the task rules): the run kept its
            // position, which is read again under the fence before the run ends as failed.
            Err(RunError::TaskRefused) => {
                run = match checkpoint::resume(store, &token, claimed.expires_at, clock.clone())
                    .await
                {
                    Ok(run) => run,
                    Err(RunError::StaleClaim) => return Ok(Driven::Lost),
                    Err(error) => return Err(run_error(error)),
                };
                let at = position(&run)?;
                return finish(store, &token, FinishOutcome::Failed, &at, clock, None).await;
            }
            Err(error) => return Err(run_error(error)),
        }
    }
    let at = position(&run)?;
    finish(
        store,
        &token,
        FinishOutcome::Succeeded,
        &at,
        clock,
        before_finish,
    )
    .await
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
