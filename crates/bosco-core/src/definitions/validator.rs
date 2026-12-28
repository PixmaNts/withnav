//! What a definition means, checked before the owner is asked to accept it: every fault of a
//! readable workflow or source is listed together, each at the field it is written in.

mod callable;
mod steps;
mod subscriptions;
mod tasks;
mod walk;

use super::workflow::{self, Workflow};
use super::{blocks, source};
use crate::canonical::pointer;
use crate::n0::schema;
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};

pub use subscriptions::{clock_instant, cron_schedule, owner_done_binding, webhook_binding};

/// What the host knows that a definition is checked against.
pub struct Context<'a> {
    /// The event kinds a workflow may subscribe to, as `kind@version`.
    pub approved_kinds: &'a [&'a str],
    /// The decision models that can answer now.
    pub priced_models: &'a [&'a str],
    /// The payload schema of each approved event kind that has one, as `kind@version`. `event`
    /// is visible to expressions only when the workflow subscribes to exactly one kind and that
    /// kind is here: its type then comes from the approved schema, never from the caller.
    pub event_schemas: &'a [(&'a str, &'a Value)],
    /// The MCP and native tools the workflow's persona may call now, as its host describes them.
    pub tools: &'a [Tool<'a>],
}

/// A tool a workflow's persona may call: its server id ([`super::rights::NATIVE_SERVER`] for a
/// native tool), its own name there, and the input schema advertised for it, when there is one.
#[derive(Clone, Copy, Debug)]
pub struct Tool<'a> {
    pub server: &'a str,
    pub name: &'a str,
    pub input_schema: Option<&'a Value>,
}

/// One fault of a definition: a stable code, the JSON Pointer of the culprit, the step it belongs
/// to when it belongs to one, and a message the author can act on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub code: &'static str,
    /// JSON Pointer into the document, as the author wrote it.
    pub path: String,
    pub step_id: Option<String>,
    pub message: String,
}

pub(super) fn diag(
    code: &'static str,
    path: &str,
    step: Option<&str>,
    message: &str,
) -> Diagnostic {
    Diagnostic {
        code,
        path: path.into(),
        step_id: step.map(str::to_owned),
        message: message.into(),
    }
}

/// The native tools an `agent` step may list that only read.
pub const AGENT_READ_ONLY_TOOLS: [&str; 3] = ["read", "grep", "glob"];
/// The native tools a `tool` step may call: those that only read, on the machine or on the web.
/// Closed: the step runs with nobody watching and no model judging, so a tool that writes or runs
/// commands is refused when the version is proposed.
pub const STEP_NATIVE_TOOLS: [&str; 4] = {
    let [read, grep, glob] = AGENT_READ_ONLY_TOOLS;
    [read, grep, glob, "fetch"]
};
/// What an `agent` step's tool entry starts with to name a callable workflow instead of a native
/// tool.
pub const AGENT_WORKFLOW_TOOL_PREFIX: &str = "workflow:";
/// What starts the name of one MCP tool an agent step lists: `mcp:<server>/<tool>`, never a whole
/// server.
pub const AGENT_MCP_TOOL_PREFIX: &str = "mcp:";

/// The computation budget a `transform` step gets when it sets none. Matches the worker's
/// `DEFAULT_CPU_MS` (one second of Monty execution).
pub const DEFAULT_TRANSFORM_CPU_MS: u64 = 1_000;
/// The address space a `transform` step gets when it sets none. Matches the worker's
/// `DEFAULT_MEMORY_BYTES` (64 MiB).
pub const DEFAULT_TRANSFORM_MEMORY_BYTES: u64 = 64 * 1024 * 1024;
/// The reply ceiling a `transform` step gets when it sets none. Matches the worker's
/// `DEFAULT_OUTPUT_BYTES` (1 MiB).
pub const DEFAULT_TRANSFORM_OUTPUT_BYTES: u64 = 1024 * 1024;

/// The longest `transform` or source program accepted, in bytes. Matches the N1 worker's
/// `MAX_PROGRAM_BYTES` (`crates/bosco-n1-worker/src/protocol.rs`): its parse and compile run
/// outside Monty's checkpoint budget, so only a small source cap keeps that window bounded.
/// `bosco-core` never parses the program; the worker does, at execution.
pub(super) const MAX_PROGRAM_BYTES: usize = 64 * 1024;
/// The most containers (arrays or objects) a result field may nest.
pub(super) const MAX_RESULT_CONTAINERS: usize = 3;
/// The most bytes of a tool's text a `tool` step may keep. The step's stored result is limited to
/// 64 KiB of JSON, where a line break or a quote takes two bytes, so half of it holds any ordinary
/// text; one made of control characters can still exceed it, and then fails the step.
pub(crate) const MAX_TOOL_TEXT_BYTES: i64 = 32_000;
/// The most runs a workflow may admit in one Paris day.
const MAX_RUNS_PER_DAY: i64 = 1000;

/// Parse and validate a workflow or source document. No definition hash or storage state is
/// changed here.
pub fn validate(bytes: &[u8], context: &Context<'_>) -> Vec<Diagnostic> {
    validate_with_callees(
        bytes,
        context,
        super::DEFAULT_DECISION_MODEL,
        &BTreeMap::new(),
    )
}

/// [`validate`] for a definition parsed with `decision_model` as its `decide` steps' default, as
/// the proposal is ([`super::parse_deciding_on`]), with the approved definitions of the workflows
/// it may call.
pub fn validate_with_callees(
    bytes: &[u8],
    context: &Context<'_>,
    decision_model: &str,
    callees: &BTreeMap<String, Value>,
) -> Vec<Diagnostic> {
    let Ok((document, _)) = super::parse_deciding_on(bytes, decision_model) else {
        return vec![diag("parse", "", None, "invalid definition envelope")];
    };
    if document["kind"] == source::KIND {
        return source::validate(&document);
    }
    if let Some(path) = first_null(&document, "") {
        return vec![diag(
            "schema",
            &path,
            None,
            "leave the field out instead of null",
        )];
    }
    match Workflow::read(&document) {
        Ok(workflow) => faults(&workflow, context, callees),
        Err(unreadable) => vec![unreadable],
    }
}

fn first_null(value: &Value, path: &str) -> Option<String> {
    match value {
        Value::Null => Some(path.to_owned()),
        Value::Array(values) => values
            .iter()
            .enumerate()
            .find_map(|(index, value)| first_null(value, &pointer(path, &index.to_string()))),
        Value::Object(fields) => fields
            .iter()
            .find_map(|(key, value)| first_null(value, &pointer(path, key))),
        _ => None,
    }
}

/// Every fault of a readable workflow, together.
fn faults(
    workflow: &Workflow,
    context: &Context<'_>,
    callees: &BTreeMap<String, Value>,
) -> Vec<Diagnostic> {
    let callees: BTreeMap<&str, Workflow> = callees
        .iter()
        .filter_map(|(id, definition)| Some((id.as_str(), Workflow::read(definition).ok()?)))
        .collect();
    let mut errors = Vec::new();
    if let Some(runs) = workflow.limits.runs_per_day
        && !(1..=MAX_RUNS_PER_DAY).contains(&runs)
    {
        errors.push(diag(
            "runs_per_day_bounds",
            "/limits/runs_per_day",
            None,
            &format!("runs per day is 1 to {MAX_RUNS_PER_DAY}"),
        ));
    }
    if workflow.steps.is_empty() {
        errors.push(diag(
            "empty_workflow",
            "/steps",
            None,
            "workflow must contain at least one step",
        ));
    }
    for i in 0..workflow.inputs.len() {
        errors.push(diag(
            "unknown_input",
            &format!("/inputs/{i}"),
            None,
            "input is not known",
        ));
    }
    call_cycles(workflow, &callees, &mut errors);
    errors.extend(subscriptions::validate(&workflow.subscribe, context));
    if let Some(callable) = &workflow.callable {
        errors.extend(callable::validate(callable, &workflow.subscribe, context));
    }
    let writes = walk::validate(workflow, context, &callees, &mut errors);
    for name in workflow.outputs.keys() {
        if writes.get(name) != Some(&true) {
            errors.push(diag(
                "output_not_on_every_route",
                &pointer("/outputs", name),
                None,
                "required output is not written",
            ));
        }
    }
    errors
}

/// A step that runs a workflow from which the calls lead back to this one is refused.
fn call_cycles(
    workflow: &Workflow,
    callees: &BTreeMap<&str, Workflow>,
    errors: &mut Vec<Diagnostic>,
) {
    for step in blocks::all(&workflow.steps) {
        for target in step.called_workflows() {
            let mut pending = vec![target];
            let mut visited = HashSet::new();
            while let Some(next) = pending.pop() {
                if next == workflow.id {
                    errors.push(diag(
                        "workflow_call_cycle",
                        "/steps",
                        Some(&step.id),
                        "workflow calls cannot return to the same workflow",
                    ));
                    break;
                }
                if visited.insert(next)
                    && let Some(callee) = callees.get(next)
                {
                    pending.extend(
                        blocks::all(&callee.steps)
                            .into_iter()
                            .flat_map(workflow::Step::called_workflows),
                    );
                }
            }
        }
    }
}

/// Count the containers (arrays and objects) along a result field's deepest path. Primitives and
/// optional wrappers add none.
pub(super) fn result_containers(ty: &schema::Type) -> usize {
    match ty {
        schema::Type::List(item) => 1 + result_containers(item),
        schema::Type::Object(fields) => {
            1 + fields.values().map(result_containers).max().unwrap_or(0)
        }
        schema::Type::Optional(inner) => result_containers(inner),
        _ => 0,
    }
}

#[cfg(test)]
mod null_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn null_reports_its_escaped_path() {
        assert_eq!(
            first_null(&json!({"a/b": [null]}), ""),
            Some("/a~1b/0".into())
        );
        assert_eq!(first_null(&json!({"a": []}), ""), None);
    }
}
