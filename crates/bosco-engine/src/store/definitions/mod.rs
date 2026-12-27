//! Proposed workflow and source versions. A valid definition becomes one immutable numbered
//! version and one open proposal in a single writer transaction; accepting that proposal checks
//! the version again and activates exactly it. A version of an existing target is made on its
//! active one: once that moves, the proposal can no longer be accepted. A workflow's new version
//! replaces its subscriptions and tool grants, while runs pinned to the old one keep it.
//!
//! A definition that asks for rights (non-empty `inputs`), a persona the host does not know, and
//! any step outside [`SUPPORTED_STEPS`] are refused with a diagnostic, and nothing is stored. A
//! `tool` step names an MCP tool its persona may call now, or one of the host's read-only native
//! tools; accepting the version grants exactly those calls to it. An optional `callable`
//! contract names the personas allowed to execute the workflow and the pinned subset, which is a
//! context choice and never a right. A workflow reads the event only from an approved synthetic
//! kind's payload schema.
#![allow(clippy::disallowed_macros)]

use bosco_core::time::instant;
use std::sync::Arc;

use bosco_api::web::{Diagnostic, ProposalItem, WithdrawnRight, WorkflowRightKind};
use bosco_core::app::WORKFLOW_SERVER;
use bosco_core::definitions::{self, blocks, references, rights, validator};
use bosco_core::display;
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::{Value, json};

use super::effects::ToolTarget;
use super::grants;
use super::source::schema_conflict;
use super::{Store, StoreError};
use crate::ports::agents::PersonaAgents;
use crate::ports::clock::Clock;
use crate::ports::tools::PersonaTools;
use crate::ports::transform::TransformRunner;
use crate::run_questions;
use crate::source::{self, Configuration, SourceState};

pub(crate) mod callable;
pub(crate) mod simulation;

/// A definition as stored: canonical JSON text and its SHA-256 in lowercase hex.
pub(crate) struct StoredDefinition {
    pub(crate) id: String,
    pub(crate) hash: String,
    pub(crate) text: String,
}

impl StoredDefinition {
    /// `value` in its canonical form, stored under `id`.
    pub(crate) fn of(id: &str, value: &serde_json::Value) -> Result<Self, String> {
        let canonical = bosco_core::canonical::encode(value).map_err(|e| e.to_string())?;
        Ok(Self {
            id: id.into(),
            hash: hex::encode(canonical.sha256),
            text: String::from_utf8(canonical.bytes).map_err(|e| e.to_string())?,
        })
    }
}

/// An event kind that carries nothing: a label only, so no expression reads its event. The
/// clock, the recurring clock, a webhook signal and the owner's completion all admit one.
pub(crate) fn payload_less_kind(
    id: &str,
    version: i64,
    label: &str,
) -> Result<StoredDefinition, String> {
    let value = json!({
        "lang": 1, "kind": "event_kind", "id": id, "version": version, "label": label
    });
    StoredDefinition::of(id, &value)
}

/// The step executors a proposed workflow may use: those the engine runs today.
const SUPPORTED_STEPS: &[&str] = &[
    "output",
    "task",
    "if",
    "tool",
    "agent",
    "loop",
    "decide",
    "transform",
    "ask",
    "find_tasks",
    "seen",
    "call",
    "schedule",
];
const TARGET: &str = "workflow";

/// Who prepared a proposal, and in which conversation.
pub(crate) type Author = (String, String);

/// What a proposal did.
#[derive(Debug)]
pub(crate) enum Proposed {
    /// Refused with these diagnostics; nothing was stored.
    Invalid(Vec<Diagnostic>),
    /// The open proposal of the version: a new one, or the one already open for the same
    /// definition on the same base (`reused`).
    Waiting {
        proposal: String,
        version: i64,
        reused: bool,
    },
}

/// What a rollback proposal did.
#[derive(Debug)]
pub(crate) enum RolledBack {
    /// No workflow has this id.
    UnknownWorkflow,
    /// The workflow has no stored version with this number.
    UnknownVersion,
    /// The requested version is the active one, or has exactly its content: nothing was stored.
    AlreadyActive,
    /// The stored version proposed again as a new version, as any modification is.
    Proposed(Proposed),
}

/// What the proposal of a version holds, besides `at`, when it was proposed (Unix milliseconds).
struct Offer {
    version: i64,
    /// The active version it was made on.
    base: Option<i64>,
}

impl Offer {
    fn read(content: &str) -> Option<Self> {
        let value: Value = serde_json::from_str(content).ok()?;
        Some(Self {
            version: value["version"].as_i64()?,
            base: value["base"].as_i64(),
        })
    }
}

/// The proposal of a workflow or source version.
struct Offered {
    kind: &'static str,
    target: String,
    offer: Offer,
    open: bool,
}

/// What a proposal offers, as it stands now.
pub(crate) struct OfferedDefinition {
    pub(crate) target_kind: &'static str,
    pub(crate) target_id: String,
    pub(crate) version: i64,
    pub(crate) base_version: Option<i64>,
    pub(crate) definition: String,
    pub(crate) base_definition: Option<String>,
    /// Whether the workflow it changes is retired.
    pub(crate) retired: bool,
    /// Why an open proposal can no longer be accepted; empty otherwise.
    pub(crate) problems: Vec<Diagnostic>,
}

/// The stored definition `text`, when it is one in its canonical form and still hashes to `hash`:
/// nothing is read from a row altered since its approval.
pub(crate) fn intact(text: &str, hash: &str) -> Option<Value> {
    let (value, canonical) = definitions::parse(text.as_bytes()).ok()?;
    (canonical.bytes == text.as_bytes() && hex::encode(canonical.sha256) == hash).then_some(value)
}

fn diagnostic(code: &str, path: &str, message: &str) -> Diagnostic {
    Diagnostic {
        code: code.into(),
        path: path.into(),
        step_id: None,
        message: message.into(),
    }
}

/// What the engine knows of its host when it checks a definition: the personas it runs, and
/// its MCP tools as each persona may call them now (none when the host gave no port).
#[derive(Clone)]
pub(crate) struct Host {
    pub(crate) personas: Vec<String>,
    pub(crate) tools: Option<Arc<dyn PersonaTools>>,
    /// The personas it serves now, for `agent` steps (none when the host gave no port).
    pub(crate) agents: Option<Arc<dyn PersonaAgents>>,
    pub(crate) models: Option<Arc<dyn crate::ports::models::Models>>,
    /// The N1 worker, for `transform` steps (none when the host gave no port).
    pub(crate) transforms: Option<Arc<dyn TransformRunner>>,
    /// The model a proposed `decide` step without one runs on: the owner's configured workflow
    /// decision model, or the built-in default.
    pub(crate) decision_model: String,
}

/// A tool a definition's steps name, as the host describes it to the workflow's persona now.
struct DescribedTool {
    server: String,
    name: String,
    input_schema: Option<Value>,
}

/// The tools `definition`'s steps call that its persona may call now; a step naming any other
/// tool is refused by the validator.
fn described_tools(definition: &Value, host: &Host) -> Vec<DescribedTool> {
    let Some(tools) = host.tools.as_deref() else {
        return Vec::new();
    };
    let persona = definition["persona"].as_str().unwrap_or_default();
    let steps = blocks::all(&definition["steps"]);
    let called = steps.iter().filter_map(|step| {
        let tool = step.get("tool")?;
        match tool.get("native") {
            Some(native) => Some((rights::NATIVE_SERVER, native.as_str()?)),
            None => Some((tool["server"].as_str()?, tool["name"].as_str()?)),
        }
    });
    // Those a persona's turn may call, each by its exact name.
    let listed = steps
        .iter()
        .filter_map(|step| step["agent"]["tools"].as_array())
        .flatten()
        .filter_map(|tool| {
            tool.as_str()?
                .strip_prefix(validator::AGENT_MCP_TOOL_PREFIX)?
                .split_once('/')
        });
    called
        .chain(listed)
        .filter_map(|(server, name)| {
            let described = tools.describe(persona, server, name)?;
            Some(DescribedTool {
                server: server.to_owned(),
                name: name.to_owned(),
                input_schema: described.input_schema,
            })
        })
        .collect()
}

/// What the steps of the stored `definition` need and this host no longer offers, each named in
/// French: a decision model, a tool, the persona an agent step runs, the N1 worker.
pub(super) fn missing_capabilities(definition: &Value, host: &Host) -> Vec<String> {
    let persona = definition["persona"].as_str().unwrap_or_default();
    let described = described_tools(definition, host);
    let mut missing = std::collections::BTreeSet::new();
    for step in blocks::all(&definition["steps"]) {
        if let Some(model) = step["model"].as_str()
            && step.get("decide").is_some()
            && !host
                .models
                .as_ref()
                .is_some_and(|port| port.supports(model))
        {
            missing.insert(format!("le modèle {model}"));
        }
        if let Some(tool) = step.get("tool") {
            let (server, name) = match tool["native"].as_str() {
                Some(native) => (rights::NATIVE_SERVER, Some(native)),
                None => (
                    tool["server"].as_str().unwrap_or_default(),
                    tool["name"].as_str(),
                ),
            };
            let name = name.unwrap_or_default();
            if !described
                .iter()
                .any(|t| t.server == server && t.name == name)
            {
                missing.insert(match server.strip_prefix(WORKFLOW_SERVER) {
                    Some(id) => format!("l’action {name} de l’app {id}"),
                    None => format!("l’outil {server}/{name}"),
                });
            }
        }
        if step.get("agent").is_some()
            && !host
                .agents
                .as_ref()
                .is_some_and(|agents| agents.serves(persona))
        {
            missing.insert(format!("l’agent du persona {persona}"));
        }
        if step.get("transform").is_some()
            && !host
                .transforms
                .as_ref()
                .is_some_and(|runner| runner.available().is_ok())
        {
            missing.insert("le worker des programmes N1".to_owned());
        }
    }
    missing.into_iter().collect()
}

/// What a proposal is checked against: approved event kinds as `kind@version`, the payload
/// schema of each approved synthetic kind, and every workflow as `(id, queued)`.
struct Catalogue {
    kinds: Vec<String>,
    event_schemas: Vec<(String, Value)>,
    workflows: Vec<(String, bool)>,
    callees: std::collections::BTreeMap<String, Value>,
}

fn catalogue(tx: &Transaction<'_>) -> rusqlite::Result<Catalogue> {
    let kinds = tx
        .prepare(
            "SELECT target_id || '@' || version FROM definition_version
             WHERE target_kind='event_kind' ORDER BY target_id, version",
        )?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    // Only a kind whose payload the server builds from a closed schema is readable by a
    // workflow today: synthetic ones and the owner's notes (`notes`).
    let event_schemas = tx
        .prepare(
            "SELECT target_id || '@' || version, json_extract(definition,'$.payload') FROM definition_version
             WHERE target_kind='event_kind'
               AND (json_extract(definition,'$.synthetic') IS 1 OR json_extract(definition,'$.server_built') IS 1)
               AND json_type(definition,'$.payload')='object'
             ORDER BY target_id, version",
        )?
        .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?
        .into_iter()
        .filter_map(|(kind, schema)| Some((kind, serde_json::from_str(&schema).ok()?)))
        .collect();
    let workflows = tx
        .prepare("SELECT id, mode='queued' FROM workflow ORDER BY id")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<Vec<(String, bool)>>>()?;
    let callees = tx
        .prepare(
            "SELECT w.id,d.definition FROM workflow w JOIN definition_version d
        ON d.target_kind='workflow' AND d.target_id=w.id AND d.version=w.active_version",
        )?
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?
        .into_iter()
        .filter_map(|(id, text)| Some((id, serde_json::from_str(&text).ok()?)))
        .collect();
    Ok(Catalogue {
        kinds,
        event_schemas,
        workflows,
        callees,
    })
}

/// The validator's diagnostics for `bytes` against the current catalogue. `event` is typed only
/// from an approved synthetic kind's payload schema, never from a caller's claim.
fn validate(
    bytes: &[u8],
    catalogue: &Catalogue,
    tools: &[DescribedTool],
    host: &Host,
    check_ports: bool,
) -> Vec<Diagnostic> {
    let kinds: Vec<&str> = catalogue.kinds.iter().map(String::as_str).collect();
    let event_schemas: Vec<(&str, &Value)> = catalogue
        .event_schemas
        .iter()
        .map(|(kind, schema)| (kind.as_str(), schema))
        .collect();
    let candidate_id = definitions::parse_deciding_on(bytes, &host.decision_model)
        .ok()
        .and_then(|(definition, _)| definition["id"].as_str().map(str::to_owned));
    let workflows: Vec<references::Workflow<'_>> = catalogue
        .workflows
        .iter()
        .filter(|(id, _)| Some(id.as_str()) != candidate_id.as_deref())
        .map(|(id, queued)| references::Workflow {
            id,
            queued: *queued,
            calls: &[],
        })
        .collect();
    let models = if check_ports {
        definitions::parse_deciding_on(bytes, &host.decision_model)
            .ok()
            .map(|(definition, _)| {
                blocks::all(&definition["steps"])
                    .into_iter()
                    .filter_map(|step| {
                        step.get("decide")?;
                        let model = step.get("model")?.as_str()?;
                        host.models
                            .as_ref()
                            .filter(|port| port.supports(model))
                            .map(|_| model.to_owned())
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let models: Vec<&str> = models.iter().map(String::as_str).collect();
    let context = validator::Context {
        reserved_ids: &["event"],
        approved_kinds: &kinds,
        priced_models: &models,
        declared_tools: &[],
        authorized_tools: &[],
        known_inputs: &[],
        event_schemas: &event_schemas,
        other_workflows: &workflows,
        supported_kinds: SUPPORTED_STEPS,
        tools: &tools
            .iter()
            .map(|t| validator::Tool {
                server: &t.server,
                name: &t.name,
                input_schema: t.input_schema.as_ref(),
            })
            .collect::<Vec<_>>(),
    };
    let mut errors: Vec<Diagnostic> =
        validator::validate_with_callees(bytes, &context, &host.decision_model, &catalogue.callees)
            .into_iter()
            .map(|d| Diagnostic {
                code: d.code.into(),
                path: d.path,
                step_id: d.step_id,
                message: d.message,
            })
            .collect();
    if !check_ports {
        // Host capability availability is a live port's answer, never an inert replay fact; an
        // inert check still validates the full definition shape and all other diagnostics.
        errors.retain(|error| {
            !matches!(
                error.code.as_str(),
                "unavailable_tool" | "unavailable_model"
            )
        });
    }
    errors
}

/// Every step of `definition`, and of the workflows it reaches, that hands data to a model, as
/// seen from the persona `of`: a `decide` step's model, and the model of another persona whose
/// step or task it is. Answers `(workflow, step, model)`.
pub(crate) fn hands(
    definition: &Value,
    of: &str,
    callees: &std::collections::BTreeMap<String, Value>,
    model_of: &dyn Fn(&str) -> Option<String>,
) -> Vec<(String, String, String)> {
    let mut reached = vec![definition];
    let mut seen = std::collections::BTreeSet::new();
    let mut found = Vec::new();
    while let Some(workflow) = reached.pop() {
        let persona = workflow["persona"].as_str().unwrap_or_default();
        for step in definitions::blocks::all(&workflow["steps"]) {
            let mut hand = |model: String| {
                found.push((
                    workflow["id"].as_str().unwrap_or_default().to_owned(),
                    step["id"].as_str().unwrap_or_default().to_owned(),
                    model,
                ));
            };
            if step.get("decide").is_some()
                && let Some(model) = step["model"].as_str()
            {
                hand(model.to_owned());
            }
            if step.get("agent").is_some()
                && persona != of
                && let Some(model) = model_of(persona)
            {
                hand(model);
            }
            // A task made for another persona is read by that persona's model.
            if let Some(assignee) = step
                .pointer("/task/create/assignee")
                .and_then(Value::as_str)
                .and_then(|assignee| assignee.strip_prefix("persona:"))
                && assignee != of
                && let Some(model) = model_of(assignee)
            {
                hand(model);
            }
            let listed = step
                .pointer("/agent/tools")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|tool| {
                    tool.as_str()?
                        .strip_prefix(validator::AGENT_WORKFLOW_TOOL_PREFIX)
                });
            for id in step
                .pointer("/call/workflow")
                .and_then(Value::as_str)
                .into_iter()
                .chain(listed)
            {
                if seen.insert(id.to_owned())
                    && let Some(callee) = callees.get(id)
                {
                    reached.push(callee);
                }
            }
        }
    }
    found
}

/// The first step that would hand what `of`, restricted to `only`, reads to another model.
pub(crate) fn other_reader(
    definition: &Value,
    of: &str,
    only: &str,
    callees: &std::collections::BTreeMap<String, Value>,
    model_of: &dyn Fn(&str) -> Option<String>,
) -> Option<(String, String)> {
    hands(definition, of, callees, model_of)
        .into_iter()
        .find(|(_, _, model)| model != only)
        .map(|(_, step, model)| (step, model))
}

/// Why a run stops before handing a restricted persona's data to another model, for the owner.
pub(crate) fn other_reader_words(persona: &str, only: &str, model: &str) -> String {
    format!(
        "« {persona} » n’est lu que par son modèle ({only}) : ce pas irait à {model}, qui n’a rien reçu."
    )
}

/// The longest a workflow may wait for its clock instant: a year.
const MAX_CLOCK_WAIT_MS: i64 = 366 * 24 * 60 * 60 * 1_000;

/// The checks the validator cannot make: the linked persona is one the host runs, a task's
/// literal assignee names the owner or a persona this host serves, an agent or transform step
/// has a runnable host port.
fn engine_checks(
    value: &Value,
    catalogue: &Catalogue,
    host: &Host,
    now_ms: i64,
    check_ports: bool,
) -> Vec<Diagnostic> {
    let personas = &host.personas;
    let restricted = value["persona"].as_str().and_then(|persona| {
        let only = host.agents.as_ref()?.only_model(persona)?;
        Some((persona, only))
    });
    let mut refused = Vec::new();
    if let Some((persona, only)) = restricted
        && let Some((step, model)) = other_reader(value, persona, &only, &catalogue.callees, &|p| {
            host.agents.as_ref()?.kept_to(p)
        })
    {
        refused.push(diagnostic(
            "other_model",
            "/steps",
            &format!(
                "persona {persona:?} may only be read by its own model {only:?}, and step \
                 {step:?} would hand its data to {model:?}. Use a written condition (if), or an \
                 agent step of this persona; the owner can also switch « N'utiliser que ce \
                 modèle » off on the persona's page."
            ),
        ));
    }
    let mut errors = refused;
    // A clock instant is checked against the time of the transaction that stores or activates
    // the version: never one already past, so nothing runs because a question waited.
    if let Some((_, at_ms)) = validator::clock_instant(value) {
        if at_ms <= now_ms {
            errors.push(diagnostic(
                "instant_passed",
                "/subscribe/0/at",
                "the instant has passed: give a later one",
            ));
        } else if at_ms - now_ms > MAX_CLOCK_WAIT_MS {
            errors.push(diagnostic(
                "instant_too_far",
                "/subscribe/0/at",
                "the instant is more than a year away",
            ));
        }
    }
    let persona = value["persona"].as_str().unwrap_or_default();
    if !personas.iter().any(|known| known == persona) {
        errors.push(diagnostic(
            "unknown_persona",
            "/persona",
            &format!(
                "no persona {persona:?}; expected one of {}. For a new one, propose it with persona_propose, wait until the owner has accepted it and Bosco serves it, then propose this workflow again",
                personas.join(", ")
            ),
        ));
    }
    // The callable allowlist and pinned subset name personas the host serves; the linked persona
    // is checked above and is never read as an execute right.
    if let Some(stored) = value.get("callable") {
        for list in ["allow", "pin"] {
            let Some(items) = stored.get(list).and_then(Value::as_array) else {
                continue;
            };
            for (i, item) in items.iter().enumerate() {
                let candidate = item.as_str().unwrap_or_default();
                if !personas.iter().any(|known| known == candidate) {
                    errors.push(diagnostic(
                        "unknown_callable_persona",
                        &format!("/callable/{list}/{i}"),
                        &format!(
                            "no persona {candidate:?}; expected one of {}",
                            personas.join(", ")
                        ),
                    ));
                }
            }
        }
    }
    // A task step names its assignee literally: `owner`, or a persona this host serves as
    // `persona:<id>`. The creator is still the workflow's own persona recorded by the driver,
    // never taken from the definition. This check runs at proposal and again at approval.
    for step in blocks::all(&value["steps"]) {
        let Some(assignee) = step
            .pointer("/task/create/assignee")
            .and_then(Value::as_str)
        else {
            continue;
        };
        let known = match assignee.strip_prefix("persona:") {
            Some(id) => personas.iter().any(|persona| persona == id),
            None => assignee == "owner",
        };
        if !known {
            let id = step["id"].as_str().unwrap_or_default();
            errors.push(Diagnostic {
                code: "unknown_assignee".into(),
                path: "/steps".into(),
                step_id: Some(id.to_owned()),
                message: format!(
                    "task step {id:?} assigns to {assignee:?}; expected \"owner\" or \"persona:<id>\" with one of {}",
                    personas.join(", ")
                ),
            });
        }
    }
    if check_ports {
        // An agent step runs the workflow's own persona: one this host serves now.
        let runs_agent = blocks::all(&value["steps"])
            .into_iter()
            .any(|step| step.get("agent").is_some());
        if runs_agent
            && !host
                .agents
                .as_ref()
                .is_some_and(|agents| agents.serves(persona))
        {
            errors.push(diagnostic(
                "unavailable_persona",
                "/persona",
                &format!("an agent step runs {persona:?}, which this host does not serve now"),
            ));
        }
        // A transform step runs in the host's supervised worker, one process per run: at proposal
        // and again at approval the runner must be configured and its binary reachable, so a
        // workflow never activates against a worker that is absent or unbootable. The path the
        // reason names is the host's own local configuration, never secret data.
        if let Some(step) = blocks::all(&value["steps"])
            .into_iter()
            .find(|step| step.get("transform").is_some())
        {
            let id = step["id"].as_str().unwrap_or_default();
            let refused = match host.transforms.as_deref() {
                None => Some("the host gave the engine no N1 worker".to_owned()),
                Some(runner) => runner.available().err(),
            };
            if let Some(reason) = refused {
                errors.push(diagnostic(
                    "transform_unavailable",
                    "/steps",
                    &format!(
                        "transform step {id:?} needs the N1 worker, which is unavailable now: {reason}"
                    ),
                ));
            }
        }
    }
    errors
}

/// A `kanban.owner_done@1` subscription names a task that is, in the transaction storing or
/// activating the version, an ordinary task to do at exactly the revision named: a task already
/// finished, reopened or edited since the owner read it is refused, so a version is never
/// activated for a transition that cannot come, or for one that came before its approval.
fn task_binding_checks(tx: &Transaction<'_>, value: &Value) -> rusqlite::Result<Vec<Diagnostic>> {
    let Some((task, revision)) = validator::owner_done_binding(value) else {
        return Ok(Vec::new());
    };
    let row: Option<(String, String, i64)> = tx
        .query_row(
            "SELECT kind, state, revision FROM task WHERE id=?1",
            [&task],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let refused = match row {
        None => Some(("unknown_task", format!("no task {task:?}"))),
        Some((kind, _, _)) if kind != "task" => Some((
            "unsupported_task",
            format!("{task:?} is not an ordinary task (a suggestion or an incident)"),
        )),
        Some((_, state, _)) if state != "todo" => {
            Some(("task_not_todo", format!("{task:?} is {state}, not to do")))
        }
        Some((_, _, current)) if u64::try_from(current).ok() != Some(revision) => Some((
            "task_revision_changed",
            format!(
                "{task:?} is at revision {current}, not {revision}: it changed since it was read"
            ),
        )),
        Some(_) => None,
    };
    Ok(refused
        .map(|(code, message)| vec![diagnostic(code, "/subscribe/0", &message)])
        .unwrap_or_default())
}

/// The active version a modification is based on: its number, hash and parsed definition.
struct Base {
    version: i64,
    hash: String,
}

enum BaseLookup {
    /// No workflow has this id: the proposal creates a new one.
    New,
    /// The workflow exists at this active version: the proposal replaces it.
    Modification(Base),
    /// A workflow row exists without a readable active version; it cannot be modified.
    Broken,
}

/// The active version of workflow `id`, read in the proposal or approval transaction.
fn workflow_base(tx: &Transaction<'_>, id: &str) -> rusqlite::Result<BaseLookup> {
    let active: Option<Option<i64>> = tx
        .query_row(
            "SELECT active_version FROM workflow WHERE id=?1",
            [id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(Some(version)) = active else {
        return Ok(if active.is_none() {
            BaseLookup::New
        } else {
            BaseLookup::Broken
        });
    };
    let stored: Option<String> = tx
        .query_row(
            "SELECT content_hash FROM definition_version
             WHERE target_kind=?1 AND target_id=?2 AND version=?3",
            params![TARGET, id, version],
            |row| row.get(0),
        )
        .optional()?;
    Ok(stored.map_or(BaseLookup::Broken, |hash| {
        BaseLookup::Modification(Base { version, hash })
    }))
}

/// A parsed definition validated against the current catalogue, with the active version it would
/// replace (none for a new workflow or source).
struct Checked {
    value: Value,
    canonical: bosco_core::canonical::Canonical,
    base: Option<Base>,
    target_kind: &'static str,
    target_id: String,
}

/// The active version of HTTP input source `target_id`, read in the proposal or approval
/// transaction.
fn source_base(tx: &Transaction<'_>, target_id: &str) -> rusqlite::Result<BaseLookup> {
    let row: Option<(String, String)> = tx
        .query_row(
            "SELECT kind, configuration FROM source WHERE id=?1",
            [target_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((kind, text)) = row else {
        return Ok(BaseLookup::New);
    };
    if kind != source::SOURCE_KIND {
        return Ok(BaseLookup::Broken);
    }
    let Some(configuration) = Configuration::parse(&text) else {
        return Ok(BaseLookup::Broken);
    };
    let version = configuration.active_version;
    let stored: Option<String> = tx
        .query_row(
            "SELECT content_hash FROM definition_version
             WHERE target_kind=?1 AND target_id=?2 AND version=?3",
            params![source::TARGET_KIND, target_id, version],
            |row| row.get(0),
        )
        .optional()?;
    Ok(stored.map_or(BaseLookup::Broken, |hash| {
        BaseLookup::Modification(Base { version, hash })
    }))
}

/// The checks every proposal and every acceptance repeat: a parsed workflow or source, valid
/// against the current catalogue. A modification carries the active version it replaces; a
/// target row without a usable active version is refused. A source runs only the source rules
/// (no persona, no subscriptions, no tool grants); a workflow keeps its own checks.
fn checked(
    tx: &Transaction<'_>,
    bytes: &[u8],
    host: &Host,
    now_ms: i64,
    expected_kind: &'static str,
    check_ports: bool,
) -> rusqlite::Result<Result<Checked, Vec<Diagnostic>>> {
    let (value, canonical) = match definitions::parse_deciding_on(bytes, &host.decision_model) {
        Ok(parsed) => parsed,
        Err(_) => {
            return Ok(Err(vec![diagnostic(
                "parse",
                "",
                "not a lang 1 definition: one JSON object with lang, kind and id, no duplicate keys, integer numbers only",
            )]));
        }
    };
    let id = value["id"].as_str().unwrap_or_default();
    let document_kind = value["kind"].as_str().unwrap_or_default();
    if document_kind != expected_kind {
        let message = if expected_kind == source::KIND {
            "only a source definition can be proposed here"
        } else {
            "only a workflow definition can be proposed here"
        };
        return Ok(Err(vec![diagnostic("unsupported_kind", "/kind", message)]));
    }
    let (target_kind, target_id, base) = if expected_kind == source::KIND {
        let target_id = source::target_id(id);
        let base = match source_base(tx, &target_id)? {
            BaseLookup::New => None,
            BaseLookup::Broken => {
                return Ok(Err(vec![diagnostic(
                    "modification_unsupported",
                    "/id",
                    "the existing source has no readable active version to modify",
                )]));
            }
            BaseLookup::Modification(base) => Some(base),
        };
        (source::TARGET_KIND, target_id, base)
    } else {
        let base = match workflow_base(tx, id)? {
            BaseLookup::New => None,
            BaseLookup::Broken => {
                return Ok(Err(vec![diagnostic(
                    "modification_unsupported",
                    "/id",
                    "the existing workflow has no readable active version to modify",
                )]));
            }
            BaseLookup::Modification(base) => Some(base),
        };
        (TARGET, id.to_owned(), base)
    };
    let catalogue = catalogue(tx)?;
    let errors = if expected_kind == source::KIND {
        validate(bytes, &catalogue, &[], host, check_ports)
    } else {
        // A tool step's right is the only one a proposal may ask for: no declared input.
        if !rights::inputs(&value).is_empty() {
            return Ok(Err(vec![diagnostic(
                "unsupported_rights_delta",
                "/inputs",
                "a proposal that asks for inputs is not supported yet; keep inputs empty",
            )]));
        }
        let tools = if check_ports {
            described_tools(&value, host)
        } else {
            Vec::new()
        };
        let mut errors = validate(bytes, &catalogue, &tools, host, check_ports);
        if errors.is_empty() {
            errors = engine_checks(&value, &catalogue, host, now_ms, check_ports);
        }
        if errors.is_empty() {
            errors = task_binding_checks(tx, &value)?;
        }
        if errors.is_empty() {
            errors = super::webhook::source_binding_checks(tx, &value)?;
        }
        errors
    };
    if !errors.is_empty() {
        return Ok(Err(errors));
    }
    Ok(Ok(Checked {
        value,
        canonical,
        base,
        target_kind,
        target_id,
    }))
}

/// Never reached in a committed state: aborts the transaction so nothing of it is kept.
fn abort(reason: &'static str) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(reason.into())
}

impl Store {
    /// Propose `bytes` as a new workflow, or a new version of the one its id names, under the
    /// proposal `proposal`; `base` refuses it when the active version has moved from it.
    pub(crate) async fn propose_workflow(
        &self,
        bytes: Vec<u8>,
        proposal: String,
        author: Option<Author>,
        clock: Arc<dyn Clock>,
        host: Host,
        base: Option<(String, u64)>,
    ) -> Result<Proposed, StoreError> {
        self.write(move |tx| {
            if let Some((id, version)) = base {
                let active = tx
                    .query_row(
                        "SELECT active_version FROM workflow WHERE id=?1 AND state='enabled'",
                        [&id],
                        |row| row.get::<_, i64>(0),
                    )
                    .optional()?;
                if active.and_then(|number| u64::try_from(number).ok()) != Some(version) {
                    return Ok(Proposed::Invalid(vec![diagnostic(
                        "stale_base",
                        "/id",
                        "the active workflow changed before it could be proposed",
                    )]));
                }
            }
            propose(tx, &bytes, proposal, author, clock.as_ref(), &host, TARGET)
        })
        .await
    }

    /// [`Store::propose_workflow`] for a source definition.
    pub(crate) async fn propose_source(
        &self,
        bytes: Vec<u8>,
        proposal: String,
        author: Option<Author>,
        clock: Arc<dyn Clock>,
        host: Host,
    ) -> Result<Proposed, StoreError> {
        self.write(move |tx| {
            propose(
                tx,
                &bytes,
                proposal,
                author,
                clock.as_ref(),
                &host,
                source::KIND,
            )
        })
        .await
    }

    /// Propose version `version` of workflow `id` again, as the next version based on the active
    /// one. The stored version, the active version and the proposal are read and written in one
    /// writer transaction, so a version that activates meanwhile cannot make the proposal's base
    /// differ from the one the already-active check used.
    pub(crate) async fn propose_workflow_rollback(
        &self,
        id: String,
        version: i64,
        proposal: String,
        clock: Arc<dyn Clock>,
        host: Host,
    ) -> Result<RolledBack, StoreError> {
        self.write(move |tx| propose_rollback(tx, &id, version, proposal, clock.as_ref(), &host))
            .await
    }

    /// Activate the version the open proposal `id` offers and settle it, in one transaction, at
    /// the clock's time when the writer processes it. `restores` are the withdrawn rights the
    /// owner was shown, which accepting gives back to that version.
    pub(crate) async fn accept_definition(
        &self,
        id: String,
        restores: Vec<WithdrawnRight>,
        clock: Arc<dyn Clock>,
        host: Host,
    ) -> Result<Result<(), Vec<Diagnostic>>, StoreError> {
        self.write(move |tx| {
            let now_ms = run_questions::now_ms(clock.as_ref())
                .ok_or_else(|| abort("the clock is out of range"))?;
            accept(tx, &id, &restores, now_ms, &host)
        })
        .await
    }

    /// The version proposal `id` offers, checked against the home at `now_ms`; `None` when it is
    /// no proposal of a version.
    pub(crate) fn offered_definition(
        &self,
        id: String,
        host: Host,
        now_ms: i64,
    ) -> Result<Option<OfferedDefinition>, StoreError> {
        self.read(move |tx| {
            let Some(offered) = offered(tx, &id)? else {
                return Ok(None);
            };
            let problems = if offered.open {
                acceptable(tx, &offered, &host, now_ms, true)?
                    .err()
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            let Offered {
                kind,
                target,
                offer,
                ..
            } = offered;
            let base_definition = match offer.base {
                Some(base) => Some(version_text(tx, kind, &target, base)?),
                None => None,
            };
            let retired = kind == TARGET
                && tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM workflow WHERE id=?1 AND state='disabled')",
                    [&target],
                    |row| row.get(0),
                )?;
            Ok(Some(OfferedDefinition {
                definition: version_text(tx, kind, &target, offer.version)?,
                target_kind: kind,
                target_id: target,
                version: offer.version,
                base_version: offer.base,
                base_definition,
                retired,
                problems,
            }))
        })
    }
}

/// Proposal `id` when it is a version's.
fn offered(tx: &Transaction<'_>, id: &str) -> rusqlite::Result<Option<Offered>> {
    let row: Option<(String, String, String, String)> = tx
        .query_row(
            "SELECT kind,target,state,content FROM proposal
             WHERE id=?1 AND kind IN ('workflow','source')",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((kind, target, state, content)) = row else {
        return Ok(None);
    };
    Ok(Some(Offered {
        kind: if kind == TARGET {
            TARGET
        } else {
            source::TARGET_KIND
        },
        target,
        offer: Offer::read(&content).ok_or_else(|| abort("an unreadable proposal"))?,
        open: state == "open",
    }))
}

fn version_text(
    tx: &Transaction<'_>,
    kind: &str,
    target: &str,
    version: i64,
) -> rusqlite::Result<String> {
    tx.query_row(
        "SELECT definition FROM definition_version
         WHERE target_kind=?1 AND target_id=?2 AND version=?3",
        params![kind, target, version],
        |row| row.get(0),
    )
}

/// What accepting the offered version would activate, checked against the home as it is now, or
/// why it cannot be. `check_ports` also asks the host what it can still run.
fn acceptable(
    tx: &Transaction<'_>,
    offered: &Offered,
    host: &Host,
    now_ms: i64,
    check_ports: bool,
) -> rusqlite::Result<Result<Checked, Vec<Diagnostic>>> {
    let (active, expected_kind) = if offered.kind == TARGET {
        (workflow_base(tx, &offered.target)?, TARGET)
    } else {
        (source_base(tx, &offered.target)?, source::KIND)
    };
    let active = match active {
        BaseLookup::Modification(base) => Some(base.version),
        BaseLookup::New | BaseLookup::Broken => None,
    };
    // A moved base comes first: the validator would otherwise report the new definition as a
    // conflict, which says less about what happened.
    if active != offered.offer.base {
        return Ok(Err(vec![diagnostic(
            "stale_base",
            "/id",
            "the active version changed since this was proposed",
        )]));
    }
    let text = version_text(tx, offered.kind, &offered.target, offered.offer.version)?;
    let checked = match checked(
        tx,
        text.as_bytes(),
        host,
        now_ms,
        expected_kind,
        check_ports,
    )? {
        Ok(checked) => checked,
        Err(errors) => return Ok(Err(errors)),
    };
    // A source's event kind payload schema is frozen once installed: a version that changes it
    // would redefine what existing subscribers read.
    if offered.kind == source::TARGET_KIND
        && let Some(errors) = schema_conflict(tx, &offered.target, &checked.value)?
    {
        return Ok(Err(errors));
    }
    Ok(Ok(checked))
}

fn accept(
    tx: &Transaction<'_>,
    id: &str,
    restores: &[WithdrawnRight],
    now_ms: i64,
    host: &Host,
) -> rusqlite::Result<Result<(), Vec<Diagnostic>>> {
    let Some(offered) = offered(tx, id)?.filter(|offered| offered.open) else {
        return Ok(Err(vec![diagnostic(
            "not_open",
            "",
            "this proposal is no longer waiting",
        )]));
    };
    let definition = match acceptable(tx, &offered, host, now_ms, true)? {
        Ok(checked) => checked.value,
        Err(errors) => return Ok(Err(errors)),
    };
    let (target, version) = (offered.target.as_str(), offered.offer.version);
    tx.execute(
        "UPDATE definition_version SET approved_at=?4
         WHERE target_kind=?1 AND target_id=?2 AND version=?3",
        params![offered.kind, target, version, now_ms],
    )?;
    if offered.kind == TARGET {
        // A right withdrawn since he read is not among `restores`, and stays withdrawn.
        let restored: Vec<_> = grants::withdrawn_rights(tx, target, &definition)?
            .into_iter()
            .filter(|right| restores.contains(right))
            .collect();
        activate(tx, target, version, &definition, &restored)?;
        for right in &restored {
            grants::journal(
                tx,
                &serde_json::json!({
                    "action": "restored", "actor": "owner", "at": now_ms,
                    "workflow": target, "version": version,
                    "proposal": id, "kind": right.kind, "target": right.target,
                    "withdrawn_at": right.withdrawn_at,
                }),
            )?;
        }
    } else {
        activate_source(tx, target, version, &definition, now_ms)?;
    }
    super::proposals::settle(tx, id, "accepted")?;
    Ok(Ok(()))
}

fn propose(
    tx: &Transaction<'_>,
    bytes: &[u8],
    proposal: String,
    author: Option<Author>,
    clock: &dyn Clock,
    host: &Host,
    expected_kind: &'static str,
) -> rusqlite::Result<Proposed> {
    let now_ms = run_questions::now_ms(clock).ok_or_else(|| abort("the clock is out of range"))?;
    let checked = match checked(tx, bytes, host, now_ms, expected_kind, true)? {
        Ok(checked) => checked,
        Err(errors) => return Ok(Proposed::Invalid(errors)),
    };
    let Checked {
        canonical,
        base,
        target_kind,
        target_id,
        ..
    } = checked;
    let hash = hex::encode(canonical.sha256);
    let base = base.map(|base| base.version);
    let open: Option<(String, String)> = tx
        .query_row(
            "SELECT id,content FROM proposal WHERE state='open' AND kind=?1 AND target=?2",
            params![target_kind, target_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    if let Some((proposal, content)) = open
        && let Some(offer) = Offer::read(&content)
        && offer.base == base
        && tx.query_row(
            "SELECT content_hash=?4 FROM definition_version
             WHERE target_kind=?1 AND target_id=?2 AND version=?3",
            params![target_kind, target_id, offer.version, hash],
            |row| row.get(0),
        )?
    {
        return Ok(Proposed::Waiting {
            proposal,
            version: offer.version,
            reused: true,
        });
    }
    // Every proposal takes the next number, refused ones included: versions are never deleted
    // or reused.
    let version: i64 = tx.query_row(
        "SELECT COALESCE(MAX(version),0)+1 FROM definition_version WHERE target_kind=?1 AND target_id=?2",
        params![target_kind, target_id],
        |row| row.get(0),
    )?;
    let text = String::from_utf8(canonical.bytes).map_err(|_| abort("canonical JSON is UTF-8"))?;
    tx.execute(
        "INSERT INTO definition_version(target_kind,target_id,version,content_hash,definition)
         VALUES (?1,?2,?3,?4,?5)",
        params![target_kind, target_id, version, hash, text],
    )?;
    let what = match (target_kind == TARGET, base) {
        (true, None) => "Nouveau workflow",
        (true, Some(_)) => "Nouvelle version du workflow",
        (false, None) => "Nouvelle source",
        (false, Some(_)) => "Nouvelle version de la source",
    };
    let (persona, conversation) = author.unzip();
    super::proposals::put(
        tx,
        &ProposalItem {
            id: proposal.clone(),
            kind: target_kind.to_owned(),
            summary: format!("{what} « {} »", display::visible(&target_id)),
            target: Some(target_id),
            state: "open".to_owned(),
            persona,
            conversation,
            content: json!({"version": version, "base": base, "at": now_ms}).to_string(),
        },
        None,
    )?;
    Ok(Proposed::Waiting {
        proposal,
        version,
        reused: false,
    })
}

fn propose_rollback(
    tx: &Transaction<'_>,
    id: &str,
    version: i64,
    proposal: String,
    clock: &dyn Clock,
    host: &Host,
) -> rusqlite::Result<RolledBack> {
    let base = match workflow_base(tx, id)? {
        BaseLookup::New => return Ok(RolledBack::UnknownWorkflow),
        BaseLookup::Broken => {
            return Ok(RolledBack::Proposed(Proposed::Invalid(vec![diagnostic(
                "modification_unsupported",
                "/id",
                "the existing workflow has no readable active version to modify",
            )])));
        }
        BaseLookup::Modification(base) => base,
    };
    let stored: Option<(String, String)> = tx
        .query_row(
            "SELECT content_hash, definition FROM definition_version
             WHERE target_kind=?1 AND target_id=?2 AND version=?3",
            params![TARGET, id, version],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((stored_hash, text)) = stored else {
        return Ok(RolledBack::UnknownVersion);
    };
    // A version whose canonical form equals the active one adds nothing to approve, even under
    // another number (a modification once proposed unchanged): compared on the canonical hash,
    // as the proposal would store it.
    let hash = definitions::parse(text.as_bytes())
        .map(|(_, canonical)| hex::encode(canonical.sha256))
        .unwrap_or(stored_hash);
    if version == base.version || hash == base.hash {
        return Ok(RolledBack::AlreadyActive);
    }
    propose(tx, text.as_bytes(), proposal, None, clock, host, TARGET).map(RolledBack::Proposed)
}

/// Install or update the HTTP input source row of an approved source and its event kind. The
/// event kind is installed only when no kind of that identity exists yet (a different installed
/// schema was refused before the approval was recorded); each approval advances the row's
/// generation to its active version and leaves its health untouched.
fn activate_source(
    tx: &Transaction<'_>,
    target_id: &str,
    version: i64,
    definition: &Value,
    now_ms: i64,
) -> rusqlite::Result<()> {
    let installed: Option<String> = tx
        .query_row(
            "SELECT definition FROM definition_version
             WHERE target_kind='event_kind' AND target_id=?1 AND version=?2",
            params![target_id, source::EVENT_KIND_VERSION],
            |row| row.get(0),
        )
        .optional()?;
    if installed.is_none() {
        let kind = source::kind_definition(target_id, definition)
            .map_err(|_| abort("a source's event kind definition did not canonicalize"))?;
        tx.execute(
            "INSERT INTO definition_version(target_kind,target_id,version,content_hash,definition)
             VALUES ('event_kind',?1,?2,?3,?4)",
            params![kind.id, source::EVENT_KIND_VERSION, kind.hash, kind.text],
        )?;
    }
    let row: Option<(String, String)> = tx
        .query_row(
            "SELECT kind, configuration FROM source WHERE id=?1",
            [target_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let generation = match row {
        None => 1,
        Some((kind, text)) if kind == source::SOURCE_KIND => {
            let configuration =
                Configuration::parse(&text).ok_or_else(|| abort("the source row is unreadable"))?;
            configuration.generation.checked_add(1).ok_or(
                rusqlite::Error::IntegralValueOutOfRange(0, configuration.generation),
            )?
        }
        // A row of another kind under this id is never taken over.
        Some(_) => return Err(abort("a source id names another source kind")),
    };
    let configuration = Configuration {
        active_version: version,
        generation,
        state: SourceState::Active,
    };
    let cursor = instant::text(now_ms)
        .ok_or_else(|| abort("a source's approval instant is out of range"))?;
    tx.execute(
        "INSERT INTO source(id,kind,cursor,configuration) VALUES (?1,?2,?3,?4)
         ON CONFLICT(id) DO UPDATE SET cursor=excluded.cursor, configuration=excluded.configuration",
        params![
            target_id,
            source::SOURCE_KIND,
            cursor,
            configuration.text()
        ],
    )?;
    super::source::restart_failures(tx, target_id)
}

/// Install the new workflow, enabled at the proposed version and linked to its persona, and its
/// subscriptions. The persona's row is what admission reads to hold the runs of a paused persona;
/// a persona the engine has not recorded yet starts enabled.
fn activate(
    tx: &Transaction<'_>,
    target_id: &str,
    version: i64,
    definition: &Value,
    restored: &[WithdrawnRight],
) -> rusqlite::Result<()> {
    let mode = definition["mode"].as_str().unwrap_or("parallel");
    let persona = definition["persona"]
        .as_str()
        .ok_or_else(|| abort("a validated workflow names its persona"))?;
    tx.execute(
        "INSERT INTO persona(id,state) VALUES (?1,'enabled') ON CONFLICT(id) DO NOTHING",
        [persona],
    )?;
    // A workflow the owner disabled stays disabled, and three failures no longer invalidate the
    // new version. Runs already pinned to the old version keep its definition.
    tx.execute(
        "INSERT INTO workflow(id,persona_id,mode,state,active_version) VALUES (?1,?2,?3,'enabled',?4)
         ON CONFLICT(id) DO UPDATE SET persona_id=?2, mode=?3, active_version=?4,
           state=CASE WHEN state='disabled' THEN 'disabled' ELSE 'enabled' END, failure_streak=0",
        params![target_id, persona, mode, version],
    )?;
    tx.execute("DELETE FROM subscription WHERE workflow_id=?1", [target_id])?;
    // The version's right to call each tool its steps name: what the dispatch of every call
    // checks, so a later version, or a revocation, never inherits it.
    for target in ToolTarget::all(definition) {
        let (target_kind, tool) = target.right();
        let (kind, name) = (WorkflowRightKind::Tool, target.name());
        // Born revoked when the owner withdrew this tool from the workflow, unless what he
        // accepts now named it.
        let revoked_at = if restored
            .iter()
            .any(|right| right.kind == kind && right.target == name)
        {
            None
        } else {
            grants::withdrawn_at(tx, target_id, kind, &name)?
        };
        tx.execute(
            "INSERT INTO grant_right(id,holder_kind,holder_id,target_kind,target_id,right_name,provenance,definition_kind,definition_id,definition_version,revoked_at)
             VALUES (?1,'workflow',?2,?3,?4,?5,'definition','workflow',?2,?6,?7)",
            params![
                format!("workflow:{}@{}:{}:{tool}", target_id, version, target_kind),
                target_id,
                target_kind,
                tool,
                crate::store::effects::CALL,
                version,
                revoked_at
            ],
        )?;
    }
    // The version's execute grants for the personas its callable contract allows; pins are not
    // rights and derive nothing.
    callable::activate(tx, target_id, version, definition, restored)?;
    for step in blocks::all(&definition["steps"]) {
        if let (Some(id), Some(target)) = (
            step["id"].as_str(),
            step.pointer("/call/workflow").and_then(Value::as_str),
        ) {
            tx.execute(
                "INSERT INTO workflow_call_output_contract
                 SELECT ?1,?2,?3,json_extract(d.definition,'$.outputs')
                 FROM workflow w JOIN definition_version d ON d.target_kind='workflow'
                  AND d.target_id=w.id AND d.version=w.active_version WHERE w.id=?4",
                params![target_id, version, id, target],
            )?;
        }
    }
    for subscription in definition["subscribe"].as_array().into_iter().flatten() {
        let event = subscription["event"].as_str().unwrap_or_default();
        let (kind, version) = event
            .rsplit_once('@')
            .and_then(|(kind, version)| Some((kind, version.parse::<i64>().ok()?)))
            .ok_or_else(|| abort("a validated subscription names kind@version"))?;
        tx.execute(
            "INSERT INTO subscription(workflow_id,kind,kind_version) VALUES (?1,?2,?3)",
            params![target_id, kind, version],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // Given a workflow holding the rights to read natively and to call an MCP tool, both withdrawn
    //   by the owner under the names the rights screen gives them
    // When a later version needing both is activated without either being given back, then one
    //   that gives back only the native right
    // Then the first is born with both revoked, and the second with the MCP one alone
    #[tokio::test]
    async fn a_version_is_born_without_the_tools_the_owner_withdrew() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("engine.db")).unwrap();
        let definition = json!({"persona": "budget", "steps": [
            {"id": "a", "tool": {"native": "read"}},
            {"id": "b", "tool": {"server": "docs", "name": "get"}}
        ]});
        for (version, given_back) in [(1, None), (2, None), (3, Some("native:read"))] {
            let definition = definition.clone();
            store
                .write(move |tx| {
                    tx.execute(
                        "INSERT INTO definition_version(target_kind,target_id,version,content_hash,definition) VALUES ('workflow','w',?1,?2,'{}')",
                        params![version, format!("hash-{version}")],
                    )?;
                    let restored: Vec<_> = given_back
                        .into_iter()
                        .map(|target: &str| WithdrawnRight {
                            kind: WorkflowRightKind::Tool,
                            target: target.into(),
                            withdrawn_at: 5,
                        })
                        .collect();
                    activate(tx, "w", version, &definition, &restored)
                })
                .await
                .unwrap();
            if version == 1 {
                for target in ["native:read", "docs/get"] {
                    let withdrawn = store
                        .withdraw_workflow_right(
                            "w".into(),
                            WorkflowRightKind::Tool,
                            target.into(),
                            5,
                        )
                        .await
                        .unwrap();
                    assert!(withdrawn, "{target}");
                }
            }
        }
        let held = store
            .read(|tx| {
                tx.prepare(
                    "SELECT definition_version, target_kind, revoked_at IS NULL FROM grant_right
                     ORDER BY definition_version, target_kind",
                )?
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
                .collect::<rusqlite::Result<Vec<(i64, String, bool)>>>()
            })
            .unwrap();
        let row = |version, kind: &str, held| (version, kind.to_owned(), held);
        assert_eq!(
            held,
            [
                row(1, "mcp_tool", false),
                row(1, "native_tool", false),
                row(2, "mcp_tool", false),
                row(2, "native_tool", false),
                row(3, "mcp_tool", false),
                row(3, "native_tool", true),
            ]
        );
    }
}
