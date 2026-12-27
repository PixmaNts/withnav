//! Which values of a workflow come from outside it, read from its definition alone.
//!
//! An outside value is what the triggering event, a tool or a called workflow handed over, and
//! whatever a step computed from one. Titles and data built on it are marked as outside text, so
//! nobody reads them as the owner's or the workflow's own words. The answer is the same for every
//! run of a version: a step is outside when one of its expressions can read an outside value,
//! whichever branch was taken. In doubt a value is outside.

use std::collections::BTreeSet;

use serde_json::Value;

use super::blocks;
use crate::n0::syntax;

/// The names an expression of `definition` can read whose value comes from outside: `event`, and
/// the ids of steps and the loop variable that hold such a value.
pub fn outside_names(definition: &Value) -> BTreeSet<String> {
    let mut outside = BTreeSet::from(["event".to_owned()]);
    let steps = blocks::all(&definition["steps"]);
    // A step reads only what precedes it, so one pass is enough today; going on until nothing
    // changes keeps the answer right whatever order steps are walked in.
    loop {
        let before = outside.len();
        for step in &steps {
            if let Some(over) = step.pointer("/loop/over") {
                if reads_outside(over, &outside)
                    && let Some(element) = step.pointer("/loop/as").and_then(Value::as_str)
                {
                    outside.insert(element.to_owned());
                }
            } else if result_is_outside(step, &outside)
                && let Some(id) = step["id"].as_str()
            {
                outside.insert(id.to_owned());
            }
        }
        if outside.len() == before {
            return outside;
        }
    }
}

/// Whether what `step` leaves under its id comes from outside, given the names known to.
fn result_is_outside(step: &Value, outside: &BTreeSet<String>) -> bool {
    let any = |expressions: Option<&Value>| {
        expressions
            .and_then(Value::as_object)
            .is_some_and(|named| named.values().any(|value| reads_outside(value, outside)))
    };
    // The item the owner took is as much from outside as the list it was taken from.
    if let Some(from) = step.pointer("/ask/choose/from") {
        return reads_outside(from, outside);
    }
    if let Some(agent) = step.get("agent") {
        // Whatever its tools read may be in its answer.
        let reads = agent["tools"]
            .as_array()
            .is_none_or(|tools| !tools.is_empty());
        return reads || any(agent.get("arguments"));
    }
    if let Some(decide) = step.get("decide") {
        return any(decide.get("arguments"));
    }
    if let Some(transform) = step.get("transform") {
        return any(transform.get("arguments"));
    }
    if let Some(writes) = step.get("output") {
        return any(Some(writes));
    }
    if let Some(condition) = step.get("if") {
        return reads_outside(condition, outside);
    }
    if let Some(seen) = step.get("seen") {
        return reads_outside(&seen["key"], outside);
    }
    if let Some(task) = step.get("task") {
        // An update hands back the id and state it was given; a creation or a search hands back
        // the engine's own id and revision.
        return ["update", "state"]
            .iter()
            .filter(|_| task.get("update").is_some())
            .any(|field| reads_outside(&task[field], outside));
    }
    // A search for tasks gives the engine's own id; an answered question gives nothing to read.
    // A tool, a called workflow and a step this does not know are outside.
    step.get("find_tasks").is_none() && step.get("ask").is_none() && step.get("schedule").is_none()
}

/// Whether `expression` reads one of the `outside` names anywhere in its tree. One that is not
/// text or does not parse does: its step is refused anyway, and the careful answer is outside.
pub fn reads_outside(expression: &Value, outside: &BTreeSet<String>) -> bool {
    fn reads(expr: &syntax::Expr, outside: &BTreeSet<String>) -> bool {
        matches!(&expr.kind, syntax::Kind::Name(name) if outside.contains(name))
            || expr
                .children()
                .into_iter()
                .any(|child| reads(child, outside))
    }
    expression
        .as_str()
        .and_then(|text| syntax::parse(text, &syntax::Limits::default()).ok())
        .is_none_or(|ast| reads(&ast, outside))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    use serde_json::json;

    /// Whether the step `it` after `steps` is outside.
    fn outside(steps: Value) -> bool {
        outside_names(&json!({"steps": steps})).contains("it")
    }

    // Given steps of each kind fed by a literal, by `now`, or by a tool's answer
    // When the origin of their result is read
    // Then a tool, a called workflow and an agent holding tools are outside whatever they are
    //   given; a step computing from an outside value is outside, at any distance; one computing
    //   from a literal, and a task's own id, are not
    #[test]
    fn a_result_is_outside_when_anything_it_is_computed_from_is() {
        let page = json!({"id": "page", "tool": {"native": "read", "arguments": {}, "text": {}}});
        let computing = |expression: &str| {
            [
                json!({"id": "it", "output": {"a": "'x'", "b": expression}}),
                json!({"id": "it", "transform": {"program": "", "arguments": {"a": expression}}}),
                json!({"id": "it", "decide": {"question": "?", "arguments": {"a": expression}, "answers": {"unsure": []}}}),
                json!({"id": "it", "agent": {"goal": "g", "arguments": {"a": expression}, "tools": []}}),
                json!({"id": "it", "if": expression, "then": [], "else": []}),
                json!({"id": "it", "seen": {"set": "s", "key": expression, "mode": "add"}}),
                json!({"id": "it", "task": {"update": expression, "state": "'done'"}}),
            ]
        };
        for step in computing("page.text") {
            assert!(outside(json!([page, step])), "{step}");
        }
        for step in computing("len(str(event.payload))") {
            assert!(outside(json!([step])), "{step}");
        }
        for expression in ["'mot'", "dates.hour(now)"] {
            for step in computing(expression) {
                assert!(!outside(json!([page, step])), "{step}");
            }
        }
        for step in [
            json!({"id": "it", "tool": {"server": "s", "name": "t", "arguments": {}, "result": {}}}),
            json!({"id": "it", "call": {"workflow": "w", "arguments": {}}}),
            json!({"id": "it", "agent": {"goal": "g", "arguments": {}, "tools": ["read"]}}),
            json!({"id": "it", "invented": {}}),
        ] {
            assert!(outside(json!([step])), "{step}");
        }
        for step in [
            json!({"id": "it", "task": {"create": {"title": "page.text", "data": {}}}}),
            json!({"id": "it", "task": {"find": {"category": "page.text"}}}),
            json!({"id": "it", "find_tasks": {"category": "page.text", "none": [], "one": [], "several": []}}),
        ] {
            assert!(!outside(json!([page, step])), "{step}");
        }
    }

    // Given a chain of steps from a tool to an output, and loops over a tool's list and over a
    //   list made from a literal, whose bodies compute from their element
    // When the origin of the last step is read
    // Then it follows the chain, the element and the list of the body's results
    #[test]
    fn the_origin_follows_a_chain_and_a_loop() {
        let shape = |id: &str, from: &str| json!({"id": id, "transform": {"program": "", "arguments": {"a": from}}});
        let search = json!({"id": "search", "tool": {"server": "s", "name": "t", "arguments": {}, "result": {}}});
        assert!(outside(json!([
            search,
            shape("one", "search.offers"),
            shape("two", "one.kept"),
            shape("it", "two.kept")
        ])));
        let looped = |over: &str| {
            json!([search, shape("own", "'a b'"), {"id": "each", "loop": {"over": over, "max": 3, "as": "item", "do": [
            shape("cleaned", "item"),
            {"id": "check", "if": "True", "then": [shape("deep", "cleaned.a")], "else": []}
        ]}}, shape("it", "cleaned[0].a")])
        };
        assert!(outside(looped("search.offers")));
        assert!(!outside(looped("own.list")));
        let names = outside_names(&json!({"steps": looped("search.offers")}));
        for name in ["item", "cleaned", "deep"] {
            assert!(names.contains(name), "{name}");
        }
        assert!(!names.contains("check") && !names.contains("each"));
    }
}
