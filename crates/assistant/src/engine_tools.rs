//! The Coordinator's native engine tools: four reads of `engine.db` and `task_create`, each a
//! harness [`Tool`] over an [`Engine`] clone, installed through the session hook of the
//! Coordinator's service ([`EngineHooks`]).
//!
//! A tool reaches a session only when the persona's seeded grants name it (the service's tool
//! ceiling, [`crate::personas`]); the hook decides which of them a session receives. Reads go to
//! every Coordinator session; `task_create` only to the owner's conversations, the root
//! sessions of the Coordinator's own workspace, which only the owner's authenticated routes
//! create. Every call still passes the permission decision: a read the flow does not find
//! read-only, and a creation it does not find requested, waits on the owner's card. That card
//! permits the one call; it is never consent to a structural change.
//!
//! The engine is the only writer: `task_create` calls [`Engine::create_task`] with the creator
//! fixed here, never taken from the model's arguments.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::time::SystemTime;

use assistant_api::web::{CardQuery, Diagnostic, RunQuery, TaskQuery, WorkflowQuery};
use assistant_engine::{Engine, EngineError, NewTask};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use withnav_harness::agent::actor::AgentActor;
use withnav_harness::error::ToolError;
use withnav_harness::session::{SessionHooks, StartedSession};
use withnav_harness::tools::{Tool, ToolContext, ToolResult};

use crate::personas::{CONVERSATIONAL, Persona};

pub const TASKS_READ: &str = "tasks_read";
pub const WORKFLOWS_READ: &str = "workflows_read";
pub const RUNS_READ: &str = "runs_read";
pub const CARDS_READ: &str = "cards_read";
pub const TASK_CREATE: &str = "task_create";

/// The reads, offered to every Coordinator session.
pub const READS: [&str; 4] = [TASKS_READ, WORKFLOWS_READ, RUNS_READ, CARDS_READ];
/// The writes, offered to the owner's conversations only.
pub const WRITES: [&str; 1] = [TASK_CREATE];

/// The most bytes of a result the model reads; a longer page is cut and marked truncated.
const MAX_OUTPUT_BYTES: usize = 32 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    TasksRead,
    WorkflowsRead,
    RunsRead,
    CardsRead,
    TaskCreate,
}

impl Kind {
    const ALL: [Self; 5] = [
        Self::TasksRead,
        Self::WorkflowsRead,
        Self::RunsRead,
        Self::CardsRead,
        Self::TaskCreate,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::TasksRead => TASKS_READ,
            Self::WorkflowsRead => WORKFLOWS_READ,
            Self::RunsRead => RUNS_READ,
            Self::CardsRead => CARDS_READ,
            Self::TaskCreate => TASK_CREATE,
        }
    }

    /// The tool's description and JSON Schema, as the model is offered them.
    fn schema(self) -> Value {
        let page = |filters: Value| {
            let mut properties = json!({
                "id": {"type": "string", "description": "read this one record in full instead of a list; give no other field with it"},
                "cursor": {"type": "string", "description": "next_cursor of the previous page, for older records"},
                "limit": {"type": "integer", "minimum": 1, "maximum": 200, "description": "records per page, 50 by default"}
            });
            if let (Some(all), Value::Object(more)) = (properties.as_object_mut(), filters) {
                all.extend(more);
            }
            json!({"type": "object", "properties": properties, "additionalProperties": false})
        };
        let (description, parameters) = match self {
            Self::TasksRead => (
                "Read the owner's task board in the engine, newest first, or one task with `id`. The result also gives today's date in the owner's zone.",
                page(json!({
                    "state": {"type": "string", "enum": ["todo", "running", "waiting", "blocked", "done", "failure", "cancelled"]},
                    "assignee": {"type": "string", "description": "owner, unassigned or persona:<id>"},
                    "category": {"type": "string"}
                })),
            ),
            Self::WorkflowsRead => (
                "Read the engine's workflows, newest first, each with the sentence of its active version, or one workflow with `id` (its graph and declared outputs).",
                page(json!({})),
            ),
            Self::RunsRead => (
                "Read the engine's workflow runs, newest first, or one run with `id` (its path, outputs and effects).",
                page(json!({
                    "workflow": {"type": "string", "description": "a workflow id"},
                    "state": {"type": "string", "enum": ["held", "queued", "running", "waiting", "succeeded", "failed", "timed_out", "stopped", "cancelled"]}
                })),
            ),
            Self::CardsRead => (
                "Read the decision cards the engine put to the owner, newest first, or one card with `id`. The owner answers cards on the Today screen, not here.",
                page(json!({
                    "state": {"type": "string", "enum": ["pending", "approved", "refused", "expired", "withdrawn"]}
                })),
            ),
            Self::TaskCreate => (
                "Create one task on the owner's board, in state todo, recorded as created by you. Use it only when the owner asks for a task. The result is the created task; say it was created only when the result shows it. For a weekday or a relative date, read today's date with tasks_read first.",
                json!({
                    "type": "object",
                    "properties": {
                        "title": {"type": "string", "description": "what to do, in the owner's words, at most 200 characters"},
                        "description": {"type": "string", "description": "details, at most 4000 characters"},
                        "category": {"type": "string", "description": "a short lowercase category such as factures, maison or achats"},
                        "due_at": {"type": "string", "description": "a date YYYY-MM-DD in the owner's zone (due by the end of that day) or an RFC 3339 instant"},
                        "assignee": {"type": "string", "description": "owner (the default) or persona:<id> of a persona: coordinator, budget, ops or shopper"}
                    },
                    "required": ["title", "category"],
                    "additionalProperties": false
                }),
            ),
        };
        json!({"description": description, "parameters": parameters})
    }
}

/// One engine tool. `creator` is the persona a created task is recorded as created by.
struct EngineTool {
    kind: Kind,
    engine: Engine,
    creator: &'static str,
}

impl Tool for EngineTool {
    fn name(&self) -> &str {
        self.kind.name()
    }

    fn schema(&self) -> Value {
        self.kind.schema()
    }

    fn call<'a>(
        &'a self,
        args: Value,
        cancel: CancellationToken,
        _cx: &'a ToolContext,
    ) -> Pin<Box<dyn Future<Output = Result<ToolResult, ToolError>> + Send + 'a>> {
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(ToolError::Canceled);
            }
            let now = SystemTime::now();
            let result = match self.kind {
                Kind::TasksRead => {
                    read::<TaskQuery, _, _, _, _>(
                        &self.engine,
                        args,
                        |e, q| e.tasks(q),
                        |e, id| e.task(id),
                    )
                    .await
                }
                Kind::WorkflowsRead => {
                    read::<WorkflowQuery, _, _, _, _>(
                        &self.engine,
                        args,
                        |e, q| e.workflows(q),
                        |e, id| e.workflow(id),
                    )
                    .await
                }
                Kind::RunsRead => {
                    read::<RunQuery, _, _, _, _>(
                        &self.engine,
                        args,
                        |e, q| e.runs(q),
                        |e, id| e.run(id),
                    )
                    .await
                }
                Kind::CardsRead => {
                    read::<CardQuery, _, _, _, _>(
                        &self.engine,
                        args,
                        |e, q| e.cards(q),
                        |e, id| e.card(id),
                    )
                    .await
                }
                Kind::TaskCreate => self.create(args, now).await,
            };
            Ok(match result {
                Ok(body) => {
                    let today = assistant_engine::local_today(now).unwrap_or_default();
                    let output = json!({"today": today, "result": body}).to_string();
                    ToolResult::bounded_ok(&output, MAX_OUTPUT_BYTES)
                }
                Err(Refusal { code, message }) => ToolResult::error(code, message),
            })
        })
    }
}

impl EngineTool {
    async fn create(&self, args: Value, now: SystemTime) -> Result<Value, Refusal> {
        let args: CreateArgs = serde_json::from_value(args)
            .map_err(|error| Refusal::invalid(format!("task_create: {error}")))?;
        let assignee = args.assignee.unwrap_or_else(|| "owner".into());
        if let Some(id) = assignee.strip_prefix("persona:")
            && Persona::conversational(id).is_none()
        {
            let known: Vec<&str> = CONVERSATIONAL.iter().map(|p| p.id()).collect();
            return Err(Refusal::invalid(format!(
                "assignee: no persona {id}; expected one of {}",
                known.join(", ")
            )));
        }
        let task = NewTask {
            title: args.title,
            description: args.description.unwrap_or_default(),
            category: args.category,
            due_at: args.due_at,
            assignee,
        };
        let created = self
            .engine
            .create_task(self.creator, task, now)
            .await
            .map_err(failure)?;
        Ok(json!({"created": true, "task": created}))
    }
}

/// `task_create`'s arguments: exactly these fields. A creator, a state or an id the model
/// names is an unknown field, refused before the engine is called.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateArgs {
    title: String,
    #[serde(default)]
    description: Option<String>,
    category: String,
    #[serde(default)]
    due_at: Option<String>,
    #[serde(default)]
    assignee: Option<String>,
}

/// A list read with query `Q`, or with `{"id"}` alone the one record. Engine reads are short
/// blocking snapshots, run off the async threads.
async fn read<Q, L, D, LF, DF>(
    engine: &Engine,
    args: Value,
    list: LF,
    detail: DF,
) -> Result<Value, Refusal>
where
    Q: DeserializeOwned + Send + 'static,
    L: Serialize,
    D: Serialize,
    LF: FnOnce(&Engine, &Q) -> Result<L, EngineError> + Send + 'static,
    DF: FnOnce(&Engine, &str) -> Result<Option<D>, EngineError> + Send + 'static,
{
    let invalid = Refusal::invalid;
    let id = match args.as_object() {
        Some(object) if object.contains_key("id") => {
            if object.len() != 1 {
                return Err(invalid("give id alone, without filters".into()));
            }
            Some(
                object["id"]
                    .as_str()
                    .ok_or_else(|| invalid("id is a string".into()))?
                    .to_owned(),
            )
        }
        Some(_) => None,
        None => return Err(invalid("the arguments are one JSON object".into())),
    };
    let engine = engine.clone();
    let outcome = match id {
        Some(id) => {
            let read = tokio::task::spawn_blocking(move || {
                detail(&engine, &id).map(|found| (id, found.map(serde_json::to_value)))
            });
            match read.await {
                Ok(Ok((_, Some(Ok(body))))) => Ok(body),
                Ok(Ok((id, None))) => {
                    return Err(Refusal {
                        code: "not_found",
                        message: format!("no record {id}"),
                    });
                }
                Ok(Ok((_, Some(Err(error))))) => Err(EngineError::Store(error.to_string())),
                Ok(Err(error)) => Err(error),
                Err(_) => Err(EngineError::Store("the read stopped".into())),
            }
        }
        None => {
            let query: Q = serde_json::from_value(args).map_err(|e| invalid(e.to_string()))?;
            let read = tokio::task::spawn_blocking(move || {
                list(&engine, &query).map(|page| serde_json::to_value(page))
            });
            match read.await {
                Ok(Ok(Ok(body))) => Ok(body),
                Ok(Ok(Err(error))) => Err(EngineError::Store(error.to_string())),
                Ok(Err(error)) => Err(error),
                Err(_) => Err(EngineError::Store("the read stopped".into())),
            }
        }
    };
    outcome.map_err(failure)
}

/// Why a call returned no body: the tool error the model reads.
struct Refusal {
    code: &'static str,
    message: String,
}

impl Refusal {
    fn invalid(message: String) -> Self {
        Self {
            code: "invalid_arguments",
            message,
        }
    }
}

/// An engine refusal as the tool error the model reads: each diagnostic with its field.
fn failure(error: EngineError) -> Refusal {
    match error {
        EngineError::Invalid(errors) => Refusal::invalid(diagnostics(&errors)),
        other => {
            tracing::error!(error = %other, "engine tool failed");
            Refusal {
                code: "engine_unavailable",
                message: other.to_string(),
            }
        }
    }
}

fn diagnostics(errors: &[Diagnostic]) -> String {
    errors
        .iter()
        .map(|d| format!("{}: {}", d.path, d.message))
        .collect::<Vec<_>>()
        .join("; ")
}

/// The Coordinator service's session hook: installs the engine tools a session may receive.
#[derive(Clone)]
pub struct EngineHooks {
    engine: Engine,
    /// The Coordinator's workspace, where the owner's conversations run.
    owner_workspace: PathBuf,
}

impl std::fmt::Debug for EngineHooks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EngineHooks")
            .field("owner_workspace", &self.owner_workspace)
            .finish_non_exhaustive()
    }
}

impl EngineHooks {
    pub fn new(engine: Engine, owner_workspace: &Path) -> Self {
        Self {
            engine,
            owner_workspace: same_place(owner_workspace),
        }
    }

    /// The engine tools a session gets: the reads always, the writes only in an owner
    /// conversation (not an editor session, in the Coordinator's own workspace).
    pub fn granted(&self, session: &StartedSession) -> Vec<&'static str> {
        let owner = !session.editor && same_place(&session.workspace) == self.owner_workspace;
        READS
            .into_iter()
            .chain(WRITES.into_iter().filter(|_| owner))
            .collect()
    }
}

/// A path as the file system resolves it, or as given when it cannot be resolved.
fn same_place(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

impl SessionHooks for EngineHooks {
    fn configure_actor(&self, _editor: bool, _actor: &mut AgentActor) {}

    fn configure_session_actor(&self, session: &StartedSession, actor: &mut AgentActor) {
        let granted = self.granted(session);
        for kind in Kind::ALL {
            if granted.contains(&kind.name()) {
                actor.registry.register(Box::new(EngineTool {
                    kind,
                    engine: self.engine.clone(),
                    creator: Persona::Coordinator.id(),
                }));
            }
        }
    }
}

#[cfg(test)]
mod tests;
