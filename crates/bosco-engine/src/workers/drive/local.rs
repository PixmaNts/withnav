//! The steps that read and write the home alone: nothing they do leaves it.

use super::super::failure::FailureCode;
use super::BOSCO;
use super::reading::{Origin, Reading, condition, evaluate};
use super::step::{Step, StepDone, StepEnd};
use crate::kanban::{CreateTask, TaskFind, TaskStepUpdate};
use crate::store::Store;
use crate::store::checkpoint::{NodeOutput, NodeTask};
use crate::store::runs::FinishOutcome;
use crate::store::seen::{SeenMode, SeenOperation};
use bosco_core::definitions::workflow::{
    self as definition, Branch, Create, Criteria, Expressions, FindTasks, Loop, Seen, SendResult,
    Start, Update,
};
use bosco_core::definitions::{blocks, origin};
use bosco_core::kanban::task::Task;
use bosco_core::kanban::{
    Assignee, Creator, MAX_CATEGORY, MAX_TITLE, MAX_WAITING_FOR_KEYS, MAX_WAITING_FOR_VALUE,
    TaskKind, TaskState, fits,
};
use bosco_core::n0::eval;
use serde_json::{Map, Value, json};

/// The longest key a `seen` step may remember, in characters after trimming. An empty or longer
/// key fails the run under `seen_key_invalid` before any membership is read or added.
const MAX_SEEN_KEY: usize = 200;

/// The task and result a step commits, and nothing else.
fn task_done(
    result: Value,
    task: Option<NodeTask>,
    task_update: Option<TaskStepUpdate>,
) -> StepDone {
    StepDone {
        task,
        task_update,
        ..StepDone::result(result)
    }
}

/// A `seen` step: its key, evaluated to text, trimmed and within its bounds. The membership
/// result is computed by the checkpoint transaction, so only the operation travels with the
/// step's placeholder result. `None` when the key does not give text.
fn seen_step(seen: &Seen, reading: &Reading) -> Result<Option<StepDone>, FailureCode> {
    let Some(Value::String(text)) = evaluate(&seen.key, &reading.env()) else {
        return Ok(None);
    };
    let key = text.trim().to_owned();
    if !fits(&key, MAX_SEEN_KEY) {
        return Err(FailureCode::SeenKeyInvalid);
    }
    let mode = match seen.mode {
        definition::SeenMode::Check => SeenMode::Check,
        definition::SeenMode::Add => SeenMode::Add,
    };
    Ok(Some(StepDone {
        seen: Some(SeenOperation {
            set: seen.set.clone(),
            key,
            mode,
        }),
        ..StepDone::result(Value::Null)
    }))
}

pub(super) fn write_outputs<'d>(step: &Step<'_, 'd>, writes: &Expressions) -> StepEnd<'d> {
    let env = step.reading.env();
    let outputs = writes
        .iter()
        .map(|(name, expression)| {
            Some(NodeOutput {
                name: name.clone(),
                value: evaluate(expression, &env)?.to_string(),
                triggering_time: step.reading.triggering_time,
            })
        })
        .collect::<Option<Vec<_>>>();
    let done = outputs.map(|outputs| {
        let result = outputs
            .iter()
            .map(|o| {
                let value = serde_json::from_str(&o.value).unwrap_or(Value::Null);
                (o.name.clone(), value)
            })
            .collect();
        StepDone {
            outputs,
            ..StepDone::result(Value::Object(result))
        }
    });
    StepEnd::of(done, step.then, step.iteration())
}

/// A `task.create` step: the task and the result to commit with it, or `None` when the step
/// cannot run. A `waiting_for` value that is not usable text fails the step under its own stable
/// code so the owner sees which rule stopped it.
fn create_step(
    node: &str,
    create: &Create,
    reading: &Reading,
    origin: &Origin<'_>,
    iteration: i64,
) -> Result<Option<StepDone>, FailureCode> {
    let env = reading.env();
    let waiting_for = create
        .waiting_for
        .as_ref()
        .map(|waiting| evaluate_waiting(waiting, &env))
        .transpose()?;
    let after = after_list(create.after.as_deref(), &env)?;
    let waiting_for = waiting_for.map(Value::Object);
    Ok(build_task(
        node,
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
fn after_list(after: Option<&[String]>, env: &eval::Env) -> Result<Vec<String>, FailureCode> {
    let Some(expressions) = after else {
        return Ok(Vec::new());
    };
    let ids = expressions
        .iter()
        .map(|expression| match evaluate(expression, env) {
            Some(Value::String(id)) => Ok(id),
            _ => Err(FailureCode::TaskAfterInvalid),
        })
        .collect::<Result<Vec<_>, _>>()?;
    bosco_core::kanban::valid_dependencies(&ids).map_err(|_| FailureCode::TaskAfterInvalid)?;
    if ids.is_empty() {
        return Err(FailureCode::TaskAfterInvalid);
    }
    Ok(ids)
}

/// The evaluated structured wait of a create or find step: each named expression must give text,
/// and after trimming the value must be 1 to [`MAX_WAITING_FOR_VALUE`] characters. Any other
/// value fails the step under `task_waiting_for_invalid` before a task is written or read.
fn evaluate_waiting(
    waiting: &Expressions,
    env: &eval::Env,
) -> Result<Map<String, Value>, FailureCode> {
    if waiting.is_empty() || waiting.len() > MAX_WAITING_FOR_KEYS {
        return Err(FailureCode::TaskWaitingForInvalid);
    }
    waiting
        .iter()
        .map(|(key, expression)| {
            let Some(Value::String(text)) = evaluate(expression, env) else {
                return Err(FailureCode::TaskWaitingForInvalid);
            };
            let text = text.trim().to_owned();
            if !fits(&text, MAX_WAITING_FOR_VALUE) {
                return Err(FailureCode::TaskWaitingForInvalid);
            }
            Ok((key.clone(), Value::String(text)))
        })
        .collect()
}

/// Build the task a `task.create` step commits: a `waiting` task when it names a structured wait,
/// a `todo` task otherwise.
fn build_task(
    node: &str,
    create: &Create,
    env: &eval::Env,
    origin: &Origin<'_>,
    iteration: i64,
    waiting_for: Option<Value>,
    after: Vec<String>,
) -> Option<StepDone> {
    let assignee = match create.assignee.as_str() {
        "owner" => Assignee::Owner,
        other => match other.strip_prefix("persona:") {
            Some(id) if !id.is_empty() => Assignee::Persona(id.to_owned()),
            _ => return None,
        },
    };
    let title = match evaluate(&create.title, env)? {
        Value::String(title) if fits(&title, MAX_TITLE) => title.trim().to_owned(),
        _ => return None,
    };
    if !fits(&create.category, MAX_CATEGORY) {
        return None;
    }
    let data = create
        .data
        .iter()
        .map(|(name, expression)| Some((name.clone(), evaluate(expression, env)?)))
        .collect::<Option<Map<String, Value>>>()?;
    // Outside text is a title, projected data or waiting value computed from the triggering
    // event, a tool, a called workflow, or a step fed by one; a literal, `now` or the engine's
    // own ids are not, whoever created the task is.
    let external_text = std::iter::once(&create.title)
        .chain(create.data.values())
        .chain(
            create
                .waiting_for
                .iter()
                .flat_map(|waiting| waiting.values()),
        )
        .any(|expression| origin::reads_outside(expression, &origin.outside));
    let auto_start = create.start == Some(Start::Auto);
    let result_request = create.send_result == Some(SendResult::Telegram);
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
        category: create.category.trim().to_owned(),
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
        trigger_reason: None,
        lock: None,
        last_lock_generation: 0,
        ever_terminal: false,
        revision: 0,
    };
    let task = NodeTask {
        create: CreateTask {
            task,
            creator,
            bosco: BOSCO.into(),
            incident: None,
            result_request,
            after,
        },
        external_text,
        auto_start,
    };
    Some(task_done(
        json!({"task_id": task_id, "revision": 0}),
        Some(task),
        None,
    ))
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
    find: &Criteria,
    env: &eval::Env,
) -> Result<Vec<(String, u64)>, FindFailure> {
    let literal = |name: &str, field: &Option<String>| match field {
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
    let state = literal("state", &find.state)?;
    if state
        .as_deref()
        .is_some_and(|state| TaskState::from_name(state).is_none())
    {
        return Err(FindFailure::Unusable(
            "a find step names a state the domain does not have".into(),
        ));
    }
    let waiting_for = find
        .waiting_for
        .as_ref()
        .map(|waiting| evaluate_waiting(waiting, env))
        .transpose()
        .map_err(|_| FindFailure::WaitingForInvalid)?
        .into_iter()
        .flatten()
        .map(|(key, value)| (key, value.as_str().unwrap_or_default().to_owned()))
        .collect();
    store
        .find_task_ids(TaskFind {
            state,
            assignee: literal("assignee", &find.assignee)?,
            category: literal("category", &find.category)?,
            waiting_for,
        })
        .map_err(|error| {
            FindFailure::Unusable(format!("a find step could not read tasks: {error}"))
        })
}

/// A step that moves an existing task: the target id and state are expressions over what the
/// steps before it committed, so a definition closes the invoice a search or a decision named.
/// `None` when the id or the state is not text, or the state is not one the domain has.
fn update_step(update: &Update, env: &eval::Env, origin: &Origin<'_>) -> Option<StepDone> {
    let task_id = match evaluate(&update.task, env)? {
        Value::String(id) if !id.trim().is_empty() && fits(&id, MAX_TITLE) => id,
        _ => return None,
    };
    let state = match evaluate(&update.state, env)? {
        Value::String(state) if TaskState::from_name(&state).is_some() => state,
        _ => return None,
    };
    let expected_revision = evaluate(&update.revision, env)?.as_u64()?;
    let result = match &update.result {
        Some(expression) => match evaluate(expression, env)? {
            Value::String(text) if fits(&text, MAX_TASK_RESULT) => Some(text.trim().to_owned()),
            _ => return None,
        },
        None => None,
    };
    let external_text = update
        .result
        .as_ref()
        .is_some_and(|result| origin::reads_outside(result, &origin.outside));
    let update = TaskStepUpdate {
        task_id: task_id.clone(),
        target: TaskState::from_name(&state)?,
        expected_revision: Some(expected_revision),
        result,
        external_text,
        acting_persona: origin.persona.to_owned(),
    };
    Some(task_done(
        json!({"task_id": task_id, "state": state}),
        None,
        Some(update),
    ))
}

pub(super) fn move_task<'d>(step: &Step<'_, 'd>, update: &Update) -> StepEnd<'d> {
    let done = update_step(update, &step.reading.env(), step.origin);
    StepEnd::of(done, step.then, step.iteration())
}

/// A `loop` step commits the items it goes over, cut at its bound, then runs its body once for
/// each, starting at iteration 0.
pub(super) fn start_loop<'d>(step: &Step<'_, 'd>, repeat: &'d Loop) -> StepEnd<'d> {
    let Some(Value::Array(mut items)) = evaluate(&repeat.over, &step.reading.env()) else {
        return StepEnd::ended(FinishOutcome::Failed);
    };
    items.truncate(repeat.max as usize);
    let next = if items.is_empty() {
        step.then
    } else {
        blocks::first(&repeat.body)
    };
    StepEnd::result(json!({"items": items}), next, 0)
}

/// The tasks a find step's `criteria` select; `kind` names the step in the log when it has none
/// to give.
fn found<'d>(
    step: &Step<'_, 'd>,
    criteria: &Criteria,
    kind: &str,
) -> Result<Vec<(String, u64)>, StepEnd<'d>> {
    match find_step(step.store, criteria, &step.reading.env()) {
        Ok(ids) => Ok(ids),
        Err(FindFailure::WaitingForInvalid) => {
            tracing::warn!(
                run_id = step.token.run_id(),
                step = %step.at.next_node,
                code = FailureCode::TaskWaitingForInvalid.name(),
                "{kind}'s waiting_for is not usable text; nothing is read or chosen and the run fails there"
            );
            Err(step.coded(FailureCode::TaskWaitingForInvalid))
        }
        Err(FindFailure::Unusable(reason)) => {
            tracing::warn!(
                run_id = step.token.run_id(),
                step = %step.at.next_node,
                %reason,
                "{kind}'s fields are unusable; the run fails there"
            );
            Err(StepEnd::ended(FinishOutcome::Failed))
        }
    }
}

/// A `find_tasks` step goes down the arm named by how many tasks it found.
pub(super) fn find_and_route<'d>(step: &Step<'_, 'd>, find: &'d FindTasks) -> StepEnd<'d> {
    let ids = match found(step, &find.criteria, "a routed find step") {
        Ok(ids) => ids,
        Err(end) => return end,
    };
    let (outcome, arm) = match ids.as_slice() {
        [] => ("none", &find.none),
        [_] => ("one", &find.one),
        _ => ("several", &find.several),
    };
    let next = blocks::first(arm).or(step.then);
    step.goes(
        next,
        match ids.first() {
            Some((task_id, revision)) if ids.len() == 1 => {
                json!({"outcome": "one", "task_id": task_id, "revision": revision})
            }
            _ => json!({"outcome": outcome}),
        },
    )
}

/// A `task.find` step needs exactly one task: none or several fail the run there.
pub(super) fn find_one_task<'d>(step: &Step<'_, 'd>, find: &Criteria) -> StepEnd<'d> {
    let ids = match found(step, find, "a find step") {
        Ok(ids) => ids,
        Err(end) => return end,
    };
    match ids.first() {
        None => {
            tracing::warn!(
                run_id = step.token.run_id(),
                step = %step.at.next_node,
                code = FailureCode::TaskNotFound.name(),
                "no task matches the find step; nothing is created and the run fails there"
            );
            step.coded(FailureCode::TaskNotFound)
        }
        Some((task_id, revision)) if ids.len() == 1 => {
            step.done(json!({"task_id": task_id, "revision": revision}))
        }
        Some(_) => {
            // Several candidates are never narrowed: the definition asked for one task
            // and a read may not pick. The list goes with the name for the owner.
            let code = FailureCode::TaskAmbiguous {
                candidates: ids.iter().map(|(id, _)| id.clone()).take(10).collect(),
                matches: ids.len(),
            };
            tracing::warn!(
                run_id = step.token.run_id(),
                step = %step.at.next_node,
                code = code.name(),
                matches = ids.len(),
                "several tasks match the find step; none is chosen and the run fails there"
            );
            step.coded(code)
        }
    }
}

pub(super) fn create_task<'d>(step: &Step<'_, 'd>, create: &Create) -> StepEnd<'d> {
    match create_step(
        &step.node.id,
        create,
        step.reading,
        step.origin,
        step.at.iteration,
    ) {
        Ok(done) => StepEnd::of(done, step.then, step.iteration()),
        Err(code) => {
            tracing::warn!(
                run_id = step.token.run_id(),
                step = %step.at.next_node,
                code = code.name(),
                "a create step's field is not usable; nothing is created and the run fails there"
            );
            step.coded(code)
        }
    }
}

pub(super) fn remember_key<'d>(step: &Step<'_, 'd>, seen: &Seen) -> StepEnd<'d> {
    match seen_step(seen, step.reading) {
        Ok(done) => StepEnd::of(done, step.then, step.iteration()),
        Err(code) => {
            tracing::warn!(
                run_id = step.token.run_id(),
                step = %step.at.next_node,
                code = code.name(),
                "a seen step's key is empty or too long; nothing is remembered and the run fails there"
            );
            step.coded(code)
        }
    }
}

/// An `if` step commits its condition's value and the branch it takes; the position then moves
/// to that arm's first step, so a resumed run follows the committed branch and never evaluates
/// the condition again. After the arm's last step the run goes on with the step after the `if`.
pub(super) fn take_branch<'d>(step: &Step<'_, 'd>, branch: &'d Branch) -> StepEnd<'d> {
    match condition(&branch.condition, &step.reading.env()) {
        Ok(value) => {
            let taken = blocks::branch(value);
            let arm = if value {
                &branch.then
            } else {
                &branch.otherwise
            };
            let next = blocks::first(arm).or(step.then);
            step.goes(next, json!({"condition": value, "branch": taken}))
        }
        Err(reason) => {
            tracing::warn!(
                run_id = step.token.run_id(),
                step = %step.at.next_node,
                %reason,
                "an if step's condition has no truth value; the run fails there"
            );
            StepEnd::ended(FinishOutcome::Failed)
        }
    }
}
