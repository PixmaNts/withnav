//! Document-level validation for the workflow and source schema subsets: what the schema cannot
//! say, checked at the pointer of the culprit. One file per kind of rule.

mod callable;
mod calls;
mod data;
mod flow;
mod subscriptions;
mod tasks;
mod walk;

use super::{blocks, declarations, references, schema_validation, scope, shape, source};
use crate::n0::{schema, syntax};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};

pub(crate) mod callable;

pub struct Context<'a> {
    pub reserved_ids: &'a [&'a str],
    pub approved_kinds: &'a [&'a str],
    pub priced_models: &'a [&'a str],
    pub declared_tools: &'a [&'a str],
    pub authorized_tools: &'a [&'a str],
    pub known_inputs: &'a [&'a str],
    /// The payload schema of each approved event kind that has one, as `kind@version`. `event`
    /// is visible to expressions only when the workflow subscribes to exactly one kind and that
    /// kind is here: its type then comes from the approved schema, never from the caller.
    pub event_schemas: &'a [(&'a str, &'a Value)],
    pub other_workflows: &'a [references::Workflow<'a>],
    pub supported_kinds: &'a [&'a str],
    /// The MCP and native tools the workflow's persona may call now, as its host describes them.
    pub tools: &'a [Tool<'a>],
}

/// A tool a workflow's persona may call: its server id ([`NATIVE_SERVER`] for a native tool), its
/// own name there, and the input schema advertised for it, when there is one.
#[derive(Clone, Copy, Debug)]
pub struct Tool<'a> {
    pub server: &'a str,
    pub name: &'a str,
    pub input_schema: Option<&'a Value>,
}

/// Step kinds refused anywhere inside a loop body: an output is written once per run, a
/// `find_tasks` result is route-scoped, an `agent` turn can outlive the run's claim, and a run's
/// position carries a single iteration number so a loop inside a loop has no place to record its
/// own. A kind is admitted by removing its entry here.
const REFUSED_IN_LOOP_BODY: [&str; 6] =
    ["output", "find_tasks", "agent", "loop", "call", "schedule"];

/// The step executors this validator can check completely; a caller may support fewer.
pub const CHECKED_EXECUTORS: [&str; 13] = [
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

/// The longest goal an `agent` step gives its persona, in characters.
pub(crate) const MAX_AGENT_GOAL: usize = 2_000;
/// The most arguments an `agent` step projects.
pub(crate) const MAX_AGENT_ARGUMENTS: usize = 8;
/// The highest output limit an `agent` step may set, in tokens.
pub(crate) const MAX_AGENT_OUTPUT_TOKENS: i64 = 16_384;
/// The longest timeout an `agent` step may set, in seconds.
pub(crate) const MAX_AGENT_TIMEOUT_S: i64 = 1_800;
/// The most tools one `agent` step may list: the approval question names each one, so the list has to
/// stay readable at a glance.
pub(crate) const MAX_AGENT_TOOLS: usize = 16;
/// The native tools an `agent` step may list by name. Closed: a tool the host adds later is
/// granted by a new entry here, reviewed with its approval wording, never by a free-form name.
pub const AGENT_READ_ONLY_TOOLS: [&str; 3] = ["read", "grep", "glob"];
pub(crate) const AGENT_NATIVE_TOOLS: [&str; 7] = {
    let ([read, grep, glob], [fetch, write, edit, bash]) =
        (AGENT_READ_ONLY_TOOLS, AGENT_OUTSIDE_NATIVE_TOOLS);
    [read, grep, glob, fetch, write, edit, bash]
};
/// The native tools that can change something outside the run or reach beyond the machine, so the
/// approval question says so. Workflow tools are in the same class: the callee's own steps decide what
/// it touches.
pub(crate) const AGENT_OUTSIDE_NATIVE_TOOLS: [&str; 4] = ["fetch", "write", "edit", "bash"];
/// The native tools a `tool` step may call: those that only read, on the machine or on the web.
/// Closed: the step runs with nobody watching and no model judging, so a tool that writes or runs
/// commands is refused when the version is proposed.
pub const STEP_NATIVE_TOOLS: [&str; 4] = {
    let [read, grep, glob] = AGENT_READ_ONLY_TOOLS;
    [read, grep, glob, "fetch"]
};
/// The most bytes of a tool's text a `tool` step may keep. The step's stored result is limited to
/// 64 KiB of JSON, where a line break or a quote takes two bytes, so half of it holds any ordinary
/// text; one made of control characters can still exceed it, and then fails the step.
pub(crate) const MAX_TOOL_TEXT_BYTES: i64 = 32_000;
/// What an `agent` step's tool entry starts with to name a callable workflow instead of a native
/// tool.
pub const AGENT_WORKFLOW_TOOL_PREFIX: &str = "workflow:";
/// What starts the name of one MCP tool an agent step lists: `mcp:<server>/<tool>`, never a whole
/// server.
pub const AGENT_MCP_TOOL_PREFIX: &str = "mcp:";

/// The longest an `ask` step's option label may be, in characters: an option is a short choice
/// the owner reads at a glance, never a sentence.
pub(crate) const MAX_ASK_OPTION: usize = 120;

/// The most runs a workflow may admit in one Paris day.
pub(crate) const MAX_RUNS_PER_DAY: i64 = 1000;

/// The most fields a task step projects into its task's data.
pub(crate) const MAX_TASK_DATA_FIELDS: usize = 8;
/// The longest name of a projected field.
const MAX_TASK_DATA_NAME: usize = 32;
/// The most containers (arrays or objects) a tool or transform result field may nest.
pub(crate) const MAX_RESULT_CONTAINERS: usize = 3;

/// The longest `transform` program text accepted, in bytes. Matches the N1 worker's
/// `MAX_PROGRAM_BYTES` (`crates/bosco-n1-worker/src/protocol.rs`): its parse and compile run
/// outside Monty's checkpoint budget, so only a small source cap keeps that window bounded.
/// `bosco-core` never parses the program; the worker does, at execution.
pub(crate) const MAX_TRANSFORM_PROGRAM_BYTES: usize = 64 * 1024;
/// The most N0 arguments a `transform` step projects into the worker's `source`.
pub(crate) const MAX_TRANSFORM_ARGUMENTS: usize = 8;
/// The highest computation budget a `transform` step may set, in milliseconds. Matches the
/// worker's `MAX_CPU_MS`: the deployment promise is one second, so a larger request is refused,
/// never silently granted.
pub(crate) const MAX_TRANSFORM_CPU_MS: i64 = 10_000;
/// The highest address space a `transform` step may set, in bytes. Matches the worker's
/// `MAX_MEMORY_BYTES` (256 MiB).
pub(crate) const MAX_TRANSFORM_MEMORY_BYTES: i64 = 256 * 1024 * 1024;
/// The highest reply ceiling a `transform` step may set, in bytes. Matches the worker's
/// `MAX_OUTPUT_BYTES` (8 MiB).
pub(crate) const MAX_TRANSFORM_OUTPUT_BYTES: i64 = 8 * 1024 * 1024;
/// The computation budget a `transform` step gets when it sets none. Matches the worker's
/// `DEFAULT_CPU_MS` (one second of Monty execution).
pub const DEFAULT_TRANSFORM_CPU_MS: i64 = 1_000;
/// The address space a `transform` step gets when it sets none. Matches the worker's
/// `DEFAULT_MEMORY_BYTES` (64 MiB).
pub const DEFAULT_TRANSFORM_MEMORY_BYTES: i64 = 64 * 1024 * 1024;
/// The reply ceiling a `transform` step gets when it sets none. Matches the worker's
/// `DEFAULT_OUTPUT_BYTES` (1 MiB).
pub const DEFAULT_TRANSFORM_OUTPUT_BYTES: i64 = 1024 * 1024;

pub(crate) fn diag(
    code: &'static str,
    path: &str,
    step: Option<&str>,
    message: &str,
) -> shape::Diagnostic {
    shape::Diagnostic {
        code,
        path: path.into(),
        step_id: step.map(str::to_owned),
        message: message.into(),
    }
}

fn ptr(path: &str, key: &str) -> String {
    format!("{path}/{}", key.replace('~', "~0").replace('/', "~1"))
}
