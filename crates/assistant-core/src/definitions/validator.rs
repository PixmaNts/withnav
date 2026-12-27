//! Provisional document-level validation for the workflow and source schema subsets.

use super::{
    blocks, declarations, expressions::N0Checker, references, rights::NATIVE_SERVER,
    schema_validation, scope, shape, source,
};
use crate::extension::WORKFLOW_SERVER;
use crate::n0::{schema, syntax};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};

mod callable;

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
pub const MAX_AGENT_GOAL: usize = 2_000;
/// The most arguments an `agent` step projects.
pub const MAX_AGENT_ARGUMENTS: usize = 8;
/// The highest output limit an `agent` step may set, in tokens.
pub const MAX_AGENT_OUTPUT_TOKENS: i64 = 16_384;
/// The longest timeout an `agent` step may set, in seconds.
pub const MAX_AGENT_TIMEOUT_S: i64 = 1_800;
/// The most tools one `agent` step may list: the approval question names each one, so the list has to
/// stay readable at a glance.
pub const MAX_AGENT_TOOLS: usize = 16;
/// The native tools an `agent` step may list by name. Closed: a tool the host adds later is
/// granted by a new entry here, reviewed with its approval wording, never by a free-form name.
pub const AGENT_READ_ONLY_TOOLS: [&str; 3] = ["read", "grep", "glob"];
pub const AGENT_NATIVE_TOOLS: [&str; 7] = {
    let ([read, grep, glob], [fetch, write, edit, bash]) =
        (AGENT_READ_ONLY_TOOLS, AGENT_OUTSIDE_NATIVE_TOOLS);
    [read, grep, glob, fetch, write, edit, bash]
};
/// The native tools that can change something outside the run or reach beyond the machine, so the
/// approval question says so. Workflow tools are in the same class: the callee's own steps decide what
/// it touches.
pub const AGENT_OUTSIDE_NATIVE_TOOLS: [&str; 4] = ["fetch", "write", "edit", "bash"];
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
pub const MAX_TOOL_TEXT_BYTES: i64 = 32_000;
/// What an `agent` step's tool entry starts with to name a callable workflow instead of a native
/// tool.
pub const AGENT_WORKFLOW_TOOL_PREFIX: &str = "workflow:";
/// What starts the name of one MCP tool an agent step lists: `mcp:<server>/<tool>`, never a whole
/// server.
pub const AGENT_MCP_TOOL_PREFIX: &str = "mcp:";

/// The longest an `ask` step's option label may be, in characters: an option is a short choice
/// the owner reads at a glance, never a sentence.
pub const MAX_ASK_OPTION: usize = 120;

/// The most runs a workflow may admit in one Paris day.
pub const MAX_RUNS_PER_DAY: i64 = 1000;

/// The most fields a task step projects into its task's data.
pub const MAX_TASK_DATA_FIELDS: usize = 8;
/// The longest name of a projected field.
const MAX_TASK_DATA_NAME: usize = 32;
/// The most containers (arrays or objects) a tool or transform result field may nest.
pub(super) const MAX_RESULT_CONTAINERS: usize = 3;

/// The longest `transform` program text accepted, in bytes. Matches the N1 worker's
/// `MAX_PROGRAM_BYTES` (`crates/assistant-n1-worker/src/protocol.rs`): its parse and compile run
/// outside Monty's checkpoint budget, so only a small source cap keeps that window bounded.
/// `assistant-core` never parses the program; the worker does, at execution.
pub const MAX_TRANSFORM_PROGRAM_BYTES: usize = 64 * 1024;
/// The most N0 arguments a `transform` step projects into the worker's `source`.
pub const MAX_TRANSFORM_ARGUMENTS: usize = 8;
/// The highest computation budget a `transform` step may set, in milliseconds. Matches the
/// worker's `MAX_CPU_MS`: the deployment promise is one second, so a larger request is refused,
/// never silently granted.
pub const MAX_TRANSFORM_CPU_MS: i64 = 10_000;
/// The highest address space a `transform` step may set, in bytes. Matches the worker's
/// `MAX_MEMORY_BYTES` (256 MiB).
pub const MAX_TRANSFORM_MEMORY_BYTES: i64 = 256 * 1024 * 1024;
/// The highest reply ceiling a `transform` step may set, in bytes. Matches the worker's
/// `MAX_OUTPUT_BYTES` (8 MiB).
pub const MAX_TRANSFORM_OUTPUT_BYTES: i64 = 8 * 1024 * 1024;
/// The computation budget a `transform` step gets when it sets none. Matches the worker's
/// `DEFAULT_CPU_MS` (one second of Monty execution).
pub const DEFAULT_TRANSFORM_CPU_MS: i64 = 1_000;
/// The address space a `transform` step gets when it sets none. Matches the worker's
/// `DEFAULT_MEMORY_BYTES` (64 MiB).
pub const DEFAULT_TRANSFORM_MEMORY_BYTES: i64 = 64 * 1024 * 1024;
/// The reply ceiling a `transform` step gets when it sets none. Matches the worker's
/// `DEFAULT_OUTPUT_BYTES` (1 MiB).
pub const DEFAULT_TRANSFORM_OUTPUT_BYTES: i64 = 1024 * 1024;

pub(super) fn diag(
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

/// Parse and validate a workflow or source document. A workflow is checked against the supplied
/// catalogue and complete affected workflow graph; a source against its own closed rules. No
/// definition hash or storage state is changed here.
pub fn validate(bytes: &[u8], context: &Context<'_>) -> Vec<shape::Diagnostic> {
    validate_deciding_on(bytes, context, super::DEFAULT_DECISION_MODEL)
}

/// [`validate`] for a definition parsed with `decision_model` as its `decide` steps' default, as
/// the proposal is ([`super::parse_deciding_on`]): the model checked is the one the version stores.
pub fn validate_deciding_on(
    bytes: &[u8],
    context: &Context<'_>,
    decision_model: &str,
) -> Vec<shape::Diagnostic> {
    validate_with_callees(bytes, context, decision_model, &BTreeMap::new())
}

/// Validate with the approved callee definitions available to the caller.
pub fn validate_with_callees(
    bytes: &[u8],
    context: &Context<'_>,
    decision_model: &str,
    callees: &BTreeMap<String, Value>,
) -> Vec<shape::Diagnostic> {
    let (document, _) = match super::parse_deciding_on(bytes, decision_model) {
        Ok(value) => value,
        Err(_) => return vec![diag("parse", "", None, "invalid definition envelope")],
    };
    let mut errors = schema_validation::validate(&document);
    if !errors.is_empty() {
        return errors;
    }
    if document["kind"] == source::KIND {
        return source::validate(&document);
    }
    if let Some(runs) = document["limits"].get("runs_per_day")
        && !runs
            .as_i64()
            .is_some_and(|n| (1..=MAX_RUNS_PER_DAY).contains(&n))
    {
        errors.push(diag(
            "runs_per_day_bounds",
            "/limits/runs_per_day",
            None,
            &format!("runs per day is 1 to {MAX_RUNS_PER_DAY}"),
        ));
    }
    if document["steps"].as_array().is_some_and(Vec::is_empty) {
        errors.push(diag(
            "empty_workflow",
            "/steps",
            None,
            "workflow must contain at least one step",
        ));
    }
    let id = document["id"].as_str().unwrap_or_default();
    let candidate = references::Workflow {
        id,
        queued: document["mode"] == "queued",
        calls: &[],
    };
    if context
        .other_workflows
        .iter()
        .any(|workflow| workflow.id == id)
    {
        errors.push(diag(
            "ambiguous_workflow_snapshot",
            "/id",
            None,
            "candidate conflicts with a supplied workflow version",
        ));
    }
    let mut workflows: Vec<_> = context
        .other_workflows
        .iter()
        .filter(|w| w.id != id)
        .map(|w| references::Workflow {
            id: w.id,
            queued: w.queued,
            calls: w.calls,
        })
        .collect();
    workflows.push(candidate);
    errors.extend(references::check_calls(&workflows));
    for step in blocks::all(&document["steps"]) {
        for target in called_workflows(step) {
            let mut pending = vec![target];
            let mut visited = std::collections::HashSet::new();
            while let Some(next) = pending.pop() {
                if next == id {
                    errors.push(diag(
                        "workflow_call_cycle",
                        "/steps",
                        step["id"].as_str(),
                        "workflow calls cannot return to the same workflow",
                    ));
                    break;
                }
                if visited.insert(next)
                    && let Some(callee) = callees.get(next)
                {
                    pending.extend(
                        blocks::all(&callee["steps"])
                            .into_iter()
                            .flat_map(called_workflows),
                    );
                }
            }
        }
    }
    for (i, input) in document["inputs"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        if !input
            .as_str()
            .is_some_and(|v| context.known_inputs.contains(&v))
        {
            errors.push(diag(
                "unknown_input",
                &format!("/inputs/{i}"),
                None,
                "input is not known",
            ));
        }
    }
    let subscriptions: Vec<_> = document["subscribe"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(i, item)| {
            (
                item["event"].as_str().unwrap_or_default(),
                format!("/subscribe/{i}/event"),
            )
        })
        .collect();
    let projected: Vec<_> = subscriptions
        .iter()
        .map(|(kind, path)| declarations::Subscription {
            kind,
            location: declarations::Location {
                path,
                step_id: None,
            },
        })
        .collect();
    let catalogue = declarations::Catalogue {
        declared_tools: context.declared_tools,
        authorized_tools: context.authorized_tools,
        approved_kinds: context.approved_kinds,
        priced_models: context.priced_models,
    };
    errors.extend(declarations::check(&[], &projected, &[], &[], &catalogue));
    errors.extend(clock_subscription(&document));
    errors.extend(cron_subscription(&document));
    errors.extend(owner_done_subscription(&document));
    errors.extend(webhook_subscription(&document));
    errors.extend(callable::validate(&document, context));
    let initial_scope = event_scope(&document, &subscriptions, context);
    let mut ids = HashSet::new();
    let steps = blocks::all(&document["steps"]);
    if steps
        .iter()
        .filter(|step| step.get("loop").is_some())
        .count()
        > 1
    {
        errors.push(diag(
            "multiple_loops",
            "/steps",
            None,
            "only one loop is supported",
        ));
    }
    for step in &steps {
        if let Some(name) = step.pointer("/loop/as").and_then(Value::as_str)
            && (!blocks::readable(name)
                || crate::n0::check::RESERVED.contains(&name)
                || steps.iter().any(|other| other["id"] == name))
        {
            errors.push(diag(
                "invalid_loop_binding",
                "/steps",
                step["id"].as_str(),
                "loop binding must be a non-reserved identifier distinct from every step id",
            ));
        }
        if let Some(answers) = step.pointer("/decide/answers").and_then(Value::as_object) {
            for name in answers.keys().filter(|name| name.as_str() != "unsure") {
                if !blocks::readable(name)
                    || crate::n0::check::RESERVED.contains(&name.as_str())
                    || steps.iter().any(|other| other["id"] == *name)
                {
                    errors.push(diag(
                        "invalid_answer_name",
                        "/steps",
                        step["id"].as_str(),
                        "answer name must be a non-reserved identifier distinct from all step ids",
                    ));
                }
            }
        }
    }
    let mut writes = BTreeMap::new();
    let output_schemas = document["outputs"].as_object().expect("schema checked");
    let checker = N0Checker {
        limits: syntax::Limits::default(),
    };
    let walker = Walker {
        context,
        checker: &checker,
        scope: &initial_scope,
        in_loop_body: false,
        callees,
        persona: document["persona"].as_str().unwrap_or_default(),
    };
    walk(
        &document["steps"],
        "/steps",
        &walker,
        &mut ids,
        &mut writes,
        output_schemas,
        &mut errors,
    );
    for (name, definition) in document["outputs"].as_object().into_iter().flatten() {
        if schema::from_schema(definition).is_err() {
            errors.push(diag(
                "invalid_output_schema",
                &ptr("/outputs", name),
                None,
                "unsupported output schema",
            ));
        }
        if writes.get(name) != Some(&true) {
            errors.push(diag(
                "output_not_on_every_route",
                &ptr("/outputs", name),
                None,
                "required output is not written",
            ));
        }
    }
    errors
}

/// `event` as expressions see it: an object whose `payload` has the subscribed kind's approved
/// schema, or the callable input schema for a call-only workflow, or nothing when that schema is
/// missing or ambiguous.
fn event_scope(
    document: &Value,
    subscriptions: &[(&str, String)],
    context: &Context<'_>,
) -> scope::Scope {
    let mut visible = scope::Scope::new();
    let payload = match subscriptions {
        [] => document
            .pointer("/callable/input")
            .and_then(|schema| schema::from_schema(schema).ok()),
        [(kind, _)] => context
            .event_schemas
            .iter()
            .find(|(approved, _)| approved == kind)
            .and_then(|(_, schema)| schema::from_schema(schema).ok()),
        _ => None,
    };
    if let Some(payload) = payload {
        let event = schema::Type::Object(BTreeMap::from([("payload".to_owned(), payload)]));
        visible.insert("event".into(), scope::Type::N0(event));
    }
    visible
}

/// An expression checked against `scope`; a read of `event` while it has no approved type says so.
fn checked(
    walker: &Walker<'_>,
    expression: &scope::Expression<'_>,
) -> Result<Option<schema::Type>, shape::Diagnostic> {
    if !walker.scope.contains_key("event")
        && syntax::parse(expression.text, &walker.checker.limits)
            .is_ok_and(|ast| reads_name(&ast, "event"))
    {
        return Err(diag(
            "event_schema_unavailable",
            expression.path,
            (!expression.step_id.is_empty()).then_some(expression.step_id),
            "the event can be read only by a workflow subscribed to exactly one approved kind with a payload schema, or by a call-only workflow whose callable input declares its payload",
        ));
    }
    walker.checker.check_typed(expression, walker.scope)
}

/// Whether `expr` reads the visible value `name` anywhere in its tree.
fn reads_name(expr: &syntax::Expr, name: &str) -> bool {
    matches!(&expr.kind, syntax::Kind::Name(n) if n == name)
        || expr
            .children()
            .into_iter()
            .any(|child| reads_name(child, name))
}

/// The workflows `step` runs by id: the target of a `call` step, and each callable workflow an
/// `agent` step lists as a tool. Both reach another workflow, so both count when the graph is
/// checked for a path back to its start.
fn called_workflows(step: &Value) -> Vec<&str> {
    let mut called: Vec<&str> = step
        .pointer("/call/workflow")
        .and_then(Value::as_str)
        .into_iter()
        .collect();
    called.extend(
        step.pointer("/agent/tools")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter_map(|tool| tool.strip_prefix(AGENT_WORKFLOW_TOOL_PREFIX)),
    );
    called
}

/// What every step of one document is checked against.
struct Walker<'a> {
    context: &'a Context<'a>,
    checker: &'a N0Checker,
    scope: &'a scope::Scope,
    /// True while walking a loop body at any depth, including branches inside it.
    in_loop_body: bool,
    callees: &'a BTreeMap<String, Value>,
    /// The workflow's own persona: the caller of every workflow its `agent` steps list as tools.
    persona: &'a str,
}

/// The type of one item of the list `choose` offers, once the list is one of objects and each
/// field it names can be shown.
fn choose_item(
    walker: &Walker<'_>,
    choose: &Value,
    path: &str,
    id: &str,
    errors: &mut Vec<shape::Diagnostic>,
) -> Option<schema::Type> {
    let from = ptr(path, "from");
    let expression = scope::Expression {
        text: choose["from"].as_str().unwrap_or_default(),
        path: &from,
        step_id: id,
        kind: scope::ExpressionKind::Value,
    };
    let fields = match checked(walker, &expression) {
        Ok(Some(schema::Type::List(item))) => match *item {
            schema::Type::Object(fields) => Some(fields),
            _ => None,
        },
        Err(error) => {
            errors.push(error);
            return None;
        }
        _ => None,
    };
    let Some(fields) = fields else {
        errors.push(diag(
            "choose_from_type",
            &from,
            Some(id),
            "choose from must be a non-optional list of objects",
        ));
        return None;
    };
    for name in ["title", "text", "value", "url"] {
        let Some(field) = choose.get(name).and_then(Value::as_str) else {
            continue;
        };
        let ty = match fields.get(field) {
            Some(schema::Type::Optional(inner)) => Some(&**inner),
            other => other,
        };
        let shown = match ty {
            Some(schema::Type::Str | schema::Type::Enum(_)) => true,
            Some(schema::Type::Int | schema::Type::Number) => name == "value",
            _ => false,
        };
        if !shown {
            errors.push(diag(
                "choose_field",
                &ptr(path, name),
                Some(id),
                "name a text field of the items (value may also be a number)",
            ));
        }
    }
    Some(schema::Type::Object(fields))
}

/// The outputs written before a step, by name: `true` when every route to it wrote the output,
/// `false` when only some did. Writing a name already here would write it twice on some route.
type Writes = BTreeMap<String, bool>;

/// `writes` after a step whose arms, each started from `writes`, left `arms`: an output is
/// written on every route only when every arm wrote it on every route.
fn join(writes: &mut Writes, arms: &[Writes]) {
    for arm in arms {
        for name in arm.keys() {
            let everywhere = arms.iter().all(|a| a.get(name) == Some(&true));
            writes.insert(name.clone(), everywhere);
        }
    }
}

/// Make `step`'s committed result readable by the steps after it, under its id, when it has a
/// readable result and the name is free.
fn expose(
    visible: &mut scope::Scope,
    step: &Value,
    output_schemas: &serde_json::Map<String, Value>,
) {
    let id = step["id"].as_str().unwrap_or_default();
    if let Some(result) = blocks::result_type(step, output_schemas)
        && !visible.contains_key(id)
    {
        visible.insert(id.to_owned(), scope::Type::N0(result));
    }
}

fn narrow_condition(visible: &mut scope::Scope, condition: &str) {
    fn path(expr: &syntax::Expr) -> Option<Vec<String>> {
        match &expr.kind {
            syntax::Kind::Name(name) => Some(vec![name.clone()]),
            syntax::Kind::Attribute(base, name) => {
                let mut parts = path(base)?;
                parts.push(name.clone());
                Some(parts)
            }
            _ => None,
        }
    }
    fn narrow(ty: &mut schema::Type, parts: &[String]) {
        if parts.is_empty() {
            if let schema::Type::Optional(inner) = ty {
                *ty = *inner.clone();
            }
        } else if let schema::Type::Object(fields) = ty
            && let Some(next) = fields.get_mut(&parts[0])
        {
            narrow(next, &parts[1..]);
        }
    }
    let Ok(ast) = syntax::parse(condition, &syntax::Limits::default()) else {
        return;
    };
    let syntax::Kind::Compare(left, comparisons) = &ast.kind else {
        return;
    };
    let [(syntax::CmpOp::IsNot, right)] = comparisons.as_slice() else {
        return;
    };
    if !matches!(right.kind, syntax::Kind::None) {
        return;
    }
    let Some(parts) = path(left) else { return };
    if let Some(scope::Type::N0(ty)) = parts.first().and_then(|name| visible.get_mut(name)) {
        narrow(ty, &parts[1..]);
    }
}

/// Check `block`'s steps in order. Each step reads what `outer` sees plus the results of the
/// earlier steps of this block; what this block's steps expose ends with it, so a result written
/// inside an arm is never readable after the branch.
fn walk(
    block: &Value,
    path: &str,
    outer: &Walker<'_>,
    ids: &mut HashSet<String>,
    writes: &mut Writes,
    output_schemas: &serde_json::Map<String, Value>,
    errors: &mut Vec<shape::Diagnostic>,
) {
    let context = outer.context;
    let mut visible = outer.scope.clone();
    for (index, step) in block.as_array().into_iter().flatten().enumerate() {
        let walker = &Walker {
            context,
            checker: outer.checker,
            scope: &visible,
            in_loop_body: outer.in_loop_body,
            callees: outer.callees,
            persona: outer.persona,
        };
        let location = ptr(path, &index.to_string());
        let id = step["id"].as_str().unwrap_or_default();
        if outer.in_loop_body
            && let Some(kind) = REFUSED_IN_LOOP_BODY
                .iter()
                .find(|kind| step.get(**kind).is_some())
        {
            errors.push(diag(
                "loop_body_step",
                &location,
                Some(id),
                &format!("step kind `{kind}` is not allowed in a loop body"),
            ));
        }
        for kind in CHECKED_EXECUTORS {
            if step.get(kind).is_some() && !context.supported_kinds.contains(&kind) {
                errors.push(diag(
                    "unregistered_executor",
                    &ptr(&location, kind),
                    Some(id),
                    "step executor is not registered",
                ));
            }
        }
        if context.reserved_ids.contains(&id) {
            errors.push(diag(
                "reserved_step_id",
                &ptr(&location, "id"),
                Some(id),
                "step ID is reserved",
            ));
        }
        if !id
            .bytes()
            .enumerate()
            .all(|(i, b)| b == b'_' || b.is_ascii_alphabetic() || (i > 0 && b.is_ascii_digit()))
            || id.is_empty()
        {
            errors.push(diag(
                "invalid_step_id",
                &ptr(&location, "id"),
                Some(id),
                "step ID is not a supported identifier",
            ));
        }
        if !ids.insert(id.to_owned()) {
            errors.push(diag(
                "duplicate_step_id",
                &ptr(&location, "id"),
                Some(id),
                "step ID is not unique",
            ));
        }
        if let Some(output) = step.get("output").and_then(Value::as_object) {
            for (name, expression) in output {
                let expr_path = ptr(&ptr(&location, "output"), name);
                let expr = scope::Expression {
                    text: expression.as_str().unwrap_or_default(),
                    path: &expr_path,
                    step_id: id,
                    kind: scope::ExpressionKind::Value,
                };
                match (checked(walker, &expr), output_schemas.get(name)) {
                    (Err(d), _) => errors.push(d),
                    (_, None) => errors.push(diag(
                        "unknown_output",
                        &expr_path,
                        Some(id),
                        "output is not declared",
                    )),
                    (Ok(Some(actual)), Some(expected)) => match schema::from_schema(expected) {
                        Ok(expected)
                            if actual == expected
                                || (actual == schema::Type::Int
                                    && expected == schema::Type::Number) => {}
                        _ => errors.push(diag(
                            "output_type_mismatch",
                            &expr_path,
                            Some(id),
                            "output has incompatible type",
                        )),
                    },
                    (Ok(None), Some(_)) => errors.push(diag(
                        "output_type_mismatch",
                        &expr_path,
                        Some(id),
                        "output type is unavailable",
                    )),
                }
                if writes.insert(name.clone(), true).is_some() {
                    errors.push(diag(
                        "duplicate_output_write",
                        &expr_path,
                        Some(id),
                        "output is already written on this route",
                    ));
                }
            }
        }
        if let Some(text) = step.pointer("/schedule/at").and_then(Value::as_str) {
            let path = ptr(&ptr(&location, "schedule"), "at");
            let expression = scope::Expression {
                text,
                path: &path,
                step_id: id,
                kind: scope::ExpressionKind::Value,
            };
            match checked(walker, &expression) {
                Ok(Some(schema::Type::Str | schema::Type::Enum(_))) => {}
                Ok(_) => errors.push(diag(
                    "schedule_at_type",
                    &path,
                    Some(id),
                    "schedule.at must produce text",
                )),
                Err(error) => errors.push(error),
            }
        }
        if let Some(tool) = step.get("tool").and_then(Value::as_object) {
            tool_call(walker, tool, &ptr(&location, "tool"), id, errors);
        }
        if let Some(arguments) = step.pointer("/call/arguments").and_then(Value::as_object) {
            let target = step["call"]["workflow"].as_str().unwrap_or_default();
            if target.len() > 200
                || !target
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            {
                errors.push(diag(
                    "invalid_call_target",
                    &ptr(&ptr(&location, "call"), "workflow"),
                    Some(id),
                    "workflow call target must be a literal workflow ID",
                ));
            }
            let arguments_path = ptr(&ptr(&location, "call"), "arguments");
            let input = walker
                .callees
                .get(target)
                .and_then(|callee| callee.pointer("/callable/input"));
            if let Some(required) = input.and_then(|input| input["required"].as_array()) {
                for name in required.iter().filter_map(Value::as_str) {
                    if !arguments.contains_key(name) {
                        errors.push(diag(
                            "missing_call_argument",
                            &ptr(&arguments_path, name),
                            Some(id),
                            "required workflow call argument is missing",
                        ));
                    }
                }
            }
            for (name, value) in arguments {
                let path = ptr(&arguments_path, name);
                let actual = checked(
                    walker,
                    &scope::Expression {
                        text: value.as_str().unwrap_or_default(),
                        path: &path,
                        step_id: id,
                        kind: scope::ExpressionKind::Value,
                    },
                );
                match actual {
                    Err(error) => errors.push(error),
                    Ok(actual) if let Some(input) = input => {
                        let expected = input["properties"]
                            .get(name)
                            .and_then(|field| schema::from_schema(field).ok());
                        if expected.is_none()
                            || !(expected == actual
                                || (expected == Some(schema::Type::Number)
                                    && actual == Some(schema::Type::Int)))
                        {
                            errors.push(diag(
                                "invalid_call_argument",
                                &path,
                                Some(id),
                                "workflow call argument is unknown or has an incompatible type",
                            ));
                        }
                    }
                    _ => {}
                }
            }
        }
        if let Some(agent) = step.get("agent").and_then(Value::as_object) {
            agent_turn(walker, agent, &ptr(&location, "agent"), id, errors);
        }
        if let Some(transform) = step.get("transform").and_then(Value::as_object) {
            transform_step(walker, transform, &ptr(&location, "transform"), id, errors);
        }
        if let Some(seen) = step.get("seen").and_then(Value::as_object) {
            seen_step(walker, seen, &ptr(&location, "seen"), id, errors);
        }
        if let Some(create) = step.pointer("/task/create").and_then(Value::as_object) {
            task_create(
                walker,
                create,
                &ptr(&ptr(&location, "task"), "create"),
                id,
                errors,
            );
        }
        if step.pointer("/task/update").is_some()
            && let Some(task) = step.get("task").and_then(Value::as_object)
        {
            task_update(walker, task, &ptr(&location, "task"), id, errors);
        }
        if step.pointer("/task/find").is_some()
            && let Some(find) = step.pointer("/task/find").and_then(Value::as_object)
        {
            task_find(
                walker,
                find,
                &ptr(&ptr(&location, "task"), "find"),
                id,
                errors,
            );
        }
        if let Some(loop_def) = step.get("loop") {
            let loop_path = ptr(&location, "loop");
            let expr_path = ptr(&loop_path, "over");
            let expression = scope::Expression {
                text: loop_def["over"].as_str().unwrap_or_default(),
                path: &expr_path,
                step_id: id,
                kind: scope::ExpressionKind::Value,
            };
            let item = match checked(walker, &expression) {
                Ok(Some(schema::Type::List(item))) => Some(*item),
                Err(error) => {
                    errors.push(error);
                    None
                }
                _ => {
                    errors.push(diag(
                        "loop_over_type",
                        &expr_path,
                        Some(id),
                        "loop over must be a non-optional list",
                    ));
                    None
                }
            };
            let mut body_scope = visible.clone();
            let binding = loop_def["as"].as_str().unwrap_or_default();
            if body_scope.contains_key(binding) {
                errors.push(diag(
                    "invalid_loop_binding",
                    &ptr(&loop_path, "as"),
                    Some(id),
                    "loop binding shadows a visible name",
                ));
            }
            if let Some(item) = item {
                body_scope.insert(binding.to_owned(), scope::Type::N0(item));
            }
            let body_walker = Walker {
                context,
                checker: outer.checker,
                scope: &body_scope,
                in_loop_body: true,
                callees: outer.callees,
                persona: outer.persona,
            };
            walk(
                &loop_def["do"],
                &ptr(&loop_path, "do"),
                &body_walker,
                ids,
                &mut writes.clone(),
                output_schemas,
                errors,
            );
        }
        for key in ["decide", "ask", "find_tasks"] {
            let Some(node) = step.get(key).and_then(Value::as_object) else {
                continue;
            };
            let node_path = ptr(&location, key);
            if key == "decide" {
                if let Some(arguments) = node.get("arguments").and_then(Value::as_object) {
                    model_arguments(
                        walker,
                        arguments,
                        &ptr(&node_path, "arguments"),
                        id,
                        "decide",
                        errors,
                    );
                }
                let question = node["question"].as_str().unwrap_or_default();
                if question.trim().is_empty() || question.chars().count() > 500 {
                    errors.push(diag(
                        "decide_question_bounds",
                        &ptr(&node_path, "question"),
                        Some(id),
                        "question must contain 1 to 500 characters",
                    ));
                }
                let count = node["answers"]
                    .as_object()
                    .map_or(0, |answers| answers.len());
                if !(2..=5).contains(&count) {
                    errors.push(diag(
                        "decide_answer_count",
                        &ptr(&node_path, "answers"),
                        Some(id),
                        "declare one to four answers and unsure",
                    ));
                }
                let model = step["model"].as_str().unwrap_or_default();
                if !context.priced_models.contains(&model) {
                    errors.push(diag(
                        "unavailable_model",
                        &ptr(&location, "model"),
                        Some(id),
                        "decision model is not available",
                    ));
                }
            }
            if key == "find_tasks" {
                let criteria: serde_json::Map<String, Value> = node
                    .iter()
                    .filter(|(name, _)| !["none", "one", "several"].contains(&name.as_str()))
                    .map(|(name, value)| (name.clone(), value.clone()))
                    .collect();
                task_find_criteria(walker, &criteria, &node_path, id, errors);
            }
            let branches: Vec<(&str, &Value)> = match key {
                "decide" => node["answers"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(name, value)| (name.as_str(), value))
                    .collect(),
                "ask" => node["on_answer"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(name, value)| (name.as_str(), value))
                    .chain(std::iter::once(("on_refused", &node["on_refused"])))
                    .collect(),
                _ => ["none", "one", "several"]
                    .iter()
                    .map(|name| (*name, &node[*name]))
                    .collect(),
            };
            let mut chosen = None;
            if key == "ask" {
                // The context is an N0 value expression read against what the step sees: any
                // serializable value (scalar, list, object, date, datetime, optional) is shown to
                // the owner, like a `transform` argument. A type that cannot be read is refused
                // with its own code, never treated as "nothing to show".
                let context_path = ptr(&node_path, "context");
                let context_expr = scope::Expression {
                    text: node["context"].as_str().unwrap_or_default(),
                    path: &context_path,
                    step_id: id,
                    kind: scope::ExpressionKind::Value,
                };
                match checked(walker, &context_expr) {
                    Err(d) => errors.push(d),
                    Ok(Some(_)) => {}
                    Ok(None) => errors.push(diag(
                        "ask_context_type",
                        &context_path,
                        Some(id),
                        "the ask context's type is unavailable",
                    )),
                }
                let answers = node["on_answer"].as_object().expect("schema checked");
                if node.contains_key("options") == node.contains_key("choose") {
                    errors.push(diag(
                        "ask_options_or_choose",
                        &node_path,
                        Some(id),
                        "give either options or choose",
                    ));
                }
                if let Some(choose) = node.get("choose") {
                    chosen = choose_item(walker, choose, &ptr(&node_path, "choose"), id, errors);
                }
                // A list has one arm for the item taken, whichever it is.
                let offered: Vec<&str> = if node.contains_key("choose") {
                    vec!["chosen"]
                } else {
                    node.get("options")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .collect()
                };
                for &option in &offered {
                    if option.trim().is_empty() || option.chars().count() > MAX_ASK_OPTION {
                        errors.push(diag(
                            "invalid_ask_option",
                            &ptr(&node_path, "options"),
                            Some(id),
                            &format!("an option has 1 to {MAX_ASK_OPTION} non-blank characters"),
                        ));
                    }
                    if !answers.contains_key(option) {
                        errors.push(diag(
                            "missing_answer",
                            &ptr(&node_path, "on_answer"),
                            Some(id),
                            "option has no answer branch",
                        ));
                    }
                }
                // Every `on_answer` key names an option: a branch for an option the question never
                // offers could never run, so it is a typo, not a dead branch to keep.
                for name in answers.keys() {
                    if !offered.contains(&name.as_str()) {
                        errors.push(diag(
                            "unknown_answer_branch",
                            &ptr(&node_path, "on_answer"),
                            Some(id),
                            "an answer branch names no option",
                        ));
                    }
                }
            }
            let mut inside = visible.clone();
            if key == "decide" {
                expose(&mut inside, step, output_schemas);
            }
            let mut arm_writes = Vec::new();
            for (name, branch) in branches {
                let mut branch_scope = inside.clone();
                if key == "find_tasks" && name == "one" {
                    expose(&mut branch_scope, step, output_schemas);
                }
                // The item taken is readable where one was taken, and nowhere else.
                if name == "chosen"
                    && blocks::readable(id)
                    && let Some(item) = &chosen
                {
                    let item = BTreeMap::from([("item".to_owned(), item.clone())]);
                    branch_scope
                        .entry(id.to_owned())
                        .or_insert(scope::Type::N0(schema::Type::Object(item)));
                }
                let branch_walker = Walker {
                    context,
                    checker: outer.checker,
                    scope: &branch_scope,
                    in_loop_body: outer.in_loop_body,
                    callees: outer.callees,
                    persona: outer.persona,
                };
                let base = if key == "decide" {
                    ptr(&node_path, "answers")
                } else if key == "ask" && name != "on_refused" {
                    ptr(&node_path, "on_answer")
                } else {
                    node_path.clone()
                };
                let mut arm = writes.clone();
                walk(
                    branch,
                    &ptr(&base, name),
                    &branch_walker,
                    ids,
                    &mut arm,
                    output_schemas,
                    errors,
                );
                arm_writes.push(arm);
            }
            join(writes, &arm_writes);
        }
        if let Some(condition) = step.get("if") {
            let condition_path = ptr(&location, "if");
            let expr = scope::Expression {
                text: condition.as_str().unwrap_or_default(),
                path: &condition_path,
                step_id: id,
                kind: scope::ExpressionKind::Condition,
            };
            let condition_valid = match checked(walker, &expr) {
                Err(d) => {
                    errors.push(d);
                    false
                }
                Ok(_) => true,
            };
            // The condition's value is committed before either arm runs: both arms read it.
            let mut inside = visible.clone();
            expose(&mut inside, step, output_schemas);
            let mut arm_writes = Vec::new();
            for name in ["then", "else"] {
                let mut arm_scope = inside.clone();
                if name == "then" && condition_valid {
                    narrow_condition(&mut arm_scope, condition.as_str().unwrap_or_default());
                }
                let arms = Walker {
                    context,
                    checker: outer.checker,
                    scope: &arm_scope,
                    in_loop_body: outer.in_loop_body,
                    callees: outer.callees,
                    persona: outer.persona,
                };
                let mut arm = writes.clone();
                walk(
                    &step[name],
                    &ptr(&location, name),
                    &arms,
                    ids,
                    &mut arm,
                    output_schemas,
                    errors,
                );
                arm_writes.push(arm);
            }
            join(writes, &arm_writes);
        }
        if let Some(body) = step.pointer("/loop/do").and_then(Value::as_array) {
            for body_step in body {
                if body_step.get("find_tasks").is_some() {
                    continue;
                }
                if let Some(ty) = blocks::result_type(body_step, output_schemas)
                    && let Some(name) = body_step["id"].as_str()
                {
                    visible.insert(
                        name.into(),
                        scope::Type::N0(schema::Type::List(Box::new(ty))),
                    );
                }
            }
        }
        if step.get("find_tasks").is_none() {
            expose(&mut visible, step, output_schemas);
            if blocks::readable(id)
                && let Some(fields) = step
                    .pointer("/call/workflow")
                    .and_then(Value::as_str)
                    .and_then(|target| outer.callees.get(target))
                    .and_then(|callee| callee["outputs"].as_object())
            {
                let fields = fields
                    .iter()
                    .filter_map(|(name, field)| {
                        Some((name.clone(), schema::from_schema(field).ok()?))
                    })
                    .collect();
                visible.entry(id.to_owned()).or_insert_with(|| {
                    scope::Type::N0(schema::Type::Object(BTreeMap::from([(
                        "outputs".into(),
                        schema::Type::Object(fields),
                    )])))
                });
            }
        }
    }
}

#[cfg(test)]
mod tests;

/// A value a task's data may hold: text, a number, a truth value, or None.
fn scalar(value: &schema::Type) -> bool {
    match value {
        schema::Type::Optional(inner) => scalar(inner),
        schema::Type::None
        | schema::Type::Bool
        | schema::Type::Int
        | schema::Type::Number
        | schema::Type::Str
        | schema::Type::Enum(_) => true,
        _ => false,
    }
}

/// Check a `task.create` step the schema shaped: a text title, a bounded literal category, a
/// few named scalar fields projected from what the step can read, never a whole object, and an
/// optional structured wait naming its text expressions under bounded keys.
fn task_create(
    walker: &Walker<'_>,
    create: &serde_json::Map<String, Value>,
    path: &str,
    id: &str,
    errors: &mut Vec<shape::Diagnostic>,
) {
    let title_path = ptr(path, "title");
    let title = scope::Expression {
        text: create["title"].as_str().unwrap_or_default(),
        path: &title_path,
        step_id: id,
        kind: scope::ExpressionKind::Value,
    };
    match checked(walker, &title) {
        Err(error) => errors.push(error),
        Ok(Some(schema::Type::Str | schema::Type::Enum(_))) => {}
        Ok(_) => errors.push(diag(
            "task_title_type",
            &title_path,
            Some(id),
            "a task title is text: the expression must give a str, never None",
        )),
    }
    if !crate::kanban::fits(
        create["category"].as_str().unwrap_or_default(),
        crate::kanban::MAX_CATEGORY,
    ) {
        errors.push(diag(
            "task_category_bounds",
            &ptr(path, "category"),
            Some(id),
            &format!(
                "a category has 1 to {} characters",
                crate::kanban::MAX_CATEGORY
            ),
        ));
    }
    let data_path = ptr(path, "data");
    let data = create["data"].as_object().expect("schema checked");
    if data.len() > MAX_TASK_DATA_FIELDS {
        errors.push(diag(
            "task_data_too_large",
            &data_path,
            Some(id),
            &format!("a task step projects at most {MAX_TASK_DATA_FIELDS} fields"),
        ));
    }
    for (name, expression) in data {
        let field_path = ptr(&data_path, name);
        let valid_name = name.len() <= MAX_TASK_DATA_NAME
            && name
                .bytes()
                .enumerate()
                .all(|(i, b)| b.is_ascii_lowercase() || b == b'_' || (i > 0 && b.is_ascii_digit()))
            && !name.is_empty();
        if !valid_name {
            errors.push(diag(
                "invalid_task_data_name",
                &field_path,
                Some(id),
                "a field name is lowercase letters, digits and _, at most 32 characters",
            ));
        }
        let field = scope::Expression {
            text: expression.as_str().unwrap_or_default(),
            path: &field_path,
            step_id: id,
            kind: scope::ExpressionKind::Value,
        };
        match checked(walker, &field) {
            Err(error) => errors.push(error),
            Ok(Some(value)) if scalar(&value) => {}
            Ok(Some(schema::Type::Date | schema::Type::DateTime)) => errors.push(diag(
                "task_data_type",
                &field_path,
                Some(id),
                "a date has no stored form yet: store it as text with str(...)",
            )),
            Ok(_) => errors.push(diag(
                "task_data_type",
                &field_path,
                Some(id),
                "a task field holds one projected value (text, number, truth value), never a whole object or list",
            )),
        }
    }
    if let Some(waiting_for) = create.get("waiting_for") {
        task_waiting_for(walker, waiting_for, &ptr(path, "waiting_for"), id, errors);
    }
    if let Some(after) = create.get("after") {
        task_after(walker, after, &ptr(path, "after"), id, errors);
    }
    // The automatic start is a literal request checked here, never computed from an event: a
    // definition can only ask the board to start a task assigned to a persona, whose own switch
    // still decides whether anything starts.
    if create.get("start").and_then(Value::as_str) == Some("auto")
        && !create
            .get("assignee")
            .and_then(Value::as_str)
            .is_some_and(|assignee| {
                assignee
                    .strip_prefix("persona:")
                    .is_some_and(|id| !id.is_empty())
            })
    {
        errors.push(diag(
            "task_start_needs_persona",
            &ptr(path, "start"),
            Some(id),
            "an automatic start needs a persona assignee",
        ));
    }
}

/// Check the predecessor list of a `task.create` step: 1 to [`crate::kanban::MAX_DEPENDENCIES`]
/// distinct text expressions, each evaluated to a task id, usually a quoted literal or an earlier
/// step's `task_id`.
fn task_after(
    walker: &Walker<'_>,
    after: &Value,
    path: &str,
    id: &str,
    errors: &mut Vec<shape::Diagnostic>,
) {
    let items = after.as_array().expect("schema checked");
    if items.is_empty() || items.len() > crate::kanban::MAX_DEPENDENCIES {
        errors.push(diag(
            "task_after_count",
            path,
            Some(id),
            &format!(
                "a task waits for 1 to {} predecessors",
                crate::kanban::MAX_DEPENDENCIES
            ),
        ));
    }
    let mut seen = std::collections::BTreeSet::new();
    for (index, expression) in items.iter().enumerate() {
        let item_path = ptr(path, &index.to_string());
        let text = expression.as_str().unwrap_or_default();
        if !seen.insert(text) {
            errors.push(diag(
                "task_after_duplicate",
                &item_path,
                Some(id),
                "a predecessor is named once",
            ));
        }
        match checked(
            walker,
            &scope::Expression {
                text,
                path: &item_path,
                step_id: id,
                kind: scope::ExpressionKind::Value,
            },
        ) {
            Err(error) => errors.push(error),
            Ok(Some(schema::Type::Str | schema::Type::Enum(_))) => {}
            Ok(_) => errors.push(diag(
                "task_after_type",
                &item_path,
                Some(id),
                "a predecessor is text: the expression must give a str, never None",
            )),
        }
    }
}

/// Check a structured wait object shared by `task.create` and `task.find`: its keys follow the
/// wait name rule, `kind` is reserved for the owner's manual wait, and each value is a text
/// expression, so the driver never has to guess what a non-text value meant.
fn task_waiting_for(
    walker: &Walker<'_>,
    waiting_for: &Value,
    path: &str,
    id: &str,
    errors: &mut Vec<shape::Diagnostic>,
) {
    let waiting = waiting_for.as_object().expect("schema checked");
    if waiting.is_empty() || waiting.len() > crate::kanban::MAX_WAITING_FOR_KEYS {
        errors.push(diag(
            "task_waiting_for_count",
            path,
            Some(id),
            &format!(
                "a structured wait names 1 to {} keys",
                crate::kanban::MAX_WAITING_FOR_KEYS
            ),
        ));
    }
    for (name, expression) in waiting {
        let field_path = ptr(path, name);
        if name == "kind" {
            errors.push(diag(
                "reserved_task_waiting_for_name",
                &field_path,
                Some(id),
                "kind is reserved for the owner's manual wait",
            ));
        } else if !crate::kanban::valid_waiting_for_key(name) {
            errors.push(diag(
                "invalid_task_waiting_for_name",
                &field_path,
                Some(id),
                "a wait key is a lowercase letter followed by lowercase letters, digits or _",
            ));
        }
        let checked_value = checked(
            walker,
            &scope::Expression {
                text: expression.as_str().unwrap_or_default(),
                path: &field_path,
                step_id: id,
                kind: scope::ExpressionKind::Value,
            },
        );
        let accepted = match checked_value {
            Err(error) => {
                errors.push(error);
                continue;
            }
            Ok(Some(schema::Type::Str | schema::Type::Enum(_))) => true,
            Ok(_) => false,
        };
        if !accepted {
            errors.push(diag(
                "task_waiting_for_type",
                &field_path,
                Some(id),
                "a wait value is text: the expression must give a str, never None",
            ));
        }
    }
}

/// Whether `expression` is an N0 string literal whose value is `waiting`, in either quote style.
fn is_waiting_literal(expression: &Value) -> bool {
    expression
        .as_str()
        .and_then(|text| syntax::parse(text, &syntax::Limits::default()).ok())
        .is_some_and(|expr| matches!(expr.kind, syntax::Kind::Str(ref value) if value == "waiting"))
}

/// Check a `task` step that looks one task up: its criteria follow [`task_find_criteria`].
fn task_find(
    walker: &Walker<'_>,
    find: &serde_json::Map<String, Value>,
    path: &str,
    id: &str,
    errors: &mut Vec<shape::Diagnostic>,
) {
    task_find_criteria(walker, find, path, id, errors);
}

/// Check a task lookup's criteria, shared by `task.find` and `find_tasks`: at least one
/// criterion, each field it names is a text expression, so the driver never has to guess what a
/// non-text value meant, and a structured wait follows the same rules as on creation. A
/// `waiting_for` find already selects waiting tasks, so `state` together with it may only be the
/// literal `'waiting'`.
fn task_find_criteria(
    walker: &Walker<'_>,
    criteria: &serde_json::Map<String, Value>,
    path: &str,
    id: &str,
    errors: &mut Vec<shape::Diagnostic>,
) {
    if criteria.is_empty() {
        errors.push(diag(
            "task_find_criteria",
            path,
            Some(id),
            "a find step names at least one criterion: state, assignee, category or waiting_for",
        ));
    }
    if let Some(waiting_for) = criteria.get("waiting_for") {
        task_waiting_for(walker, waiting_for, &ptr(path, "waiting_for"), id, errors);
        if let Some(state) = criteria.get("state")
            && !is_waiting_literal(state)
        {
            errors.push(diag(
                "task_find_state_waiting",
                &ptr(path, "state"),
                Some(id),
                "a find by waiting_for already selects waiting tasks: state may only be 'waiting'",
            ));
        }
    }
    for (name, expression) in criteria {
        if name == "waiting_for" {
            continue;
        }
        let field_path = ptr(path, name);
        let checked_value = checked(
            walker,
            &scope::Expression {
                text: expression.as_str().unwrap_or_default(),
                path: &field_path,
                step_id: id,
                kind: scope::ExpressionKind::Value,
            },
        );
        let accepted = match checked_value {
            Err(error) => {
                errors.push(error);
                continue;
            }
            Ok(Some(schema::Type::Str | schema::Type::Enum(_))) => true,
            Ok(_) => false,
        };
        if !accepted {
            errors.push(diag(
                "task_find_type",
                &field_path,
                Some(id),
                "a find step matches on text: the expression must give a str, never None",
            ));
        }
    }
}

/// Check a `task` step that moves an existing task: the target id and the state are text
/// expressions over what earlier steps committed, the revision the definition quotes is a
/// number, and the result it records is text. An expression that could give nothing fails here,
/// because the store is never asked to update a task it cannot name.
fn task_update(
    walker: &Walker<'_>,
    task: &serde_json::Map<String, Value>,
    path: &str,
    id: &str,
    errors: &mut Vec<shape::Diagnostic>,
) {
    for (name, message) in [
        (
            "update",
            "a task update names its task with text: the expression must give a str, never None",
        ),
        (
            "state",
            "a task's target state is text: the expression must give a str, never None",
        ),
        (
            "revision",
            "the revision a definition quotes is a number: the expression must give an int, never None",
        ),
        (
            "result",
            "a recorded result is text: the expression must give a str, never None",
        ),
    ] {
        let Some(expression) = task.get(name) else {
            continue;
        };
        let field_path = ptr(path, name);
        let checked_value = checked(
            walker,
            &scope::Expression {
                text: expression.as_str().unwrap_or_default(),
                path: &field_path,
                step_id: id,
                kind: scope::ExpressionKind::Value,
            },
        );
        let accepted = match checked_value {
            Err(error) => {
                errors.push(error);
                continue;
            }
            Ok(Some(schema::Type::Int)) if name == "revision" => true,
            Ok(Some(schema::Type::Str | schema::Type::Enum(_))) if name != "revision" => true,
            Ok(_) => false,
        };
        if !accepted {
            errors.push(diag("task_update_type", &field_path, Some(id), message));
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

/// Check one declared tool or transform result field: a valid name, a schema inside the admitted
/// primitive/array/object subset, and at most [`MAX_RESULT_CONTAINERS`] nested containers.
fn check_result_field(
    field: &str,
    declared: &Value,
    result_path: &str,
    id: &str,
    invalid_code: &'static str,
    errors: &mut Vec<shape::Diagnostic>,
) {
    let field_path = ptr(result_path, field);
    let valid_name = field.len() <= MAX_TASK_DATA_NAME
        && field
            .bytes()
            .enumerate()
            .all(|(i, b)| b.is_ascii_lowercase() || b == b'_' || (i > 0 && b.is_ascii_digit()))
        && !field.is_empty();
    if !valid_name {
        errors.push(diag(
            invalid_code,
            &field_path,
            Some(id),
            "a result field is lowercase letters, digits and _, at most 32 characters, with a primitive, array or object schema whose required names are declared properties",
        ));
        return;
    }
    match schema::from_schema(declared) {
        Ok(ty) if result_containers(&ty) <= MAX_RESULT_CONTAINERS => {}
        Ok(_) => errors.push(diag(
            "result_container_depth",
            &field_path,
            Some(id),
            &format!(
                "a result field nests at most {MAX_RESULT_CONTAINERS} containers (arrays or objects)"
            ),
        )),
        Err(_) => errors.push(diag(
            invalid_code,
            &field_path,
            Some(id),
            "a result field is lowercase letters, digits and _, at most 32 characters, with a primitive, array or object schema whose required names are declared properties",
        )),
    }
}

/// Check the bounded text a `tool` step declares as its answer: a size within the engine's bound
/// and an explicit choice for a longer text, never a default the owner did not read.
fn tool_text(text: &Value, path: &str, id: &str, errors: &mut Vec<shape::Diagnostic>) {
    if !text["max_bytes"]
        .as_i64()
        .is_some_and(|n| (1..=MAX_TOOL_TEXT_BYTES).contains(&n))
    {
        errors.push(diag(
            "tool_text_bounds",
            &ptr(path, "max_bytes"),
            Some(id),
            &format!("a tool's text keeps 1 to {MAX_TOOL_TEXT_BYTES} bytes"),
        ));
    }
    if !matches!(text["too_long"].as_str(), Some("refuse" | "truncate")) {
        errors.push(diag(
            "tool_text_too_long",
            &ptr(path, "too_long"),
            Some(id),
            "say what happens to a longer text: \"refuse\" fails the step, \"truncate\" keeps its beginning",
        ));
    }
}

/// Check a `tool` step the schema shaped: an MCP or read-only native tool the persona may call
/// now, scalar arguments compatible with its advertised input schema, and either a result of
/// named primitive, array or object fields nested at most three containers, or a bounded text.
fn tool_call(
    walker: &Walker<'_>,
    tool: &serde_json::Map<String, Value>,
    path: &str,
    id: &str,
    errors: &mut Vec<shape::Diagnostic>,
) {
    let native = tool.get("native").and_then(Value::as_str);
    if let Some(name) = native
        && !STEP_NATIVE_TOOLS.contains(&name)
    {
        errors.push(diag(
            "native_tool_not_read_only",
            &ptr(path, "native"),
            Some(id),
            &format!(
                "a tool step cannot call {name:?}: only the read-only native tools {} are allowed",
                STEP_NATIVE_TOOLS.join(", ")
            ),
        ));
        return;
    }
    let (server, name) = match native {
        Some(name) => (NATIVE_SERVER, name),
        None => (
            tool["server"].as_str().unwrap_or_default(),
            tool["name"].as_str().unwrap_or_default(),
        ),
    };
    let known = walker
        .context
        .tools
        .iter()
        .find(|t| t.server == server && t.name == name);
    let extension = server.strip_prefix(WORKFLOW_SERVER);
    let access = tool.get("access").and_then(Value::as_str);
    let opened = known
        .and_then(|t| t.input_schema)
        .and_then(|schema| schema.get("workflow")?.as_str());
    match extension {
        None if access.is_some() => errors.push(diag(
            "tool_access",
            &ptr(path, "access"),
            Some(id),
            "access is only said of an extension's tool",
        )),
        Some(_) if known.is_some() && access != opened => errors.push(diag(
            "tool_access",
            &ptr(path, "access"),
            Some(id),
            &format!(
                "say \"access\": {:?}, what the extension's manifest says of this tool: the owner reads it on the question",
                opened.unwrap_or("read")
            ),
        )),
        _ => {}
    }
    let takes = known
        .and_then(|t| t.input_schema)
        .and_then(|schema| schema.get("takes")?.as_object());
    if let Some(takes) = takes.filter(|_| extension.is_some()) {
        let expected: serde_json::Map<String, Value> = tool["arguments"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(name, _)| Some((name.clone(), takes.get(name)?.clone())))
            .collect();
        let expected = Value::Object(expected);
        if tool
            .get("takes")
            .unwrap_or(&Value::Object(Default::default()))
            != &expected
        {
            errors.push(diag(
                "tool_takes",
                &ptr(path, "takes"),
                Some(id),
                &format!(
                    "say \"takes\": {expected}, the type of each input the step gives, as the extension's manifest says it: the owner approves these meanings"
                ),
            ));
        }
    } else if extension.is_none() && tool.get("takes").is_some() {
        errors.push(diag(
            "tool_takes",
            &ptr(path, "takes"),
            Some(id),
            "takes is only said of an extension's tool",
        ));
    }
    if extension.is_some() && tool.contains_key("text") {
        errors.push(diag(
            "tool_access",
            &ptr(path, "text"),
            Some(id),
            "an extension's tool answers with fields: declare result",
        ));
        return;
    }
    if known.is_none() && extension.is_some() {
        errors.push(diag(
            "unavailable_tool",
            path,
            Some(id),
            "no extension in service opens this tool to workflows: write `workflow = \"read\"` or `\"write\"` under it in extension.toml, propose the extension, wait for the owner to approve its question, then propose this workflow",
        ));
    } else if known.is_none() {
        errors.push(diag(
            "unavailable_tool",
            path,
            Some(id),
            if native.is_some() {
                "the workflow's persona does not hold this native tool now"
            } else {
                "the workflow's persona has no such tool now: name its exact server id and the tool's own name on that server"
            },
        ));
    }
    let input = known.and_then(|t| t.input_schema);
    let properties = input.and_then(|schema| schema.get("properties")?.as_object());
    let closed =
        input.and_then(|schema| schema.get("additionalProperties")) == Some(&Value::Bool(false));
    let arguments_path = ptr(path, "arguments");
    let arguments = tool["arguments"].as_object().expect("schema checked");
    for (argument, expression) in arguments {
        let argument_path = ptr(&arguments_path, argument);
        let checked_value = checked(
            walker,
            &scope::Expression {
                text: expression.as_str().unwrap_or_default(),
                path: &argument_path,
                step_id: id,
                kind: scope::ExpressionKind::Value,
            },
        );
        let actual = match checked_value {
            Err(error) => {
                errors.push(error);
                continue;
            }
            Ok(Some(value)) if scalar(&value) => value,
            Ok(_) => {
                errors.push(diag(
                    "tool_argument_type",
                    &argument_path,
                    Some(id),
                    "a tool argument is one value (text, number, truth value), never a date, object or list",
                ));
                continue;
            }
        };
        match properties.and_then(|p| p.get(argument)) {
            None if closed => errors.push(diag(
                "unknown_tool_argument",
                &argument_path,
                Some(id),
                "the tool's input schema has no such argument",
            )),
            None => {}
            Some(expected) => {
                // Only a primitive property is compared; anything richer is left to the server.
                if let Ok(expected) = schema::from_schema(expected)
                    && scalar(&expected)
                    && !(actual == expected
                        || (actual == schema::Type::Int && expected == schema::Type::Number)
                        || matches!(&expected, schema::Type::Optional(inner) if **inner == actual))
                {
                    errors.push(diag(
                        "tool_argument_type",
                        &argument_path,
                        Some(id),
                        "the argument's type does not match the tool's input schema",
                    ));
                }
            }
        }
    }
    for required in input
        .and_then(|schema| schema.get("required")?.as_array())
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        if !arguments.contains_key(required) {
            errors.push(diag(
                "missing_tool_argument",
                &arguments_path,
                Some(id),
                &format!("the tool requires the argument {required:?}"),
            ));
        }
    }
    if let Some(text) = tool.get("text") {
        tool_text(text, &ptr(path, "text"), id, errors);
        return;
    }
    let result_path = ptr(path, "result");
    for (field, declared) in tool["result"].as_object().expect("schema checked") {
        check_result_field(
            field,
            declared,
            &result_path,
            id,
            "invalid_tool_result",
            errors,
        );
    }
}

/// Check an `agent` step the schema shaped: a bounded goal that says something, at most a few
/// named scalar arguments, an output limit and timeout within the engine's bounds, the exact
/// tools it grants, and the closed result its final answer must match, if it declares one.
fn agent_turn(
    walker: &Walker<'_>,
    agent: &serde_json::Map<String, Value>,
    path: &str,
    id: &str,
    errors: &mut Vec<shape::Diagnostic>,
) {
    let goal = agent["goal"].as_str().unwrap_or_default();
    if goal.trim().is_empty() || goal.chars().count() > MAX_AGENT_GOAL {
        errors.push(diag(
            "agent_goal_bounds",
            &ptr(path, "goal"),
            Some(id),
            &format!("a goal says something, in at most {MAX_AGENT_GOAL} characters"),
        ));
    }
    let arguments_path = ptr(path, "arguments");
    let arguments = agent["arguments"].as_object().expect("schema checked");
    model_arguments(walker, arguments, &arguments_path, id, "agent", errors);
    let within = |key: &str, max: i64| agent[key].as_i64().is_some_and(|n| (1..=max).contains(&n));
    if !within("max_output_tokens", MAX_AGENT_OUTPUT_TOKENS) {
        errors.push(diag(
            "agent_limit_bounds",
            &ptr(path, "max_output_tokens"),
            Some(id),
            &format!("an output limit is 1 to {MAX_AGENT_OUTPUT_TOKENS} tokens"),
        ));
    }
    if !within("timeout_s", MAX_AGENT_TIMEOUT_S) {
        errors.push(diag(
            "agent_limit_bounds",
            &ptr(path, "timeout_s"),
            Some(id),
            &format!("a timeout is 1 to {MAX_AGENT_TIMEOUT_S} seconds"),
        ));
    }
    agent_tools(walker, agent, path, id, errors);
    if let Some(result) = agent.get("result") {
        callable::object_schema(
            result,
            &ptr(path, "result"),
            Some(id),
            &callable::ObjectSchemaCodes {
                what: "an agent result",
                containers: "agent_result_containers",
                not_object: "agent_result_not_object",
                invalid: "invalid_agent_result",
            },
            errors,
        );
    }
}

/// Check the tools an `agent` step lists: each a native tool of the fixed list or
/// `workflow:<id>` of a callable workflow in the approved catalogue that allows this workflow's
/// persona, none twice, at most [`MAX_AGENT_TOOLS`]. The approved version is the grant, so an
/// entry the host could not honour at each call is refused when the version is proposed, never
/// left to fail mid-run. A workflow the catalogue does not hold is refused too: nothing can be
/// said about what it would do.
fn agent_tools(
    walker: &Walker<'_>,
    agent: &serde_json::Map<String, Value>,
    path: &str,
    id: &str,
    errors: &mut Vec<shape::Diagnostic>,
) {
    let tools_path = ptr(path, "tools");
    let tools = agent["tools"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    if tools.len() > MAX_AGENT_TOOLS {
        errors.push(diag(
            "agent_tools_too_many",
            &tools_path,
            Some(id),
            &format!("an agent step lists at most {MAX_AGENT_TOOLS} tools"),
        ));
    }
    let mut seen = HashSet::new();
    for (index, tool) in tools.iter().enumerate() {
        let tool_path = ptr(&tools_path, &index.to_string());
        let name = tool.as_str().unwrap_or_default();
        if !seen.insert(name) {
            errors.push(diag(
                "duplicate_agent_tool",
                &tool_path,
                Some(id),
                &format!("the tool {name:?} is listed twice"),
            ));
            continue;
        }
        if let Some(target) = name.strip_prefix(AGENT_MCP_TOOL_PREFIX) {
            let held = target.split_once('/').is_some_and(|(server, tool)| {
                walker
                    .context
                    .tools
                    .iter()
                    .any(|known| known.server == server && known.name == tool)
            });
            if !held {
                errors.push(diag(
                    "unavailable_tool",
                    &tool_path,
                    Some(id),
                    &format!(
                        "the workflow's persona has no tool {name:?} now: write it \"mcp:<server>/<tool>\" with the exact names mcp_servers lists, and if the persona is not granted it, propose that grant with persona_propose, wait until the owner has accepted it, then propose again"
                    ),
                ));
            }
            continue;
        }
        let Some(target) = name.strip_prefix(AGENT_WORKFLOW_TOOL_PREFIX) else {
            if !AGENT_NATIVE_TOOLS.contains(&name) {
                errors.push(diag(
                    "unknown_agent_tool",
                    &tool_path,
                    Some(id),
                    &format!(
                        "no tool {name:?}; expected one of {} or \"{AGENT_WORKFLOW_TOOL_PREFIX}<callable workflow id>\"",
                        AGENT_NATIVE_TOOLS.join(", ")
                    ),
                ));
            }
            continue;
        };
        if target.len() > 200
            || target.is_empty()
            || !target
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            errors.push(diag(
                "invalid_agent_tool_workflow",
                &tool_path,
                Some(id),
                "a workflow tool names a literal workflow id: \"workflow:<id>\"",
            ));
            continue;
        }
        match walker.callees.get(target) {
            None => errors.push(diag(
                "unknown_agent_tool_workflow",
                &tool_path,
                Some(id),
                &format!("no approved workflow {target:?} to list as a tool"),
            )),
            Some(callee) => {
                let allowed = callee
                    .pointer("/callable/allow")
                    .and_then(Value::as_array)
                    .is_some_and(|allow| {
                        allow
                            .iter()
                            .any(|persona| persona.as_str() == Some(walker.persona))
                    });
                if !allowed {
                    errors.push(diag(
                        "agent_tool_workflow_not_callable",
                        &tool_path,
                        Some(id),
                        &format!(
                            "workflow {target:?} is not callable by persona {:?}: its callable contract must allow it",
                            walker.persona
                        ),
                    ));
                }
            }
        }
    }
}

fn model_arguments(
    walker: &Walker<'_>,
    arguments: &serde_json::Map<String, Value>,
    arguments_path: &str,
    id: &str,
    kind: &str,
    errors: &mut Vec<shape::Diagnostic>,
) {
    if arguments.len() > MAX_AGENT_ARGUMENTS {
        errors.push(diag(
            if kind == "agent" {
                "agent_arguments_too_many"
            } else {
                "decide_arguments_too_many"
            },
            arguments_path,
            Some(id),
            &format!("a {kind} step projects at most {MAX_AGENT_ARGUMENTS} arguments"),
        ));
    }
    for (name, expression) in arguments {
        let argument_path = ptr(arguments_path, name);
        let valid_name = name.len() <= MAX_TASK_DATA_NAME
            && !name.is_empty()
            && name
                .bytes()
                .enumerate()
                .all(|(i, b)| b.is_ascii_lowercase() || b == b'_' || (i > 0 && b.is_ascii_digit()));
        if !valid_name {
            errors.push(diag(
                if kind == "agent" {
                    "invalid_agent_argument_name"
                } else {
                    "invalid_decide_argument_name"
                },
                &argument_path,
                Some(id),
                "an argument name is lowercase letters, digits and _, at most 32 characters",
            ));
        }
        let checked_value = checked(
            walker,
            &scope::Expression {
                text: expression.as_str().unwrap_or_default(),
                path: &argument_path,
                step_id: id,
                kind: scope::ExpressionKind::Value,
            },
        );
        match checked_value {
            Err(error) => errors.push(error),
            Ok(Some(value)) if scalar(&value) => {}
            Ok(_) => errors.push(diag(
                if kind == "agent" { "agent_argument_type" } else { "decide_argument_type" },
                &argument_path,
                Some(id),
                "an argument is one value (text, number, truth value), never a date, object or list",
            )),
        }
    }
}

/// Check a `transform` step the schema shaped: a program the worker runs (never parsed here), a
/// source object projected from at most a few named N0 arguments of any serializable value, a
/// closed set of primitive, array or object result fields nested at most three containers later
/// steps read, and limits within the worker's bounds.
fn transform_step(
    walker: &Walker<'_>,
    transform: &serde_json::Map<String, Value>,
    path: &str,
    id: &str,
    errors: &mut Vec<shape::Diagnostic>,
) {
    let program = transform["program"].as_str().unwrap_or_default();
    if program.trim().is_empty() || program.len() > MAX_TRANSFORM_PROGRAM_BYTES {
        errors.push(diag(
            "transform_program_bounds",
            &ptr(path, "program"),
            Some(id),
            &format!(
                "a transform program says something, in at most {MAX_TRANSFORM_PROGRAM_BYTES} bytes; its syntax is checked by the worker at execution, not here"
            ),
        ));
    }
    let arguments_path = ptr(path, "arguments");
    let arguments = transform["arguments"].as_object().expect("schema checked");
    if arguments.len() > MAX_TRANSFORM_ARGUMENTS {
        errors.push(diag(
            "transform_arguments_too_many",
            &arguments_path,
            Some(id),
            &format!("a transform step projects at most {MAX_TRANSFORM_ARGUMENTS} arguments"),
        ));
    }
    for (name, expression) in arguments {
        let argument_path = ptr(&arguments_path, name);
        let valid_name = name.len() <= MAX_TASK_DATA_NAME
            && !name.is_empty()
            && name
                .bytes()
                .enumerate()
                .all(|(i, b)| b.is_ascii_lowercase() || b == b'_' || (i > 0 && b.is_ascii_digit()));
        if !valid_name {
            errors.push(diag(
                "invalid_transform_argument_name",
                &argument_path,
                Some(id),
                "an argument name is lowercase letters, digits and _, at most 32 characters",
            ));
        }
        let checked_value = checked(
            walker,
            &scope::Expression {
                text: expression.as_str().unwrap_or_default(),
                path: &argument_path,
                step_id: id,
                kind: scope::ExpressionKind::Value,
            },
        );
        match checked_value {
            // Any N0 value serializes to the worker's `source`: scalar, list, object, date,
            // datetime, optional. Unlike `agent`/`decide` arguments, none of those is refused.
            Err(error) => errors.push(error),
            Ok(Some(_)) => {}
            Ok(None) => errors.push(diag(
                "transform_argument_type",
                &argument_path,
                Some(id),
                "the argument's type is unavailable",
            )),
        }
    }
    let result_path = ptr(path, "result");
    for (field, declared) in transform["result"].as_object().expect("schema checked") {
        check_result_field(
            field,
            declared,
            &result_path,
            id,
            "invalid_transform_result",
            errors,
        );
    }
    // Ceilings, not floors: a limit below 1 is refused by the schema's `minimum`, so a limit that
    // reaches this walk is `>= 1` and only the ceiling can breach. The check names the offending
    // field with its own code rather than a step-level schema refusal.
    if let Some(limits) = transform.get("limits") {
        for (field, max) in [
            ("cpu_ms", MAX_TRANSFORM_CPU_MS),
            ("memory_bytes", MAX_TRANSFORM_MEMORY_BYTES),
            ("output_bytes", MAX_TRANSFORM_OUTPUT_BYTES),
        ] {
            if limits
                .get(field)
                .and_then(Value::as_i64)
                .is_some_and(|n| !(1..=max).contains(&n))
            {
                errors.push(diag(
                    "transform_limit_bounds",
                    &ptr(&ptr(path, "limits"), field),
                    Some(id),
                    &format!("a {field} limit is 1 to {max}"),
                ));
            }
        }
    }
}

/// Check a `seen` step the schema shaped: a literal set name and a non-optional text key
/// expression. The schema already narrowed `mode` to `check` or `add`.
fn seen_step(
    walker: &Walker<'_>,
    seen: &serde_json::Map<String, Value>,
    path: &str,
    id: &str,
    errors: &mut Vec<shape::Diagnostic>,
) {
    let set = seen["set"].as_str().unwrap_or_default();
    if set.is_empty()
        || set.len() > 32
        || !set
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    {
        errors.push(diag(
            "seen_set_invalid",
            &ptr(path, "set"),
            Some(id),
            "a seen set is lowercase letters, digits and _, 1 to 32 characters",
        ));
    }
    let key_path = ptr(path, "key");
    let key = scope::Expression {
        text: seen["key"].as_str().unwrap_or_default(),
        path: &key_path,
        step_id: id,
        kind: scope::ExpressionKind::Value,
    };
    match checked(walker, &key) {
        Err(error) => errors.push(error),
        Ok(Some(schema::Type::Str | schema::Type::Enum(_))) => {}
        Ok(_) => errors.push(diag(
            "seen_key_type",
            &key_path,
            Some(id),
            "a seen key is text: the expression must give a str, never None",
        )),
    }
}

/// The event kind a subscription names an instant for: one wake of the workflow at `at`.
pub const CLOCK_ONCE: &str = "clock.once@1";

/// The instant of `definition`'s `clock.once@1` subscription, as written and in Unix
/// milliseconds rounded up ([`crate::input::instant_ms`], as its event is admitted), when it
/// has exactly that one subscription with a valid instant.
pub fn clock_instant(definition: &Value) -> Option<(String, i64)> {
    let [subscription] = definition["subscribe"].as_array()?.as_slice() else {
        return None;
    };
    if subscription["event"] != CLOCK_ONCE {
        return None;
    }
    let at = subscription["at"].as_str()?;
    Some((at.to_owned(), crate::input::instant_ms(at)?))
}

/// A `clock.once@1` subscription is the workflow's only one and names its instant in RFC 3339
/// with `Z` or an explicit offset; no other subscription names an instant. Whether the instant
/// is still ahead is the engine's check: it knows the time.
fn clock_subscription(document: &Value) -> Vec<shape::Diagnostic> {
    let mut errors = Vec::new();
    let subscriptions = document["subscribe"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    for (i, subscription) in subscriptions.iter().enumerate() {
        let path = format!("/subscribe/{i}");
        let clock = subscription["event"] == CLOCK_ONCE;
        match (clock, subscription.get("at")) {
            (false, Some(_)) => errors.push(diag(
                "unexpected_instant",
                &ptr(&path, "at"),
                None,
                "only a clock.once@1 subscription names an instant",
            )),
            (true, None) => errors.push(diag(
                "missing_instant",
                &path,
                None,
                "a clock.once@1 subscription names its instant in `at`",
            )),
            (true, Some(at)) => {
                if at
                    .as_str()
                    .is_none_or(|at| crate::input::instant_ms(at).is_none())
                {
                    errors.push(diag(
                        "invalid_instant",
                        &ptr(&path, "at"),
                        None,
                        "an instant in RFC 3339 with T, Z or an explicit offset and at most nanoseconds, such as 2026-12-15T08:00:00+01:00",
                    ));
                }
                if subscriptions.len() != 1 {
                    errors.push(diag(
                        "clock_not_alone",
                        &path,
                        None,
                        "a workflow woken by the clock has no other subscription",
                    ));
                }
            }
            (false, None) => {}
        }
    }
    errors
}

/// The event kind a subscription names a recurring schedule for: a wake of the workflow at each
/// occurrence of a five-field cron expression, in a named zone.
pub const CLOCK_CRON: &str = "clock.cron@1";

/// The schedule of `definition`'s `clock.cron@1` subscription, when it has exactly that one
/// subscription and the expression, zone and catch-up policy are ones this build accepts.
pub fn cron_schedule(definition: &Value) -> Option<crate::time::cron::Schedule> {
    let [subscription] = definition["subscribe"].as_array()?.as_slice() else {
        return None;
    };
    if subscription["event"] != CLOCK_CRON {
        return None;
    }
    let policy = match subscription.get("catch_up") {
        None => None,
        Some(policy) => Some(policy.as_str()?),
    };
    crate::time::cron::Schedule::parse(
        subscription["expression"].as_str()?,
        subscription["timezone"].as_str()?,
        policy,
    )
    .ok()
}

/// A `clock.cron@1` subscription is the workflow's only one and names its expression and zone,
/// and optionally what to do about occurrences missed while the host was off; no other
/// subscription names a schedule. (An instant on a cron is refused by `clock_subscription`.)
fn cron_subscription(document: &Value) -> Vec<shape::Diagnostic> {
    use crate::time::cron::{CronError, Schedule};
    let mut errors = Vec::new();
    let subscriptions = document["subscribe"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    for (i, subscription) in subscriptions.iter().enumerate() {
        let path = format!("/subscribe/{i}");
        if subscription["event"] != CLOCK_CRON {
            for key in ["expression", "timezone", "catch_up"] {
                if subscription.get(key).is_some() {
                    errors.push(diag(
                        "unexpected_schedule",
                        &ptr(&path, key),
                        None,
                        "only a clock.cron@1 subscription names an expression, a time zone and a catch-up policy",
                    ));
                }
            }
            continue;
        }
        let text = |key: &str| {
            subscription[key].as_str().ok_or_else(|| {
                diag(
                    "missing_schedule",
                    &ptr(&path, key),
                    None,
                    &format!("a clock.cron@1 subscription names its `{key}` as text"),
                )
            })
        };
        let policy = match subscription.get("catch_up") {
            None => Ok(None),
            Some(policy) => policy.as_str().map(Some).ok_or_else(|| {
                diag(
                    "invalid_schedule",
                    &ptr(&path, "catch_up"),
                    None,
                    "`catch_up` is once, all or skip",
                )
            }),
        };
        match (text("expression"), text("timezone"), policy) {
            (Ok(expression), Ok(timezone), Ok(policy)) => {
                if let Err(error) = Schedule::parse(expression, timezone, policy) {
                    let key = match error {
                        CronError::Zone(_) => "timezone",
                        CronError::Policy(_) => "catch_up",
                        _ => "expression",
                    };
                    errors.push(diag(
                        "invalid_schedule",
                        &ptr(&path, key),
                        None,
                        &error.to_string(),
                    ));
                }
            }
            (expression, timezone, policy) => {
                errors.extend(expression.err());
                errors.extend(timezone.err());
                errors.extend(policy.err());
            }
        }
        if subscriptions.len() != 1 {
            errors.push(diag(
                "clock_not_alone",
                &path,
                None,
                "a workflow woken by the clock has no other subscription",
            ));
        }
    }
    errors
}

/// The event kind a subscription names one task for: one wake of the workflow when the owner
/// finishes that task, to do at the revision named, by marking it done.
pub const KANBAN_OWNER_DONE: &str = "kanban.owner_done@1";

/// The task and the revision it has before the owner finishes it, of `definition`'s
/// `kanban.owner_done@1` subscription, when it has exactly that one subscription with both.
pub fn owner_done_binding(definition: &Value) -> Option<(String, u64)> {
    let [subscription] = definition["subscribe"].as_array()?.as_slice() else {
        return None;
    };
    if subscription["event"] != KANBAN_OWNER_DONE {
        return None;
    }
    let task = subscription["task_id"]
        .as_str()
        .filter(|task| valid_task_id(task))?;
    let revision = subscription["revision"]
        .as_u64()
        .filter(|revision| i64::try_from(*revision).is_ok())?;
    Some((task.to_owned(), revision))
}

/// A task id as the engine writes them: never empty, never a control character. No length cap
/// beyond the definition's own: a task a workflow step created is named after its run, workflow
/// and step (`run:event:<n>:<workflow>:<step>:<iteration>`), which have none either.
fn valid_task_id(task: &str) -> bool {
    !task.is_empty() && !task.chars().any(char::is_control)
}

/// A `kanban.owner_done@1` subscription is the workflow's only one and names its task and the
/// revision that task has before it is finished; no other subscription names a task. Whether
/// the task is still to do at that revision is the engine's check: it holds the board.
fn owner_done_subscription(document: &Value) -> Vec<shape::Diagnostic> {
    let mut errors = Vec::new();
    let subscriptions = document["subscribe"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    for (i, subscription) in subscriptions.iter().enumerate() {
        let path = format!("/subscribe/{i}");
        if subscription["event"] != KANBAN_OWNER_DONE {
            for key in ["task_id", "revision"] {
                if subscription.get(key).is_some() {
                    errors.push(diag(
                        "unexpected_task",
                        &ptr(&path, key),
                        None,
                        "only a kanban.owner_done@1 subscription names a task and its revision",
                    ));
                }
            }
            continue;
        }
        if !subscription["task_id"].as_str().is_some_and(valid_task_id) {
            errors.push(diag(
                "invalid_task_binding",
                &ptr(&path, "task_id"),
                None,
                "a kanban.owner_done@1 subscription names one task by its id, without control characters",
            ));
        }
        if !subscription["revision"]
            .as_u64()
            .is_some_and(|revision| i64::try_from(revision).is_ok())
        {
            errors.push(diag(
                "invalid_task_binding",
                &ptr(&path, "revision"),
                None,
                "a kanban.owner_done@1 subscription names the revision the task has before it is finished",
            ));
        }
        if subscriptions.len() != 1 {
            errors.push(diag(
                "task_binding_not_alone",
                &path,
                None,
                "a workflow woken by the owner finishing a task has no other subscription",
            ));
        }
    }
    errors
}

/// The event kind a subscription names one provisioned webhook source for: a wake of the
/// workflow, possibly many times, each time that source signals an event, with no data.
pub const WEBHOOK_WAKE: &str = "webhook.wake@1";

/// The longest source id a `webhook.wake@1` subscription names.
pub const MAX_SOURCE_ID: usize = 64;

/// The source and credential generation of `definition`'s `webhook.wake@1` subscription, when it
/// has exactly that one subscription with both.
pub fn webhook_binding(definition: &Value) -> Option<(String, i64)> {
    let [subscription] = definition["subscribe"].as_array()?.as_slice() else {
        return None;
    };
    if subscription["event"] != WEBHOOK_WAKE {
        return None;
    }
    let source = subscription["source"]
        .as_str()
        .filter(|source| valid_source_id(source))?;
    let generation = subscription["generation"]
        .as_i64()
        .filter(|generation| *generation >= 1)?;
    Some((source.to_owned(), generation))
}

fn valid_source_id(source: &str) -> bool {
    !source.is_empty()
        && source.len() <= MAX_SOURCE_ID
        && source
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// A `webhook.wake@1` subscription is the workflow's only one and names the provisioned source
/// and the credential generation the owner approves; no other subscription names a source.
/// Whether that source exists, is active at that generation and targets this workflow is the
/// engine's check, made where it stores and activates the version.
fn webhook_subscription(document: &Value) -> Vec<shape::Diagnostic> {
    let mut errors = Vec::new();
    let subscriptions = document["subscribe"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    for (i, subscription) in subscriptions.iter().enumerate() {
        let path = format!("/subscribe/{i}");
        if subscription["event"] != WEBHOOK_WAKE {
            for key in ["source", "generation"] {
                if subscription.get(key).is_some() {
                    errors.push(diag(
                        "unexpected_source",
                        &ptr(&path, key),
                        None,
                        "only a webhook.wake@1 subscription names a source and its generation",
                    ));
                }
            }
            continue;
        }
        if !subscription["source"].as_str().is_some_and(valid_source_id) {
            errors.push(diag(
                "invalid_source_binding",
                &ptr(&path, "source"),
                None,
                &format!(
                    "a webhook.wake@1 subscription names one provisioned source by its id, 1 to {MAX_SOURCE_ID} letters, digits, '-', '_' or '.'"
                ),
            ));
        }
        if !subscription["generation"]
            .as_i64()
            .is_some_and(|generation| generation >= 1)
        {
            errors.push(diag(
                "invalid_source_binding",
                &ptr(&path, "generation"),
                None,
                "a webhook.wake@1 subscription names the source's credential generation, from 1",
            ));
        }
        if subscriptions.len() != 1 {
            errors.push(diag(
                "source_binding_not_alone",
                &path,
                None,
                "a workflow woken by a webhook source has no other subscription",
            ));
        }
    }
    errors
}
