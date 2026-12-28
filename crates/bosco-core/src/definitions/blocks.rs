//! A workflow's nested blocks as the engine walks them: the arms of a step, every step at any
//! depth, where a step sits in execution order, and the typed result later steps read under a
//! step's id.
//!
//! A workflow is a sequence of steps; an `if` step holds two blocks, `then` and `else`. Step ids
//! are unique across the whole definition (the validator refuses duplicates), so a run's position
//! is one step id: what runs after it is computed from the tree, never stored.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use super::workflow::{Step, StepKind};
use crate::canonical::pointer;
use crate::n0::{check, schema, syntax::KEYWORDS};

/// The branch an `if` step takes for its condition's value.
pub fn branch(condition: bool) -> &'static str {
    if condition { "then" } else { "else" }
}

/// The blocks `step` contains, each with its name; empty for a step without arms. An `ask` step's
/// arms are its `on_answer` branches (one per option) followed by `on_refused`: each is a block
/// the engine walks like an `if`/`decide` arm, so scope and output coverage treat a refusal as one
/// more route.
pub(crate) fn arms(step: &Value) -> Vec<(&str, &Value)> {
    if step.get("if").is_some() {
        vec![("then", &step["then"]), ("else", &step["else"])]
    } else if step.get("loop").is_some() {
        vec![("do", &step["loop"]["do"])]
    } else if let Some(answers) = step.pointer("/decide/answers").and_then(Value::as_object) {
        answers
            .iter()
            .map(|(name, branch)| (name.as_str(), branch))
            .collect()
    } else if let Some(answers) = step.pointer("/ask/on_answer").and_then(Value::as_object) {
        let mut arms: Vec<(&str, &Value)> = answers
            .iter()
            .map(|(name, branch)| (name.as_str(), branch))
            .collect();
        if let Some(refused) = step.pointer("/ask/on_refused") {
            arms.push(("on_refused", refused));
        }
        arms
    } else if step.get("find_tasks").is_some() {
        ["none", "one", "several"]
            .iter()
            .map(|name| (*name, &step["find_tasks"][*name]))
            .collect()
    } else {
        vec![]
    }
}

/// Every step of `block` at any depth, each before the steps it contains.
pub fn all(block: &Value) -> Vec<&Value> {
    let mut found = Vec::new();
    for step in block.as_array().into_iter().flatten() {
        found.push(step);
        for (_, arm) in arms(step) {
            found.extend(all(arm));
        }
    }
    found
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
}

/// Every step of `block` at any depth with its JSON Pointer, `block` being written at `path`.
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
pub fn result_type(step: &Value, outputs: &Map<String, Value>) -> Option<schema::Type> {
    if !readable(step.get("id")?.as_str()?) {
        return None;
    }
    let fields = if step.pointer("/task/update").is_some() {
        BTreeMap::from([
            ("task_id".to_owned(), schema::Type::Str),
            ("state".to_owned(), schema::Type::Str),
        ])
    } else if step.pointer("/task/find").is_some()
        || step.pointer("/task/create").is_some()
        || step.get("find_tasks").is_some()
    {
        BTreeMap::from([
            ("task_id".to_owned(), schema::Type::Str),
            ("revision".to_owned(), schema::Type::Int),
        ])
    } else if step.get("task").is_some() {
        BTreeMap::from([("task_id".to_owned(), schema::Type::Str)])
    } else if step.get("if").is_some() {
        BTreeMap::from([("condition".to_owned(), schema::Type::Bool)])
    } else if let Some(agent) = step.get("agent") {
        match agent.get("result") {
            Some(result) => {
                BTreeMap::from([("result".to_owned(), schema::from_schema(result).ok()?)])
            }
            None => BTreeMap::from([("answer".to_owned(), schema::Type::Str)]),
        }
    } else if step.get("decide").is_some() {
        BTreeMap::from([("decision".to_owned(), schema::Type::Str)])
    } else if step.get("ask").is_some() {
        // An `ask` step exposes no readable result: the branch it takes is the outcome. Its
        // answer is stored as its node result so the run history shows which option the owner
        // picked, but no expression reads it under the step's id.
        return None;
    } else if step.pointer("/tool/text").is_some() {
        BTreeMap::from([
            ("text".to_owned(), schema::Type::Str),
            ("truncated".to_owned(), schema::Type::Bool),
        ])
    } else if let Some(result) = step.pointer("/tool/result") {
        result
            .as_object()?
            .iter()
            .map(|(name, field)| Some((name.clone(), schema::from_schema(field).ok()?)))
            .collect::<Option<BTreeMap<_, _>>>()?
    } else if let Some(result) = step.pointer("/transform/result") {
        result
            .as_object()?
            .iter()
            .map(|(name, field)| Some((name.clone(), schema::from_schema(field).ok()?)))
            .collect::<Option<BTreeMap<_, _>>>()?
    } else if let Some(seen) = step.get("seen") {
        let field = match seen["mode"].as_str() {
            Some("check") => "seen",
            Some("add") => "added",
            _ => return None,
        };
        BTreeMap::from([(field.to_owned(), schema::Type::Bool)])
    } else {
        step.get("output")?
            .as_object()?
            .keys()
            .map(|name| Some((name.clone(), schema::from_schema(outputs.get(name)?).ok()?)))
            .collect::<Option<BTreeMap<_, _>>>()?
    };
    Some(schema::Type::Object(fields))
}

/// The id of `block`'s first step, if it has one.
pub fn first(block: &Value) -> Option<&str> {
    block.as_array()?.first()?.get("id")?.as_str()
}

/// A step found by id, and the id of the step that runs once it and everything it contains are
/// done: its next sibling, or, at the end of an arm, the step after the enclosing step. `None`
/// means the run ends there.
#[derive(Debug)]
pub struct Located<'a> {
    pub step: &'a Value,
    pub then: Option<&'a str>,
}

/// The step `id` in `block` at any depth.
pub fn locate<'a>(block: &'a Value, id: &str) -> Option<Located<'a>> {
    locate_in(block, id, None)
}

fn locate_in<'a>(block: &'a Value, id: &str, after: Option<&'a str>) -> Option<Located<'a>> {
    let steps = block.as_array()?;
    for (index, step) in steps.iter().enumerate() {
        let then = match steps.get(index + 1) {
            Some(next) => next.get("id").and_then(Value::as_str),
            None => after,
        };
        if step.get("id").and_then(Value::as_str) == Some(id) {
            return Some(Located { step, then });
        }
        for (_, arm) in arms(step) {
            let after_arm = if step.get("loop").is_some() {
                step.get("id").and_then(Value::as_str)
            } else {
                then
            };
            if let Some(found) = locate_in(arm, id, after_arm) {
                return Some(found);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::n0::schema;

    use serde_json::json;

    #[test]
    fn a_step_is_followed_by_its_sibling_or_the_step_after_its_enclosing_branch() {
        let steps = json!([
            {"id": "a", "if": "True",
             "then": [{"id": "b", "output": {}}, {"id": "c", "if": "False",
                       "then": [{"id": "d", "output": {}}], "else": []}],
             "else": [{"id": "e", "output": {}}]},
            {"id": "f", "output": {}}
        ]);
        let next = |id: &str| locate(&steps, id).map(|l| l.then);
        assert_eq!(next("a"), Some(Some("f")));
        assert_eq!(next("b"), Some(Some("c")));
        assert_eq!(next("c"), Some(Some("f")));
        assert_eq!(next("d"), Some(Some("f")));
        assert_eq!(next("e"), Some(Some("f")));
        assert_eq!(next("f"), Some(None));
        assert_eq!(next("missing"), None);
        let ids: Vec<_> = all(&steps).iter().map(|s| s["id"].clone()).collect();
        assert_eq!(ids, ["a", "b", "c", "d", "e", "f"]);
        assert_eq!(first(&steps[0]["then"]), Some("b"));
        assert_eq!(first(&steps[0]["then"][1]["else"]), None);
        assert_eq!((branch(true), branch(false)), ("then", "else"));
    }

    #[test]
    fn task_find_and_create_expose_their_revision_as_an_integer() {
        for step in [
            json!({"id": "found", "task": {"find": {"category": "'c'"}}}),
            json!({"id": "created", "task": {"create": {}}}),
        ] {
            let schema::Type::Object(fields) =
                result_type(&step, &serde_json::Map::new()).expect("task result is an object")
            else {
                panic!("task result is typed as an object");
            };
            assert_eq!(fields["task_id"], schema::Type::Str);
            assert_eq!(fields["revision"], schema::Type::Int);
        }
    }

    #[test]
    fn a_find_tasks_step_arms_are_none_one_several_and_rejoin_the_next_step() {
        let steps = json!([
            {"id": "match", "find_tasks": {
                "category": "'c'",
                "none": [{"id": "n", "output": {}}],
                "one": [{"id": "o1", "output": {}}, {"id": "o2", "output": {}}],
                "several": [{"id": "s", "output": {}}]
            }},
            {"id": "after", "output": {}}
        ]);
        let arms: Vec<_> = arms(&steps[0]).iter().map(|(name, _)| *name).collect();
        assert_eq!(arms, ["none", "one", "several"]);
        let ids: Vec<_> = all(&steps).iter().map(|step| step["id"].clone()).collect();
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
    fn a_find_tasks_step_result_exposes_its_task_id_and_revision() {
        let step = json!({"id": "match", "find_tasks": {
        "category": "'c'", "none": [], "one": [], "several": []}});
        let schema::Type::Object(fields) =
            result_type(&step, &serde_json::Map::new()).expect("find_tasks result is an object")
        else {
            panic!("find_tasks result is typed as an object");
        };
        assert_eq!(fields["task_id"], schema::Type::Str);
        assert_eq!(fields["revision"], schema::Type::Int);
    }

    #[test]
    fn a_seen_steps_result_exposes_only_the_boolean_its_mode_names() {
        let check =
            json!({"id": "known", "seen": {"set": "offers", "key": "'u'", "mode": "check"}});
        let schema::Type::Object(fields) =
            result_type(&check, &serde_json::Map::new()).expect("a check result is an object")
        else {
            panic!("a seen result is typed as an object");
        };
        assert_eq!(fields.len(), 1);
        assert_eq!(fields["seen"], schema::Type::Bool);
        let add = json!({"id": "known", "seen": {"set": "offers", "key": "'u'", "mode": "add"}});
        let schema::Type::Object(fields) =
            result_type(&add, &serde_json::Map::new()).expect("an add result is an object")
        else {
            panic!("a seen result is typed as an object");
        };
        assert_eq!(fields.len(), 1);
        assert_eq!(fields["added"], schema::Type::Bool);
    }

    #[test]
    fn a_transform_steps_result_exposes_its_declared_fields_typed() {
        let step = json!({"id": "shape_invoice", "transform": {
        "result": {"total_cents": {"type": "integer"}, "label": {"type": "string"}}}});
        let schema::Type::Object(fields) =
            result_type(&step, &serde_json::Map::new()).expect("a transform result is an object")
        else {
            panic!("a transform result is typed as an object");
        };
        assert_eq!(fields["total_cents"], schema::Type::Int);
        assert_eq!(fields["label"], schema::Type::Str);
    }
}
