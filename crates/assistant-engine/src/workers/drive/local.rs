//! The steps that read and write the home alone: nothing they do leaves it.

use super::super::failure::FailureCode;
use super::COORDINATOR;
use super::reading::{Origin, Reading, condition, evaluate};
use super::step::{Step, StepDone, StepEnd};
use crate::kanban::{CreateTask, TaskFind, TaskStepUpdate};
use crate::store::Store;
use crate::store::checkpoint::{NodeOutput, NodeTask};
use crate::store::runs::FinishOutcome;
use crate::store::seen::{SeenMode, SeenOperation};
use assistant_core::definitions::{blocks, origin};
use assistant_core::kanban::task::Task;
use assistant_core::kanban::{
    Assignee, Creator, MAX_CATEGORY, MAX_TITLE, MAX_WAITING_FOR_KEYS, MAX_WAITING_FOR_VALUE,
    TaskKind, TaskState, fits,
};
use assistant_core::n0::eval;
use serde_json::{Map, Value, json};

/// The longest key a `seen` step may remember, in characters after trimming. An empty or longer
/// key fails the run under `seen_key_invalid` before any membership is read or added.
const MAX_SEEN_KEY: usize = 200;

/// A `seen` step: evaluate its key expression to text, trim it and check its bounds. The
/// membership result is computed by the checkpoint transaction, so only the operation travels
/// with the step's placeholder result.
fn seen_step(step: &Value, reading: &Reading) -> Result<Option<StepDone>, FailureCode> {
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
        return Err(FailureCode::SeenKeyInvalid);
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
) -> Result<Option<StepDone>, FailureCode> {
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
fn after_list(step: &Map<String, Value>, env: &eval::Env) -> Result<Vec<String>, FailureCode> {
    let Some(value) = step.get("after") else {
        return Ok(Vec::new());
    };
    let items = value.as_array().ok_or(FailureCode::TaskAfterInvalid)?;
    let mut ids = Vec::with_capacity(items.len());
    for expression in items {
        let text = match evaluate(expression, env) {
            Some(Value::String(text)) => text,
            _ => return Err(FailureCode::TaskAfterInvalid),
        };
        ids.push(text);
    }
    assistant_core::kanban::valid_dependencies(&ids).map_err(|_| FailureCode::TaskAfterInvalid)?;
    if ids.is_empty() {
        return Err(FailureCode::TaskAfterInvalid);
    }
    Ok(ids)
}

/// The evaluated structured wait of a create or find step: each named expression must give text,
/// and after trimming the value must be 1 to [`MAX_WAITING_FOR_VALUE`] characters. Any other
/// value fails the step under `task_waiting_for_invalid` before a task is written or read.
fn waiting_for(
    step: &Map<String, Value>,
    env: &eval::Env,
) -> Result<Option<Map<String, Value>>, FailureCode> {
    let Some(value) = step.get("waiting_for") else {
        return Ok(None);
    };
    let object = value
        .as_object()
        .ok_or(FailureCode::TaskWaitingForInvalid)?;
    if object.is_empty() || object.len() > MAX_WAITING_FOR_KEYS {
        return Err(FailureCode::TaskWaitingForInvalid);
    }
    let mut pairs = Map::new();
    for (key, expression) in object {
        let text = match evaluate(expression, env) {
            Some(Value::String(text)) => text,
            _ => return Err(FailureCode::TaskWaitingForInvalid),
        };
        let text = text.trim().to_owned();
        if !fits(&text, MAX_WAITING_FOR_VALUE) {
            return Err(FailureCode::TaskWaitingForInvalid);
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

/// The steps that read and write the home alone: nothing they do leaves it.
pub(super) fn local_step<'d>(step: &Step<'_, 'd>) -> StepEnd<'d> {
    let value = step.value;
    if let Some(definition) = value.get("loop") {
        start_loop(step, definition)
    } else if let Some(find) = value.pointer("/find_tasks").and_then(Value::as_object) {
        find_and_route(step, find)
    } else if let Some(find) = value.pointer("/task/find") {
        find_one_task(step, find)
    } else if value.pointer("/task/create").is_some() {
        create_task(step)
    } else if value.get("seen").is_some() {
        remember_key(step)
    } else if let Some(expression) = value.get("if") {
        take_branch(step, expression)
    } else {
        let done = execute(value, step.reading, step.origin);
        StepEnd::of(done, step.then, step.iteration())
    }
}

/// A `loop` step commits the items it goes over, cut at its bound, then runs its body once for
/// each, starting at iteration 0.
fn start_loop<'d>(step: &Step<'_, 'd>, definition: &'d Value) -> StepEnd<'d> {
    let Some(Value::Array(mut items)) = evaluate(&definition["over"], &step.reading.env()) else {
        return StepEnd::ended(FinishOutcome::Failed);
    };
    let Some(max) = definition["max"]
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .filter(|n| (1..=100).contains(n))
    else {
        return StepEnd::ended(FinishOutcome::Failed);
    };
    items.truncate(max);
    let next = if items.is_empty() {
        step.then
    } else {
        blocks::first(&definition["do"])
    };
    StepEnd::result(json!({"items": items}), next, 0)
}

/// The tasks a find step's `criteria` select; `kind` names the step in the log when it has none
/// to give.
pub(super) fn found<'d>(
    step: &Step<'_, 'd>,
    criteria: &Value,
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
fn find_and_route<'d>(step: &Step<'_, 'd>, find: &Map<String, Value>) -> StepEnd<'d> {
    let criteria: Map<String, Value> = find
        .iter()
        .filter(|(name, _)| !["none", "one", "several"].contains(&name.as_str()))
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    let ids = match found(step, &Value::Object(criteria), "a routed find step") {
        Ok(ids) => ids,
        Err(end) => return end,
    };
    let outcome = match ids.as_slice() {
        [] => "none",
        [_] => "one",
        _ => "several",
    };
    let next = blocks::first(&step.value["find_tasks"][outcome]).or(step.then);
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
fn find_one_task<'d>(step: &Step<'_, 'd>, find: &Value) -> StepEnd<'d> {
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

fn create_task<'d>(step: &Step<'_, 'd>) -> StepEnd<'d> {
    match create_step(step.value, step.reading, step.origin, step.at.iteration) {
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

fn remember_key<'d>(step: &Step<'_, 'd>) -> StepEnd<'d> {
    match seen_step(step.value, step.reading) {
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
fn take_branch<'d>(step: &Step<'_, 'd>, expression: &Value) -> StepEnd<'d> {
    match condition(expression, &step.reading.env()) {
        Ok(value) => {
            let taken = blocks::branch(value);
            let next = blocks::first(&step.value[taken]).or(step.then);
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
