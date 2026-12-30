//! A workflow's nested blocks: the arms of a step, every step at any depth, where a step sits in
//! execution order, and the typed result later steps read under a step's id.
//!
//! A workflow is a sequence of steps; some hold arms, one of which runs. Step ids are unique
//! across the whole definition (the validator refuses duplicates), so a run's position is one
//! step id: what runs after it is computed from the tree, never stored.

use std::collections::BTreeMap;

use super::validator::AGENT_WORKFLOW_TOOL_PREFIX;
use super::workflow::{Answer, OutputDecl, ResultSchema, SeenMode, Step, StepKind, Task};
use crate::canonical::pointer;
use crate::n0::{check, schema, syntax::KEYWORDS};

/// The branch an `if` step takes for its condition's value.
pub fn branch(condition: bool) -> &'static str {
    if condition { "then" } else { "else" }
}

/// One block a step contains.
pub struct Arm<'a> {
    pub name: &'a str,
    /// Where the block is written, as a JSON Pointer from its step.
    pub path: String,
    pub steps: &'a [Step],
}

impl Step {
    /// The blocks the step contains; empty for a step without arms. An `ask` step's arms are one
    /// per answer followed by `on_refused`, so a refusal is one more route.
    pub fn arms(&self) -> Vec<Arm<'_>> {
        let arm = |under: &str, name, steps| Arm {
            name,
            path: pointer(under, name),
            steps,
        };
        match &self.kind {
            StepKind::If(branch) => vec![
                arm("", "then", &branch.then),
                arm("", "else", &branch.otherwise),
            ],
            StepKind::Loop(repeat) => vec![arm("/loop", "do", &repeat.body)],
            StepKind::Decide(decide) => decide
                .answers
                .iter()
                .map(|(name, steps)| arm("/decide/answers", name, steps))
                .collect(),
            StepKind::Ask(ask) => ask
                .on_answer
                .iter()
                .map(|(name, steps)| arm("/ask/on_answer", name, steps))
                .chain([arm("/ask", "on_refused", &ask.on_refused)])
                .collect(),
            StepKind::FindTasks(find) => vec![
                arm("/find_tasks", "none", &find.none),
                arm("/find_tasks", "one", &find.one),
                arm("/find_tasks", "several", &find.several),
            ],
            StepKind::Tool(_)
            | StepKind::Agent(_)
            | StepKind::Transform(_)
            | StepKind::Task(_)
            | StepKind::Seen(_)
            | StepKind::Output(_)
            | StepKind::Call(_)
            | StepKind::Schedule(_) => Vec::new(),
        }
    }

    /// The workflows the step runs by id: the target of a `call` step, and each callable
    /// workflow an `agent` step lists as a tool.
    pub fn called_workflows(&self) -> Vec<&str> {
        match &self.kind {
            StepKind::Call(call) => vec![&call.workflow],
            StepKind::Agent(agent) => agent
                .tools
                .iter()
                .filter_map(|tool| tool.strip_prefix(AGENT_WORKFLOW_TOOL_PREFIX))
                .collect(),
            StepKind::If(_)
            | StepKind::Decide(_)
            | StepKind::Loop(_)
            | StepKind::Ask(_)
            | StepKind::Tool(_)
            | StepKind::Transform(_)
            | StepKind::Task(_)
            | StepKind::FindTasks(_)
            | StepKind::Seen(_)
            | StepKind::Output(_)
            | StepKind::Schedule(_) => Vec::new(),
        }
    }
}

/// Every step of `block` at any depth, each before the steps it contains.
pub fn all(block: &[Step]) -> Vec<&Step> {
    located(block, "")
        .into_iter()
        .map(|(_, step)| step)
        .collect()
}

/// [`all`], each step with its JSON Pointer, `block` being written at `path`.
pub(crate) fn located<'a>(block: &'a [Step], path: &str) -> Vec<(String, &'a Step)> {
    let mut found = Vec::new();
    for (index, step) in block.iter().enumerate() {
        let at = pointer(path, &index.to_string());
        found.push((at.clone(), step));
        for arm in step.arms() {
            found.extend(located(arm.steps, &format!("{at}{}", arm.path)));
        }
    }
    found
}

/// Whether a step's id can name its result in an expression: an identifier N0 gives no meaning
/// of its own. A step named like a keyword or a built-in (`now`, `len`, `dates`, ...) stays valid,
/// but its result is not readable, so the built-in keeps its meaning in every workflow.
/// `is_set` is an exception: call syntax is distinct from a result's field access.
pub fn readable(id: &str) -> bool {
    let mut bytes = id.bytes();
    bytes
        .next()
        .is_some_and(|b| b == b'_' || b.is_ascii_alphabetic())
        && bytes.all(|b| b == b'_' || b.is_ascii_alphanumeric())
        && !KEYWORDS.contains(&id)
        && (id == "is_set" || !check::RESERVED.contains(&id))
}

/// The type of `step`'s committed result as the steps after it read it under its id, or `None`
/// when it has none to read. Only fields the engine itself writes are exposed:
/// - a `task` step that creates or finds: `task_id`, the id of the task it created or named, and
///   `revision`, the revision the task is at when the step commits (0 for a just-created task);
/// - a `find_tasks` step: `task_id` and `revision` of the task its `one` route found. The result
///   exists only on that route, and the validator exposes it inside `one` only;
/// - a `task` step that updates: `task_id` and `state`, the id it moved and the state it asked
///   for, so a later step can name the same task again;
/// - an `if` step: `condition`, the value it took;
/// - an `output` step: each output it wrote, typed from the declared output schema;
/// - a `tool` step: each field its `result` declares, as the step stored it; when it declares
///   `text` instead, `text`, the tool's bounded text, and `truncated`, whether it was cut;
/// - a `transform` step: each field its `result` declares, as the worker returned it;
/// - a `seen` step: `seen` for mode `check`, `added` for mode `add`, a boolean each;
/// - an `agent` step: `answer`, the persona's finished text; when it declares a `result`, only
///   `result`, typed from that schema, because the final answer is then parsed into it.
///
/// An `ask` step exposes nothing: the branch it takes is the outcome. A `call` step's result is
/// typed from the called workflow, which this does not see.
pub fn result_type(step: &Step, outputs: &BTreeMap<String, OutputDecl>) -> Option<schema::Type> {
    use schema::Type::{Bool, Int, Str};
    if !readable(&step.id) {
        return None;
    }
    let fields = |fields: &[(&str, schema::Type)]| {
        Some(
            fields
                .iter()
                .map(|(name, ty)| ((*name).to_owned(), ty.clone()))
                .collect(),
        )
    };
    let declared = |result: &BTreeMap<String, ResultSchema>| {
        result
            .iter()
            .map(|(name, field)| Some((name.clone(), schema::from_schema(field).ok()?)))
            .collect::<Option<BTreeMap<_, _>>>()
    };
    let result = match &step.kind {
        StepKind::Task(Task::Update(_)) => fields(&[("task_id", Str), ("state", Str)]),
        StepKind::Task(_) | StepKind::FindTasks(_) => {
            fields(&[("task_id", Str), ("revision", Int)])
        }
        StepKind::If(_) => fields(&[("condition", Bool)]),
        StepKind::Agent(agent) => match &agent.result {
            Some(result) => fields(&[("result", schema::from_schema(result).ok()?)]),
            None => fields(&[("answer", Str)]),
        },
        StepKind::Decide(_) => fields(&[("decision", Str)]),
        StepKind::Tool(tool) => match &tool.answer {
            Answer::Text(_) => fields(&[("text", Str), ("truncated", Bool)]),
            Answer::Fields(result) => declared(result),
        },
        StepKind::Transform(transform) => declared(&transform.result),
        StepKind::Seen(seen) => match seen.mode {
            SeenMode::Check => fields(&[("seen", Bool)]),
            SeenMode::Add => fields(&[("added", Bool)]),
        },
        StepKind::Output(writes) => writes
            .keys()
            .map(|name| Some((name.clone(), outputs.get(name)?.kind.ty())))
            .collect(),
        StepKind::Ask(_) | StepKind::Loop(_) | StepKind::Call(_) | StepKind::Schedule(_) => None,
    }?;
    Some(schema::Type::Object(result))
}

/// The id of `block`'s first step, if it has one.
pub fn first(block: &[Step]) -> Option<&str> {
    Some(&block.first()?.id)
}

/// A step found by id, and the id of the step that runs once it and everything it contains are
/// done: its next sibling, or, at the end of an arm, the step after the enclosing step. `None`
/// means the run ends there.
#[derive(Debug)]
pub struct Located<'a> {
    pub step: &'a Step,
    pub then: Option<&'a str>,
}

/// The step `id` in `block` at any depth.
pub fn locate<'a>(block: &'a [Step], id: &str) -> Option<Located<'a>> {
    locate_in(block, id, None)
}

fn locate_in<'a>(block: &'a [Step], id: &str, after: Option<&'a str>) -> Option<Located<'a>> {
    for (index, step) in block.iter().enumerate() {
        let then = match block.get(index + 1) {
            Some(next) => Some(next.id.as_str()),
            None => after,
        };
        if step.id == id {
            return Some(Located { step, then });
        }
        for arm in step.arms() {
            let after_arm = match step.kind {
                StepKind::Loop(_) => Some(step.id.as_str()),
                _ => then,
            };
            if let Some(found) = locate_in(arm.steps, id, after_arm) {
                return Some(found);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::definitions::workflow::Block;
    use crate::n0::schema;

    use serde_json::{Value, json};

    fn block(steps: Value) -> Block {
        serde_json::from_value(steps).unwrap()
    }

    fn typed(step: Value) -> BTreeMap<String, schema::Type> {
        let step: Step = serde_json::from_value(step).unwrap();
        let schema::Type::Object(fields) =
            result_type(&step, &BTreeMap::new()).expect("a typed result")
        else {
            panic!("a result is typed as an object");
        };
        fields
    }

    #[test]
    fn a_step_is_followed_by_its_sibling_or_the_step_after_its_enclosing_branch() {
        let note = |id: &str| json!({"id": id, "output": {"x": "True"}});
        let steps = block(json!([
            {"id": "a", "if": "True",
             "then": [note("b"), {"id": "c", "if": "False", "then": [note("d")], "else": []}],
             "else": [note("e")]},
            note("f")
        ]));
        let next = |id: &str| locate(&steps, id).map(|l| l.then);
        assert_eq!(next("a"), Some(Some("f")));
        assert_eq!(next("b"), Some(Some("c")));
        assert_eq!(next("c"), Some(Some("f")));
        assert_eq!(next("d"), Some(Some("f")));
        assert_eq!(next("e"), Some(Some("f")));
        assert_eq!(next("f"), Some(None));
        assert_eq!(next("missing"), None);
        let ids: Vec<_> = all(&steps).iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["a", "b", "c", "d", "e", "f"]);
        assert_eq!(first(steps[0].arms()[0].steps), Some("b"));
        assert_eq!(first(&[]), None);
        assert_eq!((branch(true), branch(false)), ("then", "else"));
    }

    #[test]
    fn a_find_tasks_step_arms_are_none_one_several_and_rejoin_the_next_step() {
        let note = |id: &str| json!({"id": id, "output": {"x": "True"}});
        let steps = block(json!([
            {"id": "match", "find_tasks": {
                "category": "'c'",
                "none": [note("n")],
                "one": [note("o1"), note("o2")],
                "several": [note("s")]
            }},
            note("after")
        ]));
        let arms: Vec<_> = steps[0].arms().iter().map(|arm| arm.path.clone()).collect();
        assert_eq!(
            arms,
            ["/find_tasks/none", "/find_tasks/one", "/find_tasks/several"]
        );
        let ids: Vec<_> = all(&steps).iter().map(|step| step.id.as_str()).collect();
        assert_eq!(ids, ["match", "n", "o1", "o2", "s", "after"]);
        let next = |id: &str| locate(&steps, id).map(|located| located.then);
        assert_eq!(next("match"), Some(Some("after")));
        assert_eq!(next("n"), Some(Some("after")));
        assert_eq!(next("o1"), Some(Some("o2")));
        assert_eq!(next("o2"), Some(Some("after")));
        assert_eq!(next("s"), Some(Some("after")));
        assert_eq!(next("after"), Some(None));
    }

    #[test]
    fn a_task_step_exposes_the_task_and_its_revision_as_an_integer() {
        for step in [
            json!({"id": "found", "task": {"find": {"category": "'c'"}}}),
            json!({"id": "match", "find_tasks": {"category": "'c'", "none": [], "one": [], "several": []}}),
        ] {
            let fields = typed(step);
            assert_eq!(fields["task_id"], schema::Type::Str);
            assert_eq!(fields["revision"], schema::Type::Int);
        }
    }

    #[test]
    fn a_seen_steps_result_exposes_only_the_boolean_its_mode_names() {
        for (mode, name) in [("check", "seen"), ("add", "added")] {
            let fields = typed(
                json!({"id": "known", "seen": {"set": "offers", "key": "'u'", "mode": mode}}),
            );
            assert_eq!(fields.len(), 1);
            assert_eq!(fields[name], schema::Type::Bool);
        }
    }

    #[test]
    fn a_transform_steps_result_exposes_its_declared_fields_typed() {
        let fields = typed(json!({"id": "shape_invoice", "transform": {
            "program": "1", "arguments": {},
            "result": {"total_cents": {"type": "integer"}, "label": {"type": "string"}}}}));
        assert_eq!(fields["total_cents"], schema::Type::Int);
        assert_eq!(fields["label"], schema::Type::Str);
    }
}
