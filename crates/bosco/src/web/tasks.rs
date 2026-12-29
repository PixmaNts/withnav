//! The owner's tasks: reading them, creating and editing them, and starting or stopping the turn of
//! a persona on one.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bosco_core::api::web::{Diagnostic, TaskDetail, TaskQuery};
use bosco_engine::{AutoTaskCounts, DelegatedTask, Edit, Engine, EngineError, Finish};
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;
use withnav_session_http::request::present_or_null;

use super::HostState;
use super::conversations::conversations;
use super::problem::{self, Refusal};
use super::request::{Empty, IfMatch, Object, PathOf, QueryOf, engine_read, to_the_end};
use crate::persona_host::HostCore;
use crate::personas::Persona;
use crate::task_run::{self, Claim, Job, LEASE_MARGIN, TURN_TIMEOUT, TaskStart};

pub(super) async fn list(
    State(state): State<HostState>,
    QueryOf(query): QueryOf<TaskQuery>,
) -> Result<impl IntoResponse, Refusal> {
    let tasks = engine_read(state.engine, move |engine| engine.tasks(&query)).await?;
    Ok(Json(tasks))
}

/// The task `id` names, or `404`.
async fn read_task(state: &HostState, id: String) -> Result<TaskDetail, Refusal> {
    let task = engine_read(state.engine.clone(), move |engine| engine.task(&id)).await?;
    task.ok_or_else(|| problem::not_found().into())
}

pub(super) async fn detail(
    State(state): State<HostState>,
    PathOf(id): PathOf,
) -> Result<Response, Refusal> {
    let task = read_task(&state, id).await?;
    let item = &task.item;
    let hold = if item.kind == "task" && item.state == "todo" && item.assignee.kind == "persona" {
        let counts = engine_read(state.engine.clone(), |engine| engine.auto_task_counts()).await?;
        let host = state.conversations.as_ref().map(|c| c.host.as_ref());
        auto_hold(&task, host, &counts)
    } else {
        None
    };
    let stoppable = stop_token(&state, &task).is_some_and(|token| !token.is_cancelled());
    Ok(answer(StatusCode::OK, &task, stoppable, hold))
}

/// What stops the work of `task`: the owner's or the board's turn, or an outside agent's run.
fn stop_token(state: &HostState, task: &TaskDetail) -> Option<CancellationToken> {
    state.owner_turns.token(task).or_else(|| {
        (task.item.state == "running" && task.item.agent.is_some())
            .then_some(state.conversations.as_ref())
            .flatten()
            .and_then(|chats| chats.host.agent_runs.token(&task.item.id))
    })
}

/// Why an ordinary `todo` task assigned to a persona waits, or `Some("queued")` when eligible;
/// `None` for every other task. The first reason that applies wins.
fn auto_hold(
    task: &TaskDetail,
    host: Option<&HostCore>,
    counts: &AutoTaskCounts,
) -> Option<&'static str> {
    let item = &task.item;
    let persona = item.assignee.id.as_deref()?;
    if item.creator.kind == "workflow" && !item.auto_start {
        return Some("workflow_task");
    }
    if !task.required_rights.is_empty() {
        return Some("required_rights");
    }
    if item.after.iter().any(|before| before.state != "done") {
        return Some("waiting_dependency");
    }
    let Some(host) = host else {
        return Some("not_served");
    };
    let roster = host.live.current();
    if !host.serves_in(&roster, persona) {
        return Some("not_served");
    }
    let on = roster
        .persona(persona)
        .and_then(|persona| roster.definition(persona))
        .is_some_and(|definition| definition.header.auto_tasks);
    if !on {
        return Some("switched_off");
    }
    if counts.personas.get(persona).is_some_and(|c| c.paused) {
        return Some("paused");
    }
    let limits = host.auto_task_limits(&roster);
    let waits = counts.wait_reason(persona, &limits);
    Some(waits.map_or("queued", |reason| reason.code()))
}

type TurnKey = (String, u64);
type TurnHandles = HashMap<TurnKey, CancellationToken>;

/// A live handle for one claimed task revision. The worker owns the corresponding lock and
/// generation; a stop request never writes task state or looks up a persona's other sessions.
#[derive(Clone, Default)]
pub(super) struct OwnerTurns(Arc<Mutex<TurnHandles>>);

impl OwnerTurns {
    fn handles(&self) -> MutexGuard<'_, TurnHandles> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn token(&self, task: &TaskDetail) -> Option<CancellationToken> {
        if task.item.state != "running" || task.item.kind != "task" {
            return None;
        }
        self.handles()
            .get(&(task.item.id.clone(), task.item.revision))
            .cloned()
    }

    pub(super) fn register(&self, task: &TaskDetail) -> OwnerTurn {
        let key = (task.item.id.clone(), task.item.revision);
        let cancel = CancellationToken::new();
        self.handles().insert(key.clone(), cancel.clone());
        OwnerTurn {
            registry: self.clone(),
            key,
            cancel,
        }
    }
}

pub(super) struct OwnerTurn {
    registry: OwnerTurns,
    key: TurnKey,
    pub(super) cancel: CancellationToken,
}

impl Drop for OwnerTurn {
    fn drop(&mut self) {
        self.registry.handles().remove(&self.key);
    }
}

/// The task with its `ETag`, the revision an edit names; with what may be done about it now.
fn answer(
    status: StatusCode,
    task: &TaskDetail,
    stoppable: bool,
    auto_hold: Option<&str>,
) -> Response {
    #[derive(Serialize)]
    struct View<'a> {
        #[serde(flatten)]
        task: &'a TaskDetail,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        stoppable: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        auto_hold: Option<&'a str>,
    }
    let etag = HeaderValue::from_str(&format!("\"{}\"", task.item.revision));
    let view = View {
        task,
        stoppable,
        auto_hold,
    };
    let etag = [(header::ETAG, etag.expect("a revision is digits"))];
    (status, etag, Json(view)).into_response()
}

/// `POST /api/v1/tasks` body: an ordinary task the owner creates. The creator is the owner,
/// set here; any other field (a creator, a state, an id) is malformed.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct OwnerTask {
    title: String,
    #[serde(default)]
    description: Option<String>,
    category: String,
    #[serde(default)]
    due_at: Option<String>,
    /// `owner` (the default) or `persona:<id>` of a persona this host serves.
    #[serde(default)]
    assignee: Option<String>,
    /// Task ids the new task waits for before it can start.
    #[serde(default)]
    after: Option<Vec<String>>,
}

/// `PATCH /api/v1/tasks/{id}` body: the fields to change, at least one. `due_at: null` removes
/// the due date; `state` is `todo`, `waiting`, `done` or `cancelled`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct OwnerTaskEdit {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    category: Option<String>,
    #[serde(default, deserialize_with = "present_or_null")]
    due_at: Option<Option<String>>,
    #[serde(default)]
    assignee: Option<String>,
    #[serde(default)]
    state: Option<String>,
    #[serde(default, deserialize_with = "present_or_null")]
    waiting_for: Option<Option<String>>,
    /// The predecessors to set; `[]` removes them all and omitting the field leaves them as is.
    #[serde(default)]
    after: Option<Vec<String>>,
}

/// The most bytes a task body may take: the longest description is 4000 characters.
const MAX_TASK_BODY: usize = 64 * 1024;

/// `POST /api/v1/tasks`: the owner creates an ordinary task, to do, with the owner as its
/// creator, for itself or a persona. `201` with the task and its `ETag`; `422 invalid` with one
/// diagnostic per refused field.
pub(super) async fn create(
    State(state): State<HostState>,
    Object(task): Object<OwnerTask, MAX_TASK_BODY>,
) -> Result<Response, Refusal> {
    let after = task.after.unwrap_or_default();
    let task = bosco_engine::NewTask {
        title: task.title,
        description: task.description.unwrap_or_default(),
        category: task.category,
        due_at: task.due_at,
        assignee: task.assignee.unwrap_or_else(|| "owner".into()),
        result_request: false,
    };
    let now = std::time::SystemTime::now();
    let task = state
        .engine
        .create_owner_task_after(task, after, now)
        .await?;
    Ok(answer(StatusCode::CREATED, &task, false, None))
}

/// `PATCH /api/v1/tasks/{id}`: the owner edits an ordinary task's title, description, category,
/// due date or assignee, and may wait, cancel, reopen or finish it, at the revision `If-Match`
/// names. A workflow's structured wait accepts only a move to done, cancelled or todo. `200` with
/// the task and its new `ETag`; `412 task_changed`, `409 transition_refused` (a running task, a
/// suggestion or an incident, a workflow wait edited in any other way, or a move the owner may
/// not make), `422 invalid`, `428 precondition_required`.
pub(super) async fn edit(
    State(state): State<HostState>,
    PathOf(id): PathOf,
    IfMatch(expected): IfMatch,
    Object(edit): Object<OwnerTaskEdit, MAX_TASK_BODY>,
) -> Result<Response, Refusal> {
    let edit = bosco_engine::TaskEdit {
        title: edit.title,
        description: edit.description,
        category: edit.category,
        due_at: edit.due_at,
        assignee: edit.assignee,
        state: edit.state,
        waiting_for: edit.waiting_for.map(Option::unwrap_or_default),
        after: edit.after,
    };
    let now = std::time::SystemTime::now();
    match state
        .engine
        .edit_task_as_owner(&id, expected, edit, now)
        .await?
    {
        Edit::Edited(task) => Ok(answer(StatusCode::OK, &task, false, None)),
        Edit::Missing => Err(problem::not_found().into()),
        Edit::Changed => Err(task_changed()),
        Edit::Refused(reason) => {
            Err(problem::issue(StatusCode::CONFLICT, "transition_refused", reason).into())
        }
    }
}

fn task_changed() -> Refusal {
    problem::problem(StatusCode::PRECONDITION_FAILED, "task_changed", vec![]).into()
}

fn transition_refused() -> Refusal {
    problem::conflict("transition_refused").into()
}

/// Which explicit owner claim a task route takes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TaskClaim {
    /// A fresh start of an ordinary `todo` task.
    Start,
    /// A confirmed relaunch of a failed task, claimed directly from failure to running.
    Relaunch,
}

/// `POST /api/v1/tasks/{id}/start`: claim one existing ordinary `todo` task, whoever created
/// it, assigned to a served, unpaused persona with no required rights, before opening a
/// conversation.
pub(super) async fn start(
    State(state): State<HostState>,
    PathOf(id): PathOf,
    IfMatch(revision): IfMatch,
    _: Empty,
) -> Result<Response, Refusal> {
    // Keep the claim and launch together even if the browser drops the response.
    to_the_end(claim_task_turn(state, id, revision, TaskClaim::Start)).await
}

/// `POST /api/v1/tasks/{id}/relaunch`: claim one existing ordinary failed task, assigned to a
/// served, unpaused persona with no required rights and every predecessor done, directly into
/// a running owner turn before opening a conversation. The failed task is never reopened to
/// `todo`, so the automatic dispatcher cannot claim it before confirmation or after a cancel.
pub(super) async fn relaunch(
    State(state): State<HostState>,
    PathOf(id): PathOf,
    IfMatch(revision): IfMatch,
    _: Empty,
) -> Result<Response, Refusal> {
    to_the_end(claim_task_turn(state, id, revision, TaskClaim::Relaunch)).await
}

impl TaskClaim {
    /// Claims the task for a turn of `persona`; `None` when the engine does not let it.
    async fn take(
        self,
        engine: &Engine,
        id: &str,
        revision: u64,
        persona: &str,
    ) -> Result<Option<(String, DelegatedTask)>, EngineError> {
        let attempt = ulid::Ulid::generate().to_string();
        let lease = TURN_TIMEOUT + LEASE_MARGIN;
        match self {
            Self::Start => {
                engine
                    .claim_owner_task(id, revision, persona, &attempt, lease)
                    .await
            }
            Self::Relaunch => {
                engine
                    .relaunch_owner_task(id, revision, persona, &attempt, lease)
                    .await
            }
        }
    }
}

/// Whether `task`, as read, may be claimed for a turn this way.
fn claimable(task: &TaskDetail, revision: u64, claim: TaskClaim) -> Result<(), Refusal> {
    let item = &task.item;
    if item.revision != revision {
        return Err(task_changed());
    }
    if item.agent.is_some() {
        let why = diagnostic("agent_task", "state", bosco_engine::ASK_AGAIN.into());
        return Err(problem::problem(StatusCode::CONFLICT, "agent_task", vec![why]).into());
    }
    let from = match claim {
        TaskClaim::Start => "todo",
        TaskClaim::Relaunch => "failure",
    };
    if item.state != from
        || item.kind != "task"
        || item.assignee.kind != "persona"
        || !task.required_rights.is_empty()
    {
        return Err(transition_refused());
    }
    let Some(before) = item.after.iter().find(|before| before.state != "done") else {
        return Ok(());
    };
    let message = format!("wait for predecessor {} ({})", before.title, before.state);
    let why = diagnostic("waiting_dependency", "after", message);
    Err(problem::problem(StatusCode::CONFLICT, "waiting_dependency", vec![why]).into())
}

fn diagnostic(code: &str, path: &str, message: String) -> Diagnostic {
    Diagnostic {
        code: code.into(),
        path: path.into(),
        step_id: None,
        message,
    }
}

/// The persona `id` names, when this host runs it.
pub(super) fn running(host: &HostCore, id: &str) -> Option<Persona> {
    let roster = host.live.current();
    roster
        .persona(id)
        .filter(|persona| host.is_running(persona))
        .cloned()
}

async fn claim_task_turn(
    state: HostState,
    id: String,
    revision: u64,
    claim: TaskClaim,
) -> Result<Response, Refusal> {
    let task = read_task(&state, id.clone()).await?;
    claimable(&task, revision, claim)?;
    let host = conversations(&state)?.host.clone();
    let persona = task.item.assignee.id.as_deref().unwrap_or_default();
    let Some(target) = running(&host, persona) else {
        return Err(problem::conflict("persona_unavailable").into());
    };
    let engine = state.engine.clone();
    let claimed = claim.take(&engine, &id, revision, persona).await?;
    let Some((lock, started)) = claimed else {
        // Another claim moved it since it was read, or the engine's own rules forbid this one.
        return Err(match read_task(&state, id).await?.item.revision {
            now if now != revision => task_changed(),
            _ => transition_refused(),
        });
    };
    let handle = state.owner_turns.register(&started.task);
    let response = answer(StatusCode::ACCEPTED, &started.task, true, None);
    tokio::spawn(async move {
        let claim = Claim::new(&started.task.item.id, &lock, started.generation);
        let job = Job::Started {
            claim,
            task: Box::new(started.task),
            start: TaskStart::Owner,
        };
        let _ = task_run::launch(&host, &engine, &target, &handle.cancel, job).await;
        drop(handle);
    });
    Ok(response)
}

/// Requests a stop for one live owner-started turn. The worker settles the fenced task.
pub(super) async fn stop(
    State(state): State<HostState>,
    PathOf(id): PathOf,
    IfMatch(revision): IfMatch,
    _: Empty,
) -> Result<Response, Refusal> {
    let task = read_task(&state, id).await?;
    if task.item.revision != revision {
        return Err(task_changed());
    }
    let token = stop_token(&state, &task).ok_or_else(transition_refused)?;
    token.cancel();
    Ok(answer(StatusCode::ACCEPTED, &task, false, None))
}

/// `POST /api/v1/tasks/{id}/done`: the owner marks the task done. `If-Match` carries the revision
/// the owner saw (the detail's `ETag`); the body is empty. `200` with the task and its new
/// `ETag`; `412 task_changed` when it moved since, `409 transition_refused` when it is not to do,
/// blocked, manually waiting or a workflow's structured wait, `428 precondition_required`
/// without `If-Match`.
pub(super) async fn finish(
    State(state): State<HostState>,
    PathOf(id): PathOf,
    IfMatch(expected): IfMatch,
    _: Empty,
) -> Result<Response, Refusal> {
    match state.engine.finish_task_as_owner(&id, expected).await? {
        Finish::Done(task) => Ok(answer(StatusCode::OK, &task, false, None)),
        Finish::Missing => Err(problem::not_found().into()),
        Finish::Changed => Err(task_changed()),
        Finish::Refused => Err(transition_refused()),
    }
}
