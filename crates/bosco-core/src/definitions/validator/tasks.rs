//! The checks of the steps that create, find and move tasks: every value is projected from what
//! the step can read, never a whole object.

use std::collections::BTreeSet;

use super::steps::lowercase_name;
use super::walk::{At, scalar, textual};
use crate::canonical::pointer;
use crate::definitions::workflow::{Create, Criteria, Expressions, Start, Update};
use crate::kanban;
use crate::n0::{schema, syntax};

/// The most fields a task step projects into its task's data.
const MAX_TASK_DATA_FIELDS: usize = 8;

pub(super) fn create(at: &mut At<'_>, create: &Create) {
    at.expect(
        "/task/create/title",
        &create.title,
        textual,
        "task_title_type",
        "a task title is text: the expression must give a str, never None",
    );
    if !kanban::fits(&create.category, kanban::MAX_CATEGORY) {
        let message = format!("a category has 1 to {} characters", kanban::MAX_CATEGORY);
        at.refuse("task_category_bounds", "/task/create/category", &message);
    }
    data(at, &create.data);
    if let Some(waiting) = &create.waiting_for {
        waiting_for(at, "/task/create/waiting_for", waiting);
    }
    if let Some(predecessors) = &create.after {
        after(at, predecessors);
    }
    // The automatic start is a literal request checked here, never computed from an event: a
    // definition can only ask the board to start a task assigned to a persona, whose own switch
    // still decides whether anything starts.
    let persona = create.assignee.strip_prefix("persona:");
    if create.start == Some(Start::Auto) && persona.is_none_or(str::is_empty) {
        at.refuse(
            "task_start_needs_persona",
            "/task/create/start",
            "an automatic start needs a persona assignee",
        );
    }
}

fn data(at: &mut At<'_>, data: &Expressions) {
    if data.len() > MAX_TASK_DATA_FIELDS {
        let message = format!("a task step projects at most {MAX_TASK_DATA_FIELDS} fields");
        at.refuse("task_data_too_large", "/task/create/data", &message);
    }
    for (name, expression) in data {
        let field = pointer("/task/create/data", name);
        if !lowercase_name(name) {
            at.refuse(
                "invalid_task_data_name",
                &field,
                "a field name is lowercase letters, digits and _, at most 32 characters",
            );
        }
        let message = match at.value(&field, expression) {
            None => continue,
            Some(value) if scalar(&value) => continue,
            Some(schema::Type::Date | schema::Type::DateTime) => {
                "a date has no stored form yet: store it as text with str(...)"
            }
            Some(_) => {
                "a task field holds one projected value (text, number, truth value), never a whole object or list"
            }
        };
        at.refuse("task_data_type", &field, message);
    }
}

/// The predecessors of a created task: distinct text expressions, each evaluated to a task id,
/// usually a quoted literal or an earlier step's `task_id`.
fn after(at: &mut At<'_>, predecessors: &[String]) {
    if !(1..=kanban::MAX_DEPENDENCIES).contains(&predecessors.len()) {
        let message = format!(
            "a task waits for 1 to {} predecessors",
            kanban::MAX_DEPENDENCIES
        );
        at.refuse("task_after_count", "/task/create/after", &message);
    }
    let mut met = BTreeSet::new();
    for (index, expression) in predecessors.iter().enumerate() {
        let field = format!("/task/create/after/{index}");
        if !met.insert(expression) {
            at.refuse(
                "task_after_duplicate",
                &field,
                "a predecessor is named once",
            );
        }
        at.expect(
            &field,
            expression,
            textual,
            "task_after_type",
            "a predecessor is text: the expression must give a str, never None",
        );
    }
}

/// A structured wait: its keys follow the wait name rule, `kind` is reserved for the owner's
/// manual wait, and each value is a text expression.
fn waiting_for(at: &mut At<'_>, under: &str, waiting: &Expressions) {
    if !(1..=kanban::MAX_WAITING_FOR_KEYS).contains(&waiting.len()) {
        let message = format!(
            "a structured wait names 1 to {} keys",
            kanban::MAX_WAITING_FOR_KEYS
        );
        at.refuse("task_waiting_for_count", under, &message);
    }
    for (name, expression) in waiting {
        let field = pointer(under, name);
        if name == "kind" {
            at.refuse(
                "reserved_task_waiting_for_name",
                &field,
                "kind is reserved for the owner's manual wait",
            );
        } else if !kanban::valid_waiting_for_key(name) {
            at.refuse(
                "invalid_task_waiting_for_name",
                &field,
                "a wait key is a lowercase letter followed by lowercase letters, digits or _",
            );
        }
        at.expect(
            &field,
            expression,
            textual,
            "task_waiting_for_type",
            "a wait value is text: the expression must give a str, never None",
        );
    }
}

/// The criteria of a lookup, shared by `task.find` and `find_tasks`: at least one, each a text
/// expression. A `waiting_for` lookup already selects waiting tasks, so `state` beside it may
/// only be the literal `'waiting'`.
pub(super) fn criteria(at: &mut At<'_>, under: &str, criteria: &Criteria) {
    if criteria.fields().next().is_none() && criteria.waiting_for.is_none() {
        at.refuse(
            "task_find_criteria",
            under,
            "a find step names at least one criterion: state, assignee, category or waiting_for",
        );
    }
    if let Some(waiting) = &criteria.waiting_for {
        waiting_for(at, &format!("{under}/waiting_for"), waiting);
        if criteria
            .state
            .as_deref()
            .is_some_and(|state| !is_waiting_literal(state))
        {
            at.refuse(
                "task_find_state_waiting",
                &format!("{under}/state"),
                "a find by waiting_for already selects waiting tasks: state may only be 'waiting'",
            );
        }
    }
    for (name, expression) in criteria.fields() {
        at.expect(
            &format!("{under}/{name}"),
            expression,
            textual,
            "task_find_type",
            "a find step matches on text: the expression must give a str, never None",
        );
    }
}

/// Whether `expression` is an N0 string literal whose value is `waiting`, in either quote style.
fn is_waiting_literal(expression: &str) -> bool {
    syntax::parse(expression, &syntax::Limits::default())
        .is_ok_and(|expr| matches!(expr.kind, syntax::Kind::Str(ref value) if value == "waiting"))
}

/// A move of an existing task: an expression that could give nothing fails here, because the
/// store is never asked to update a task it cannot name.
pub(super) fn update(at: &mut At<'_>, update: &Update) {
    let text = |ty: &schema::Type| textual(ty);
    let number = |ty: &schema::Type| *ty == schema::Type::Int;
    let fields: [(&str, Option<&String>, &dyn Fn(&schema::Type) -> bool, &str); 4] = [
        (
            "update",
            Some(&update.task),
            &text,
            "a task update names its task with text: the expression must give a str, never None",
        ),
        (
            "state",
            Some(&update.state),
            &text,
            "a task's target state is text: the expression must give a str, never None",
        ),
        (
            "revision",
            Some(&update.revision),
            &number,
            "the revision a definition quotes is a number: the expression must give an int, never None",
        ),
        (
            "result",
            update.result.as_ref(),
            &text,
            "a recorded result is text: the expression must give a str, never None",
        ),
    ];
    for (name, expression, accepts, message) in fields {
        if let Some(expression) = expression {
            at.expect(
                &format!("/task/{name}"),
                expression,
                accepts,
                "task_update_type",
                message,
            );
        }
    }
}
