//! Which values of a workflow come from outside it, read from its definition alone.
//!
//! An outside value is what the triggering event, a tool or a called workflow handed over, and
//! whatever a step computed from one. Titles and data built on it are marked as outside text, so
//! nobody reads them as the owner's or the workflow's own words. The answer is the same for every
//! run of a version: a step is outside when one of its expressions can read an outside value,
//! whichever branch was taken. In doubt a value is outside.

use std::collections::BTreeSet;

use super::blocks;
use super::workflow::{Expressions, Step, StepKind, Task, Workflow};
use crate::n0::syntax;

/// The names an expression of `workflow` can read whose value comes from outside: `event`, and
/// the ids of steps and the loop variable that hold such a value.
pub fn outside_names(workflow: &Workflow) -> BTreeSet<String> {
    let mut outside = BTreeSet::from(["event".to_owned()]);
    let steps = blocks::all(&workflow.steps);
    // A step reads only what precedes it, so one pass is enough today; going on until nothing
    // changes keeps the answer right whatever order steps are walked in.
    loop {
        let before = outside.len();
        for step in &steps {
            if let StepKind::Loop(repeat) = &step.kind {
                if reads_outside(&repeat.over, &outside) {
                    outside.insert(repeat.binding.clone());
                }
            } else if result_is_outside(step, &outside) {
                outside.insert(step.id.clone());
            }
        }
        if outside.len() == before {
            return outside;
        }
    }
}

/// Whether what `step` leaves under its id comes from outside, given the names known to.
fn result_is_outside(step: &Step, outside: &BTreeSet<String>) -> bool {
    let reads = |expression: &str| reads_outside(expression, outside);
    let any = |named: &Expressions| named.values().any(|expression| reads(expression));
    match &step.kind {
        // The item the owner took is as much from outside as the list it was taken from.
        StepKind::Ask(ask) => ask
            .choose
            .as_ref()
            .is_some_and(|choose| reads(&choose.from)),
        // Whatever its tools read may be in its answer.
        StepKind::Agent(agent) => !agent.tools.is_empty() || any(&agent.arguments),
        StepKind::Decide(decide) => any(&decide.arguments),
        StepKind::Transform(transform) => any(&transform.arguments),
        StepKind::Output(writes) => any(writes),
        StepKind::If(branch) => reads(&branch.condition),
        StepKind::Seen(seen) => reads(&seen.key),
        // An update hands back the id and state it was given; a creation or a search hands back
        // the engine's own id and revision.
        StepKind::Task(Task::Update(update)) => reads(&update.task) || reads(&update.state),
        StepKind::Task(_) | StepKind::FindTasks(_) | StepKind::Loop(_) | StepKind::Schedule(_) => {
            false
        }
        // A tool and a called workflow are outside whatever they are given.
        StepKind::Tool(_) | StepKind::Call(_) => true,
    }
}

/// Whether `expression` reads one of the `outside` names anywhere in its tree. One that does not
/// parse does: its step is refused anyway, and the careful answer is outside.
pub fn reads_outside(expression: &str, outside: &BTreeSet<String>) -> bool {
    fn reads(expr: &syntax::Expr, outside: &BTreeSet<String>) -> bool {
        matches!(&expr.kind, syntax::Kind::Name(name) if outside.contains(name))
            || expr
                .children()
                .into_iter()
                .any(|child| reads(child, outside))
    }
    syntax::parse(expression, &syntax::Limits::default()).map_or(true, |ast| reads(&ast, outside))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    use serde_json::json;

    fn names(steps: Value) -> BTreeSet<String> {
        outside_names(&crate::definitions::workflow::tests::of(steps))
    }

    /// Whether the step `it` after `steps` is outside.
    fn outside(steps: Value) -> bool {
        names(steps).contains("it")
    }

    // Given steps of each kind fed by a literal, by `now`, or by a tool's answer
    // When the origin of their result is read
    // Then a tool, a called workflow and an agent holding tools are outside whatever they are
    //   given; a step computing from an outside value is outside, at any distance; one computing
    //   from a literal, and a task's own id, are not
    #[test]
    fn a_result_is_outside_when_anything_it_is_computed_from_is() {
        let page = json!({"id": "page", "tool": {"native": "read", "arguments": {},
            "text": {"max_bytes": 1, "too_long": "refuse"}}});
        let computing = |expression: &str| {
            [
                json!({"id": "it", "output": {"a": "'x'", "b": expression}}),
                json!({"id": "it", "transform": {"program": "", "arguments": {"a": expression}, "result": {"r": {"type": "string"}}}}),
                json!({"id": "it", "decide": {"question": "?", "arguments": {"a": expression}, "answers": {"unsure": []}}}),
                agent(json!({"a": expression}), json!([])),
                json!({"id": "it", "if": expression, "then": [{"id": "t", "output": {"a": "1"}}], "else": []}),
                json!({"id": "it", "seen": {"set": "s", "key": expression, "mode": "add"}}),
                json!({"id": "it", "task": {"update": expression, "state": "'done'", "revision": "1"}}),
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
            json!({"id": "it", "tool": {"server": "s", "name": "t", "arguments": {}, "result": {"r": {"type": "string"}}}}),
            json!({"id": "it", "call": {"workflow": "w", "arguments": {}}}),
            agent(json!({}), json!(["read"])),
        ] {
            assert!(outside(json!([step])), "{step}");
        }
        let create =
            json!({"assignee": "owner", "title": "page.text", "category": "c", "data": {}});
        for step in [
            json!({"id": "it", "task": {"create": create}}),
            json!({"id": "it", "task": {"find": {"category": "page.text"}}}),
            json!({"id": "it", "find_tasks": {"category": "page.text", "none": [], "one": [], "several": []}}),
        ] {
            assert!(!outside(json!([page, step])), "{step}");
        }
    }

    fn agent(arguments: Value, tools: Value) -> Value {
        json!({"id": "it", "agent": {"goal": "g", "arguments": arguments, "tools": tools,
            "max_turns": 1, "max_output_tokens": 1, "timeout_s": 1}})
    }

    // Given a chain of steps from a tool to an output, and loops over a tool's list and over a
    //   list made from a literal, whose bodies compute from their element
    // When the origin of the last step is read
    // Then it follows the chain, the element and the list of the body's results
    #[test]
    fn the_origin_follows_a_chain_and_a_loop() {
        let shape = |id: &str, from: &str| json!({"id": id, "transform": {"program": "", "arguments": {"a": from}, "result": {"r": {"type": "string"}}}});
        let search = json!({"id": "search", "tool": {"server": "s", "name": "t", "arguments": {}, "result": {"r": {"type": "string"}}}});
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
        let names = names(looped("search.offers"));
        for name in ["item", "cleaned", "deep"] {
            assert!(names.contains(name), "{name}");
        }
        assert!(!names.contains("check") && !names.contains("each"));
    }
}
