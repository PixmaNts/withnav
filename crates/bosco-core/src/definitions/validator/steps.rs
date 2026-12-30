//! One check per kind of step that is not a task.

use std::collections::{BTreeMap, HashSet};

use super::walk::{At, Writes, scalar, textual};
use super::{
    AGENT_MCP_TOOL_PREFIX, AGENT_READ_ONLY_TOOLS, AGENT_WORKFLOW_TOOL_PREFIX, MAX_PROGRAM_BYTES,
    MAX_RESULT_CONTAINERS, MAX_TOOL_TEXT_BYTES, STEP_NATIVE_TOOLS, Tool, callable,
    result_containers,
};
use crate::app::WORKFLOW_SERVER;
use crate::canonical::pointer;
use crate::definitions::rights::NATIVE_SERVER;
use crate::definitions::workflow::{
    Agent, Answer, Ask, Call, Choose, Decide, Expressions, OutputDecl, ResultSchema, Seen,
    TextAnswer, Tool as ToolStep, Transform, Workflow,
};
use crate::n0::schema;
use serde_json::{Map, Value};

/// The longest goal an `agent` step gives its persona, in characters.
const MAX_AGENT_GOAL: usize = 2_000;
/// The most arguments a step hands to a model or a program.
const MAX_ARGUMENTS: usize = 8;
/// The highest output limit an `agent` step may set, in tokens.
const MAX_AGENT_OUTPUT_TOKENS: i64 = 16_384;
/// The longest timeout an `agent` step may set, in seconds.
const MAX_AGENT_TIMEOUT_S: i64 = 1_800;
/// The most tools one `agent` step may list: the approval question names each one, so the list has to
/// stay readable at a glance.
const MAX_AGENT_TOOLS: usize = 16;
/// The native tools an `agent` step may list by name. Closed: a tool the host adds later is
/// granted by a new entry here, reviewed with its approval wording, never by a free-form name.
/// Those after the read-only ones change something outside the run or reach beyond the machine.
const AGENT_NATIVE_TOOLS: [&str; 7] = {
    let [read, grep, glob] = AGENT_READ_ONLY_TOOLS;
    [read, grep, glob, "fetch", "write", "edit", "bash"]
};
/// The longest an `ask` step's option label may be, in characters: an option is a short choice
/// the owner reads at a glance, never a sentence.
const MAX_ASK_OPTION: usize = 120;
/// The most options an `ask` step offers.
const MAX_ASK_OPTIONS: usize = 4;
/// The highest computation budget a `transform` step may set, in milliseconds. Matches the
/// worker's `MAX_CPU_MS`.
const MAX_TRANSFORM_CPU_MS: u64 = 10_000;
/// The highest address space a `transform` step may set, in bytes. Matches the worker's
/// `MAX_MEMORY_BYTES`.
const MAX_TRANSFORM_MEMORY_BYTES: u64 = 256 * 1024 * 1024;
/// The highest reply ceiling a `transform` step may set, in bytes. Matches the worker's
/// `MAX_OUTPUT_BYTES`.
const MAX_TRANSFORM_OUTPUT_BYTES: u64 = 8 * 1024 * 1024;

/// Whether `name` is one a step gives a value it computes: lowercase letters, digits and `_`,
/// not starting with a digit, at most 32 characters.
pub(super) fn lowercase_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && name
            .bytes()
            .enumerate()
            .all(|(i, b)| b.is_ascii_lowercase() || b == b'_' || (i > 0 && b.is_ascii_digit()))
}

/// Whether `id` can be written as a literal workflow id.
fn workflow_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 200
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

/// Whether a value of type `actual` fits where `expected` is asked: the same type, or an integer
/// for a number.
fn fits(actual: &schema::Type, expected: &schema::Type) -> bool {
    actual == expected || (*actual == schema::Type::Int && *expected == schema::Type::Number)
}

pub(super) fn output(
    at: &mut At<'_>,
    values: &Expressions,
    outputs: &BTreeMap<String, OutputDecl>,
    writes: &mut Writes,
) {
    for (name, expression) in values {
        let field = pointer("/output", name);
        if let Some(actual) = at.value(&field, expression) {
            match outputs.get(name) {
                None => at.refuse("unknown_output", &field, "output is not declared"),
                Some(declared) if !fits(&actual, &declared.kind.ty()) => at.refuse(
                    "output_type_mismatch",
                    &field,
                    "output has incompatible type",
                ),
                Some(_) => {}
            }
        }
        if writes.insert(name.clone(), true).is_some() {
            at.refuse(
                "duplicate_output_write",
                &field,
                "output is already written on this route",
            );
        }
    }
}

pub(super) fn instant(at: &mut At<'_>, instant: &str) {
    at.expect(
        "/schedule/at",
        instant,
        textual,
        "schedule_at_type",
        "schedule.at must produce text",
    );
}

/// A call names a literal workflow and gives the arguments its callable input asks for.
pub(super) fn call(at: &mut At<'_>, call: &Call, callees: &BTreeMap<&str, Workflow>) {
    if !workflow_id(&call.workflow) {
        at.refuse(
            "invalid_call_target",
            "/call/workflow",
            "workflow call target must be a literal workflow ID",
        );
    }
    let input = callees
        .get(call.workflow.as_str())
        .and_then(|callee| callee.callable.as_ref())
        .map(|callable| &callable.input);
    let required = input.and_then(|input| input["required"].as_array());
    for name in required.into_iter().flatten().filter_map(Value::as_str) {
        if !call.arguments.contains_key(name) {
            at.refuse(
                "missing_call_argument",
                &pointer("/call/arguments", name),
                "required workflow call argument is missing",
            );
        }
    }
    for (name, expression) in &call.arguments {
        let field = pointer("/call/arguments", name);
        let actual = at.value(&field, expression);
        if let (Some(actual), Some(input)) = (actual, input) {
            let expected = input["properties"]
                .get(name)
                .and_then(|field| schema::from_schema(field).ok());
            if !expected.is_some_and(|expected| fits(&actual, &expected)) {
                at.refuse(
                    "invalid_call_argument",
                    &field,
                    "workflow call argument is unknown or has an incompatible type",
                );
            }
        }
    }
}

pub(super) fn seen(at: &mut At<'_>, seen: &Seen) {
    let set = &seen.set;
    if set.is_empty()
        || set.len() > 32
        || !set
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    {
        at.refuse(
            "seen_set_invalid",
            "/seen/set",
            "a seen set is lowercase letters, digits and _, 1 to 32 characters",
        );
    }
    at.expect(
        "/seen/key",
        &seen.key,
        textual,
        "seen_key_type",
        "a seen key is text: the expression must give a str, never None",
    );
}

/// The codes under which a step's arguments are refused.
struct ArgumentCodes {
    too_many: &'static str,
    name: &'static str,
    ty: &'static str,
}

/// The named values a step hands on, each of a type `accepts` takes.
fn arguments(
    at: &mut At<'_>,
    kind: &str,
    arguments: &Expressions,
    accepts: impl Fn(&schema::Type) -> bool,
    codes: ArgumentCodes,
) {
    let field = format!("/{kind}/arguments");
    if arguments.len() > MAX_ARGUMENTS {
        let message = format!("a {kind} step projects at most {MAX_ARGUMENTS} arguments");
        at.refuse(codes.too_many, &field, &message);
    }
    for (name, expression) in arguments {
        let field = pointer(&field, name);
        if !lowercase_name(name) {
            at.refuse(
                codes.name,
                &field,
                "an argument name is lowercase letters, digits and _, at most 32 characters",
            );
        }
        at.expect(
            &field,
            expression,
            &accepts,
            codes.ty,
            "an argument is one value (text, number, truth value), never a date, object or list",
        );
    }
}

/// The fields a step's `result` declares: named, and nested at most three containers.
fn result_fields(
    at: &mut At<'_>,
    under: &str,
    fields: &BTreeMap<String, ResultSchema>,
    invalid: &'static str,
) {
    const INVALID: &str = "a result field is lowercase letters, digits and _, at most 32 characters, with a primitive, array or object schema whose required names are declared properties";
    for (name, declared) in fields {
        let field = pointer(under, name);
        match schema::from_schema(declared) {
            Ok(ty) if lowercase_name(name) => {
                if result_containers(&ty) > MAX_RESULT_CONTAINERS {
                    let message = format!(
                        "a result field nests at most {MAX_RESULT_CONTAINERS} containers (arrays or objects)"
                    );
                    at.refuse("result_container_depth", &field, &message);
                }
            }
            _ => at.refuse(invalid, &field, INVALID),
        }
    }
}

/// A program the worker runs (never parsed here), the values it reads, the fields it declares and
/// limits within the worker's bounds.
pub(super) fn transform(at: &mut At<'_>, transform: &Transform) {
    if transform.program.trim().is_empty() || transform.program.len() > MAX_PROGRAM_BYTES {
        let message = format!(
            "a transform program says something, in at most {MAX_PROGRAM_BYTES} bytes; its syntax is checked by the worker at execution, not here"
        );
        at.refuse("transform_program_bounds", "/transform/program", &message);
    }
    // Any N0 value serializes to the worker's `source`: scalar, list, object, date, optional.
    arguments(
        at,
        "transform",
        &transform.arguments,
        |_| true,
        ArgumentCodes {
            too_many: "transform_arguments_too_many",
            name: "invalid_transform_argument_name",
            ty: "transform_argument_type",
        },
    );
    result_fields(
        at,
        "/transform/result",
        &transform.result,
        "invalid_transform_result",
    );
    let limits = &transform.limits;
    for (name, limit, max) in [
        ("cpu_ms", limits.cpu_ms, MAX_TRANSFORM_CPU_MS),
        (
            "memory_bytes",
            limits.memory_bytes,
            MAX_TRANSFORM_MEMORY_BYTES,
        ),
        (
            "output_bytes",
            limits.output_bytes,
            MAX_TRANSFORM_OUTPUT_BYTES,
        ),
    ] {
        if limit.is_some_and(|limit| limit.get() > max) {
            at.refuse(
                "transform_limit_bounds",
                &format!("/transform/limits/{name}"),
                &format!("a {name} limit is 1 to {max}"),
            );
        }
    }
}

/// A tool the persona may call now, scalar arguments its input schema takes, and either declared
/// fields or a bounded text.
pub(super) fn tool(at: &mut At<'_>, tool: &ToolStep, tools: &[Tool<'_>]) {
    let native = tool.server == NATIVE_SERVER;
    if native && !STEP_NATIVE_TOOLS.contains(&tool.name.as_str()) {
        let message = format!(
            "a tool step cannot call {:?}: only the read-only native tools {} are allowed",
            tool.name,
            STEP_NATIVE_TOOLS.join(", ")
        );
        at.refuse("native_tool_not_read_only", "/tool/native", &message);
        return;
    }
    let known = tools
        .iter()
        .find(|t| t.server == tool.server && t.name == tool.name);
    let input = known.and_then(|t| t.input_schema);
    let app = tool.server.starts_with(WORKFLOW_SERVER);
    if app {
        app_call(at, tool, input, known.is_some());
    } else {
        if tool.access.is_some() {
            at.refuse(
                "tool_access",
                "/tool/access",
                "access is only said of an app's tool",
            );
        }
        if tool.takes.is_some() {
            at.refuse(
                "tool_takes",
                "/tool/takes",
                "takes is only said of an app's tool",
            );
        }
    }
    if app && matches!(tool.answer, Answer::Text(_)) {
        at.refuse(
            "tool_access",
            "/tool/text",
            "an app's tool answers with fields: declare result",
        );
        return;
    }
    if known.is_none() {
        let message = if app {
            "no app in service opens this tool to workflows: write `workflow = \"read\"` or `\"write\"` under it in app.toml, propose the app, wait for the owner to accept its proposal, then propose this workflow"
        } else if native {
            "the workflow's persona does not hold this native tool now"
        } else {
            "the workflow's persona has no such tool now: name its exact server id and the tool's own name on that server"
        };
        at.refuse("unavailable_tool", "/tool", message);
    }
    tool_arguments(at, &tool.arguments, input);
    match &tool.answer {
        Answer::Text(text) => tool_text(at, text),
        Answer::Fields(fields) => {
            result_fields(at, "/tool/result", fields, "invalid_tool_result");
        }
    }
}

/// An app's tool says what the app's manifest says of it: whether it writes, and what each value
/// given means. The owner approves these meanings.
fn app_call(at: &mut At<'_>, tool: &ToolStep, manifest: Option<&Value>, known: bool) {
    let opened = manifest.and_then(|manifest| manifest.get("workflow")?.as_str());
    if known && tool.access.as_deref() != opened {
        let message = format!(
            "say \"access\": {:?}, what the app's manifest says of this tool: the owner reads it on the proposal",
            opened.unwrap_or("read")
        );
        at.refuse("tool_access", "/tool/access", &message);
    }
    if let Some(takes) = manifest.and_then(|manifest| manifest.get("takes")?.as_object()) {
        let expected: Map<String, Value> = tool
            .arguments
            .keys()
            .filter_map(|name| Some((name.clone(), takes.get(name)?.clone())))
            .collect();
        if tool.takes.clone().unwrap_or_default() != expected {
            let message = format!(
                "say \"takes\": {}, the type of each input the step gives, as the app's manifest says it: the owner approves these meanings",
                Value::Object(expected)
            );
            at.refuse("tool_takes", "/tool/takes", &message);
        }
    }
}

/// Each argument is one value, compatible with the tool's input schema when it has one.
fn tool_arguments(at: &mut At<'_>, given: &Expressions, input: Option<&Value>) {
    let properties = input.and_then(|schema| schema.get("properties")?.as_object());
    let closed =
        input.and_then(|schema| schema.get("additionalProperties")) == Some(&Value::Bool(false));
    for (name, expression) in given {
        let field = pointer("/tool/arguments", name);
        let Some(actual) = at.expect(
            &field,
            expression,
            scalar,
            "tool_argument_type",
            "a tool argument is one value (text, number, truth value), never a date, object or list",
        ) else {
            continue;
        };
        match properties.and_then(|p| p.get(name)) {
            None if closed => at.refuse(
                "unknown_tool_argument",
                &field,
                "the tool's input schema has no such argument",
            ),
            None => {}
            Some(expected) => {
                // Only a primitive property is compared; anything richer is left to the server.
                if let Ok(expected) = schema::from_schema(expected)
                    && scalar(&expected)
                    && !fits(&actual, &expected)
                    && !matches!(&expected, schema::Type::Optional(inner) if **inner == actual)
                {
                    at.refuse(
                        "tool_argument_type",
                        &field,
                        "the argument's type does not match the tool's input schema",
                    );
                }
            }
        }
    }
    let required = input.and_then(|schema| schema.get("required")?.as_array());
    for name in required.into_iter().flatten().filter_map(Value::as_str) {
        if !given.contains_key(name) {
            at.refuse(
                "missing_tool_argument",
                "/tool/arguments",
                &format!("the tool requires the argument {name:?}"),
            );
        }
    }
}

/// A size within the engine's bound and an explicit choice for a longer text, never a default the
/// owner did not read.
fn tool_text(at: &mut At<'_>, text: &TextAnswer) {
    if !(1..=MAX_TOOL_TEXT_BYTES).contains(&text.max_bytes) {
        let message = format!("a tool's text keeps 1 to {MAX_TOOL_TEXT_BYTES} bytes");
        at.refuse("tool_text_bounds", "/tool/text/max_bytes", &message);
    }
    if !matches!(text.too_long.as_str(), "refuse" | "truncate") {
        at.refuse(
            "tool_text_too_long",
            "/tool/text/too_long",
            "say what happens to a longer text: \"refuse\" fails the step, \"truncate\" keeps its beginning",
        );
    }
}

/// A bounded goal that says something, a few named values, limits within the engine's bounds, the
/// exact tools it grants and the result its answer must match, if it declares one.
pub(super) fn agent(
    at: &mut At<'_>,
    agent: &Agent,
    tools: &[Tool<'_>],
    callees: &BTreeMap<&str, Workflow>,
    persona: &str,
) {
    if agent.goal.trim().is_empty() || agent.goal.chars().count() > MAX_AGENT_GOAL {
        let message = format!("a goal says something, in at most {MAX_AGENT_GOAL} characters");
        at.refuse("agent_goal_bounds", "/agent/goal", &message);
    }
    arguments(
        at,
        "agent",
        &agent.arguments,
        scalar,
        ArgumentCodes {
            too_many: "agent_arguments_too_many",
            name: "invalid_agent_argument_name",
            ty: "agent_argument_type",
        },
    );
    if !(1..=MAX_AGENT_OUTPUT_TOKENS).contains(&agent.max_output_tokens) {
        let message = format!("an output limit is 1 to {MAX_AGENT_OUTPUT_TOKENS} tokens");
        at.refuse("agent_limit_bounds", "/agent/max_output_tokens", &message);
    }
    if !(1..=MAX_AGENT_TIMEOUT_S).contains(&agent.timeout_s) {
        let message = format!("a timeout is 1 to {MAX_AGENT_TIMEOUT_S} seconds");
        at.refuse("agent_limit_bounds", "/agent/timeout_s", &message);
    }
    agent_tools(at, &agent.tools, tools, callees, persona);
    if let Some(result) = &agent.result {
        callable::object_schema(
            result,
            &format!("{}/agent/result", at.path),
            Some(at.id),
            &callable::ObjectSchemaCodes {
                what: "an agent result",
                containers: "agent_result_containers",
                not_object: "agent_result_not_object",
                invalid: "invalid_agent_result",
            },
            at.errors,
        );
    }
}

/// Each tool an `agent` step lists is a native tool of the fixed list, one MCP tool its persona
/// holds, or a callable workflow that allows this workflow's persona. The approved version is the
/// grant, so an entry the host could not honour at each call is refused when it is proposed, never
/// left to fail mid-run.
fn agent_tools(
    at: &mut At<'_>,
    listed: &[String],
    tools: &[Tool<'_>],
    callees: &BTreeMap<&str, Workflow>,
    persona: &str,
) {
    if listed.len() > MAX_AGENT_TOOLS {
        let message = format!("an agent step lists at most {MAX_AGENT_TOOLS} tools");
        at.refuse("agent_tools_too_many", "/agent/tools", &message);
    }
    let mut met = HashSet::new();
    for (index, name) in listed.iter().enumerate() {
        let field = format!("/agent/tools/{index}");
        if !met.insert(name) {
            let message = format!("the tool {name:?} is listed twice");
            at.refuse("duplicate_agent_tool", &field, &message);
        } else if let Some(target) = name.strip_prefix(AGENT_MCP_TOOL_PREFIX) {
            let held = target.split_once('/').is_some_and(|(server, tool)| {
                tools
                    .iter()
                    .any(|known| known.server == server && known.name == tool)
            });
            if !held {
                let message = format!(
                    "the workflow's persona has no tool {name:?} now: write it \"mcp:<server>/<tool>\" with the exact names mcp_servers lists, and if the persona is not granted it, propose that grant with persona_propose, wait until the owner has accepted it, then propose again"
                );
                at.refuse("unavailable_tool", &field, &message);
            }
        } else if let Some(target) = name.strip_prefix(AGENT_WORKFLOW_TOOL_PREFIX) {
            workflow_tool(at, &field, target, callees, persona);
        } else if !AGENT_NATIVE_TOOLS.contains(&name.as_str()) {
            let message = format!(
                "no tool {name:?}; expected one of {} or \"{AGENT_WORKFLOW_TOOL_PREFIX}<callable workflow id>\"",
                AGENT_NATIVE_TOOLS.join(", ")
            );
            at.refuse("unknown_agent_tool", &field, &message);
        }
    }
}

fn workflow_tool(
    at: &mut At<'_>,
    field: &str,
    target: &str,
    callees: &BTreeMap<&str, Workflow>,
    persona: &str,
) {
    if !workflow_id(target) {
        at.refuse(
            "invalid_agent_tool_workflow",
            field,
            "a workflow tool names a literal workflow id: \"workflow:<id>\"",
        );
        return;
    }
    let Some(callee) = callees.get(target) else {
        let message = format!("no approved workflow {target:?} to list as a tool");
        at.refuse("unknown_agent_tool_workflow", field, &message);
        return;
    };
    let allowed = callee
        .callable
        .as_ref()
        .is_some_and(|callable| callable.allow.iter().any(|allowed| allowed == persona));
    if !allowed {
        let message = format!(
            "workflow {target:?} is not callable by persona {persona:?}: its callable contract must allow it"
        );
        at.refuse("agent_tool_workflow_not_callable", field, &message);
    }
}

pub(super) fn decide(at: &mut At<'_>, decide: &Decide, models: &[&str]) {
    arguments(
        at,
        "decide",
        &decide.arguments,
        scalar,
        ArgumentCodes {
            too_many: "decide_arguments_too_many",
            name: "invalid_decide_argument_name",
            ty: "decide_argument_type",
        },
    );
    if decide.question.trim().is_empty() || decide.question.chars().count() > 500 {
        at.refuse(
            "decide_question_bounds",
            "/decide/question",
            "question must contain 1 to 500 characters",
        );
    }
    if !(2..=5).contains(&decide.answers.len()) || !decide.answers.contains_key("unsure") {
        at.refuse(
            "decide_answer_count",
            "/decide/answers",
            "declare one to four answers and unsure",
        );
    }
    if !models.contains(&decide.model.as_str()) {
        at.refuse(
            "unavailable_model",
            "/model",
            "decision model is not available",
        );
    }
}

/// An `ask` step shows a context and offers options, each with its arm, or a list to choose from,
/// with the one arm `chosen`. Gives the type of the item chosen from a list.
pub(super) fn ask(at: &mut At<'_>, ask: &Ask) -> Option<schema::Type> {
    // Any serializable value is shown to the owner.
    at.value("/ask/context", &ask.context);
    if ask.options.is_some() == ask.choose.is_some() {
        at.refuse(
            "ask_options_or_choose",
            "/ask",
            "give either options or choose",
        );
    }
    let item = ask
        .choose
        .as_ref()
        .and_then(|choose| choose_item(at, choose));
    let offered: Vec<&str> = match (&ask.choose, &ask.options) {
        (Some(_), _) => vec!["chosen"],
        (None, options) => options.iter().flatten().map(String::as_str).collect(),
    };
    if let Some(options) = &ask.options {
        let distinct: HashSet<_> = options.iter().collect();
        if !(1..=MAX_ASK_OPTIONS).contains(&options.len()) || distinct.len() != options.len() {
            let message = format!("offer 1 to {MAX_ASK_OPTIONS} distinct options");
            at.refuse("ask_option_count", "/ask/options", &message);
        }
    }
    for &option in &offered {
        if option.trim().is_empty() || option.chars().count() > MAX_ASK_OPTION {
            let message = format!("an option has 1 to {MAX_ASK_OPTION} non-blank characters");
            at.refuse("invalid_ask_option", "/ask/options", &message);
        }
        if !ask.on_answer.contains_key(option) {
            at.refuse(
                "missing_answer",
                "/ask/on_answer",
                "option has no answer branch",
            );
        }
    }
    // A branch for an option the question never offers could never run, so it is a typo.
    for name in ask.on_answer.keys() {
        if !offered.contains(&name.as_str()) {
            at.refuse(
                "unknown_answer_branch",
                "/ask/on_answer",
                "an answer branch names no option",
            );
        }
    }
    item
}

/// The type of one item of the list `choose` offers, once the list is one of objects and each
/// field it names can be shown.
fn choose_item(at: &mut At<'_>, choose: &Choose) -> Option<schema::Type> {
    let list = at.value("/ask/choose/from", &choose.from)?;
    let fields = match list {
        schema::Type::List(item) => match *item {
            schema::Type::Object(fields) => Some(fields),
            _ => None,
        },
        _ => None,
    };
    let Some(fields) = fields else {
        at.refuse(
            "choose_from_type",
            "/ask/choose/from",
            "choose from must be a non-optional list of objects",
        );
        return None;
    };
    for (role, field) in choose.shown() {
        let ty = match fields.get(field) {
            Some(schema::Type::Optional(inner)) => Some(&**inner),
            other => other,
        };
        let shown = match ty {
            Some(schema::Type::Int | schema::Type::Number) => role == "value",
            Some(ty) => textual(ty),
            None => false,
        };
        if !shown {
            at.refuse(
                "choose_field",
                &format!("/ask/choose/{role}"),
                "name a text field of the items (value may also be a number)",
            );
        }
    }
    Some(schema::Type::Object(fields))
}
