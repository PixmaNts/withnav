//! What starts a workflow: each subscription names an approved event kind and only the fields its
//! kind takes. The four kinds that bind a definition to a time, a task or a source are read back
//! here for the engine.

use serde::Deserialize;
use serde_json::Value;

use super::{Context, Diagnostic, diag};
use crate::definitions::workflow::Subscription;
use crate::time::cron::{CronError, Schedule};

/// One wake of the workflow at the instant `at`.
const CLOCK_ONCE: &str = "clock.once@1";
/// A wake at each occurrence of a five-field cron expression, in a named zone.
const CLOCK_CRON: &str = "clock.cron@1";
/// One wake when the owner finishes the task named, at the revision named, by marking it done.
const KANBAN_OWNER_DONE: &str = "kanban.owner_done@1";
/// A wake, possibly many times, each time the provisioned webhook source named signals an event.
const WEBHOOK_WAKE: &str = "webhook.wake@1";
/// The longest source id a `webhook.wake@1` subscription names.
const MAX_SOURCE_ID: usize = 64;

/// The definition's one subscription, when it has exactly one and it is of `kind`.
fn only(definition: &Value, kind: &str) -> Option<Subscription> {
    let [subscription] = definition["subscribe"].as_array()?.as_slice() else {
        return None;
    };
    Subscription::deserialize(subscription)
        .ok()
        .filter(|subscription| subscription.event == kind)
}

/// The instant of `definition`'s `clock.once@1` subscription, as written and in Unix
/// milliseconds rounded up ([`crate::input::instant_ms`], as its event is admitted), when it
/// has exactly that one subscription with a valid instant.
pub fn clock_instant(definition: &Value) -> Option<(String, i64)> {
    let at = only(definition, CLOCK_ONCE)?.at?;
    let ms = crate::input::instant_ms(&at)?;
    Some((at, ms))
}

/// The schedule of `definition`'s `clock.cron@1` subscription, when it has exactly that one
/// subscription and the expression, zone and catch-up policy are ones this build accepts.
pub fn cron_schedule(definition: &Value) -> Option<Schedule> {
    let subscription = only(definition, CLOCK_CRON)?;
    Schedule::parse(
        &subscription.expression?,
        &subscription.timezone?,
        subscription.catch_up.as_deref(),
    )
    .ok()
}

/// The task and the revision it has before the owner finishes it, of `definition`'s
/// `kanban.owner_done@1` subscription, when it has exactly that one subscription with both.
pub fn owner_done_binding(definition: &Value) -> Option<(String, u64)> {
    let subscription = only(definition, KANBAN_OWNER_DONE)?;
    Some((
        subscription.task_id.filter(|task| valid_task_id(task))?,
        subscription
            .revision
            .filter(|revision| i64::try_from(*revision).is_ok())?,
    ))
}

/// The source and credential generation of `definition`'s `webhook.wake@1` subscription, when it
/// has exactly that one subscription with both.
pub fn webhook_binding(definition: &Value) -> Option<(String, i64)> {
    let subscription = only(definition, WEBHOOK_WAKE)?;
    Some((
        subscription
            .source
            .filter(|source| valid_source_id(source))?,
        i64::from(subscription.generation?.get()),
    ))
}

/// A task id as the engine writes them: never empty, never a control character. No length cap
/// beyond the definition's own: a task a workflow step created is named after its run, workflow
/// and step (`run:event:<n>:<workflow>:<step>:<iteration>`), which have none either.
fn valid_task_id(task: &str) -> bool {
    !task.is_empty() && !task.chars().any(char::is_control)
}

fn valid_source_id(source: &str) -> bool {
    !source.is_empty()
        && source.len() <= MAX_SOURCE_ID
        && source
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

pub(super) fn validate(subscriptions: &[Subscription], context: &Context<'_>) -> Vec<Diagnostic> {
    let mut errors = Vec::new();
    for (i, subscription) in subscriptions.iter().enumerate() {
        let path = format!("/subscribe/{i}");
        let mut refuse = |code, field: &str, message: &str| {
            errors.push(diag(code, &format!("{path}{field}"), None, message));
        };
        // One subscription per kind: the engine keys subscriptions by (kind, version, workflow),
        // so a second entry would fail at activation instead of here.
        if subscriptions[..i]
            .iter()
            .any(|earlier| earlier.event == subscription.event)
        {
            let message = format!("event kind {:?} is already subscribed", subscription.event);
            refuse("duplicate_subscription", "/event", &message);
        } else if !context
            .approved_kinds
            .contains(&subscription.event.as_str())
        {
            let message = format!(
                "event kind {:?} is not an approved exact version",
                subscription.event
            );
            refuse("unapproved_subscription", "/event", &message);
        }
        foreign_fields(subscription, &mut refuse);
        own_fields(subscription, subscriptions.len() == 1, &mut refuse);
    }
    errors
}

/// Only the kind a field belongs to may write it.
fn foreign_fields(subscription: &Subscription, refuse: &mut impl FnMut(&'static str, &str, &str)) {
    let s = subscription;
    for (kind, code, message, fields) in [
        (
            CLOCK_ONCE,
            "unexpected_instant",
            "only a clock.once@1 subscription names an instant",
            &[("/at", s.at.is_some())][..],
        ),
        (
            CLOCK_CRON,
            "unexpected_schedule",
            "only a clock.cron@1 subscription names an expression, a time zone and a catch-up policy",
            &[
                ("/expression", s.expression.is_some()),
                ("/timezone", s.timezone.is_some()),
                ("/catch_up", s.catch_up.is_some()),
            ],
        ),
        (
            KANBAN_OWNER_DONE,
            "unexpected_task",
            "only a kanban.owner_done@1 subscription names a task and its revision",
            &[
                ("/task_id", s.task_id.is_some()),
                ("/revision", s.revision.is_some()),
            ],
        ),
        (
            WEBHOOK_WAKE,
            "unexpected_source",
            "only a webhook.wake@1 subscription names a source and its generation",
            &[
                ("/source", s.source.is_some()),
                ("/generation", s.generation.is_some()),
            ],
        ),
    ] {
        if s.event != kind {
            for (field, _) in fields.iter().filter(|(_, written)| *written) {
                refuse(code, field, message);
            }
        }
    }
}

/// What the kind of a binding subscription must name, and that it is the workflow's only one.
fn own_fields(
    subscription: &Subscription,
    alone: bool,
    refuse: &mut impl FnMut(&'static str, &str, &str),
) {
    let s = subscription;
    let (not_alone, woken_by) = match s.event.as_str() {
        CLOCK_ONCE => {
            match &s.at {
                None => refuse(
                    "missing_instant",
                    "",
                    "a clock.once@1 subscription names its instant in `at`",
                ),
                Some(at) if crate::input::instant_ms(at).is_none() => refuse(
                    "invalid_instant",
                    "/at",
                    "an instant in RFC 3339 with T, Z or an explicit offset and at most nanoseconds, such as 2026-12-15T08:00:00+01:00",
                ),
                Some(_) => {}
            }
            ("clock_not_alone", "the clock")
        }
        CLOCK_CRON => {
            schedule(s, refuse);
            ("clock_not_alone", "the clock")
        }
        KANBAN_OWNER_DONE => {
            owner_done(s, refuse);
            ("task_binding_not_alone", "the owner finishing a task")
        }
        WEBHOOK_WAKE => {
            webhook(s, refuse);
            ("source_binding_not_alone", "a webhook source")
        }
        _ => return,
    };
    if !alone {
        let message = format!("a workflow woken by {woken_by} has no other subscription");
        refuse(not_alone, "", &message);
    }
}

fn owner_done(subscription: &Subscription, refuse: &mut impl FnMut(&'static str, &str, &str)) {
    if !subscription.task_id.as_deref().is_some_and(valid_task_id) {
        refuse(
            "invalid_task_binding",
            "/task_id",
            "a kanban.owner_done@1 subscription names one task by its id, without control characters",
        );
    }
    if !subscription
        .revision
        .is_some_and(|r| i64::try_from(r).is_ok())
    {
        refuse(
            "invalid_task_binding",
            "/revision",
            "a kanban.owner_done@1 subscription names the revision the task has before it is finished",
        );
    }
}

fn webhook(subscription: &Subscription, refuse: &mut impl FnMut(&'static str, &str, &str)) {
    if !subscription.source.as_deref().is_some_and(valid_source_id) {
        let message = format!(
            "a webhook.wake@1 subscription names one provisioned source by its id, 1 to {MAX_SOURCE_ID} letters, digits, '-', '_' or '.'"
        );
        refuse("invalid_source_binding", "/source", &message);
    }
    if subscription.generation.is_none() {
        refuse(
            "invalid_source_binding",
            "/generation",
            "a webhook.wake@1 subscription names the source's credential generation, from 1",
        );
    }
}

fn schedule(subscription: &Subscription, refuse: &mut impl FnMut(&'static str, &str, &str)) {
    for (field, written) in [
        ("expression", &subscription.expression),
        ("timezone", &subscription.timezone),
    ] {
        if written.is_none() {
            let message = format!("a clock.cron@1 subscription names its `{field}` as text");
            refuse("missing_schedule", &format!("/{field}"), &message);
        }
    }
    if let (Some(expression), Some(timezone)) = (&subscription.expression, &subscription.timezone)
        && let Err(error) = Schedule::parse(expression, timezone, subscription.catch_up.as_deref())
    {
        let field = match error {
            CronError::Zone(_) => "/timezone",
            CronError::Policy(_) => "/catch_up",
            _ => "/expression",
        };
        refuse("invalid_schedule", field, &error.to_string());
    }
}
