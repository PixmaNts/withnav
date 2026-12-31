//! What the steps of a driven run read: its event, the committed results of earlier steps and the
//! values their expressions give.

use super::{RETIRED_HTTP_SOURCES, SOURCES};
use crate::store::drive::StepContext;
use bosco_core::definitions::blocks;
use bosco_core::definitions::workflow::{Expressions, Loop, StepKind, Workflow};
use bosco_core::n0::{eval, schema, syntax, value};
use bosco_core::time::instant;
use bosco_core::time::zone::Zone;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// What a step reads: `now` (the event time), `event`, typed from its approved kind, and the
/// committed results of the run's earlier steps by step id.
pub(super) struct Reading {
    pub(super) occurred: OffsetDateTime,
    /// The owner's zone, which the run's expressions read the time in.
    pub(super) zone: &'static dyn Zone,
    pub(super) triggering_time: i64,
    pub(super) event: Option<value::Value>,
    pub(super) results: BTreeMap<String, value::Value>,
    pub(super) loop_items: Option<Vec<value::Value>>,
    pub(super) loop_results: BTreeMap<String, BTreeMap<i64, value::Value>>,
}

impl Reading {
    pub(super) fn env(&self) -> eval::Env {
        let mut values = self.results.clone();
        if let Some(event) = &self.event {
            values.insert("event".to_owned(), event.clone());
        }
        eval::Env::new(values, self.occurred, self.zone)
    }

    /// Record `node`'s committed `result`, typed as the workflow declares its result; a step
    /// without a readable result, or a result that does not decode, is left out, so an expression
    /// reading it fails its step instead of reading something else.
    pub(super) fn record(
        &mut self,
        workflow: &Workflow,
        node: &str,
        iteration: i64,
        result: &Value,
    ) {
        let Some(located) = blocks::locate(&workflow.steps, node) else {
            return;
        };
        let value = match &located.step.kind {
            // A routed find's result is readable only on its `one` route; another outcome binds
            // nothing under the step's id, so a resumed run sees the same thing as a live one.
            StepKind::FindTasks(_)
                if result.get("outcome").and_then(Value::as_str) != Some("one") =>
            {
                self.results.remove(node);
                return;
            }
            StepKind::Loop(_) => {
                self.loop_items = result
                    .get("items")
                    .and_then(Value::as_array)
                    .and_then(|items| items.iter().map(json_value).collect());
                return;
            }
            StepKind::Call(_) => {
                if blocks::readable(node)
                    && let Some(value) = json_value(result)
                {
                    self.results.insert(node.to_owned(), value);
                }
                return;
            }
            // The item the owner chose is read like a loop's item: as the value it is. An id the
            // language gives a meaning of its own (`now`, `dates`) keeps it.
            StepKind::Ask(ask) if ask.choose.is_some() => {
                let item = result
                    .get("item")
                    .and_then(|item| json_value(&json!({"item": item})));
                match item.filter(|_| blocks::readable(node)) {
                    Some(value) => value,
                    None => return,
                }
            }
            _ => {
                let Some(ty) = blocks::result_type(located.step, &workflow.outputs) else {
                    return;
                };
                // The engine computed this result itself: a large finite float it wrote is read
                // back as that float, never refused like outside integer text.
                match value::Value::from_committed_json(result, &ty) {
                    Ok(value) => value,
                    Err(error) => {
                        tracing::warn!(
                            step = node,
                            error = %error.message,
                            "a committed step result does not decode; later reads of it fail their step"
                        );
                        return;
                    }
                }
            }
        };
        let in_loop = blocks::all(&workflow.steps).into_iter().any(|step| {
            matches!(&step.kind, StepKind::Loop(repeat)
                if blocks::all(&repeat.body).iter().any(|body| body.id == node))
        });
        if in_loop {
            self.loop_results
                .entry(node.to_owned())
                .or_default()
                .insert(iteration, value);
        } else {
            self.results.insert(node.to_owned(), value);
        }
    }

    pub(super) fn loop_scope(&mut self, repeat: &Loop, iteration: i64, active: bool) -> bool {
        for node in blocks::all(&repeat.body) {
            let rows = self.loop_results.get(&node.id);
            let value = if active {
                rows.and_then(|rows| rows.get(&iteration)).cloned()
            } else {
                Some(value::Value::List(
                    rows.into_iter().flat_map(|r| r.values().cloned()).collect(),
                ))
            };
            if let Some(value) = value {
                self.results.insert(node.id.clone(), value);
            } else {
                self.results.remove(&node.id);
            }
        }
        if active {
            let Some(item) = usize::try_from(iteration)
                .ok()
                .and_then(|i| self.loop_items.as_ref()?.get(i))
                .cloned()
            else {
                return false;
            };
            self.results.insert(repeat.binding.clone(), item);
        } else {
            self.results.remove(&repeat.binding);
        }
        true
    }
}

fn json_value(json: &Value) -> Option<value::Value> {
    Some(match json {
        Value::Null => value::Value::None,
        Value::Bool(v) => value::Value::Bool(*v),
        Value::Number(n) => n
            .as_i64()
            .map(value::Value::Int)
            .or_else(|| n.as_f64().map(value::Value::Float))?,
        Value::String(v) => value::Value::Str(v.clone()),
        Value::Array(items) => {
            value::Value::List(items.iter().map(json_value).collect::<Option<_>>()?)
        }
        Value::Object(fields) => value::Value::Object(
            fields
                .iter()
                .map(|(k, v)| Some((k.clone(), json_value(v)?)))
                .collect::<Option<_>>()?,
        ),
    })
}

/// Read `context`'s event: its time, and its payload decoded against the schema the run's
/// workflow takes it by: its callable input for a call, else its approved kind's payload schema
/// when the kind has one. `None` when the event is not one this driver runs.
pub(super) fn reading(
    context: &StepContext,
    workflow: &Workflow,
    zone: &'static dyn Zone,
) -> Option<Reading> {
    if !SOURCES.contains(&context.source_id.as_str())
        && !context.source_id.starts_with(RETIRED_HTTP_SOURCES)
    {
        return None;
    }
    let occurred = OffsetDateTime::parse(&context.occurred, &Rfc3339).ok()?;
    let triggering_time = instant::to_ms(occurred)?;
    let kind: Option<Value> = context
        .kind
        .as_deref()
        .and_then(|text| serde_json::from_str(text).ok());
    let payload_schema = if context.source_id == crate::store::calls::SOURCE {
        Some(&*workflow.callable.as_ref()?.input)
    } else {
        kind.as_ref().and_then(|kind| kind.get("payload"))
    };
    let event = match payload_schema {
        None => None,
        Some(payload_schema) => {
            let payload_type = schema::from_schema(payload_schema).ok()?;
            let payload: Value = serde_json::from_str(context.payload.as_deref()?).ok()?;
            let event_type =
                schema::Type::Object(BTreeMap::from([("payload".to_owned(), payload_type)]));
            Some(value::Value::from_json(&json!({"payload": payload}), &event_type).ok()?)
        }
    };
    Some(Reading {
        occurred,
        zone,
        triggering_time,
        event,
        results: BTreeMap::new(),
        loop_items: None,
        loop_results: BTreeMap::new(),
    })
}

/// The run's server-owned facts a task step records: who created it and the source label.
pub(super) struct Origin<'a> {
    pub(super) run_id: &'a str,
    pub(super) workflow_id: &'a str,
    pub(super) persona: &'a str,
    pub(super) label: Option<String>,
    /// The names of the run's definition whose value comes from outside it.
    pub(super) outside: BTreeSet<String>,
}

/// An `if` step's condition: its value, or why it has none. A condition that does not parse,
/// fails to evaluate or gives anything but a bool fails its step; it is never taken as false.
pub(super) fn condition(text: &str, env: &eval::Env) -> Result<bool, String> {
    let expr = syntax::parse(text, &syntax::Limits::default())
        .map_err(|error| format!("the condition does not parse: {}", error.message))?;
    match eval::evaluate(&expr, env, &eval::Limits::default()) {
        Ok(value::Value::Bool(value)) => Ok(value),
        // The value may quote outside text: the log says only that it is not a bool.
        Ok(_) => Err("the condition gave a value that is not a bool".into()),
        Err(error) => Err(format!("the condition failed: {}", error.message)),
    }
}

/// An N0 expression's value as JSON, or `None` when it does not parse or evaluate.
pub(super) fn evaluate(expression: &str, env: &eval::Env) -> Option<Value> {
    evaluate_value(expression, env)?.to_json().ok()
}

/// The JSON value of each of `expressions`, or `None` when one does not evaluate.
pub(super) fn evaluate_all(
    expressions: &Expressions,
    env: &eval::Env,
) -> Option<Map<String, Value>> {
    expressions
        .iter()
        .map(|(name, expression)| Some((name.clone(), evaluate(expression, env)?)))
        .collect()
}

/// An N0 expression's value, or `None` when it does not parse or evaluate. Unlike [`evaluate`],
/// the value keeps its dates and datetimes, which [`value_to_json`] serialises to text: the
/// worker's `source` carries a date as `YYYY-MM-DD` and a datetime as RFC 3339.
pub(in crate::workers) fn evaluate_value(
    expression: &str,
    env: &eval::Env,
) -> Option<value::Value> {
    let expr = syntax::parse(expression, &syntax::Limits::default()).ok()?;
    eval::evaluate(&expr, env, &eval::Limits::default()).ok()
}

/// An N0 value as JSON: like [`value::Value::to_json`], except a date becomes `YYYY-MM-DD` text
/// and a datetime RFC 3339 text, the forms the engine commits a date in and the worker reads it
/// in. `None` only for a NaN or infinite float, which the checker already refuses.
pub(in crate::workers) fn value_to_json(value: &value::Value) -> Option<Value> {
    use time::format_description::well_known::Iso8601;
    Some(match value {
        value::Value::None => Value::Null,
        value::Value::Bool(v) => Value::Bool(*v),
        value::Value::Int(n) => Value::from(*n),
        value::Value::Float(f) => Value::Number(serde_json::Number::from_f64(*f)?),
        value::Value::Str(s) => Value::String(s.clone()),
        value::Value::Date(d) => Value::String(d.format(&Iso8601::DATE).ok()?),
        value::Value::DateTime(dt) => Value::String(dt.format(&Rfc3339).ok()?),
        value::Value::List(items) => {
            Value::Array(items.iter().map(value_to_json).collect::<Option<_>>()?)
        }
        value::Value::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(k, v)| Some((k.clone(), value_to_json(v)?)))
                .collect::<Option<_>>()?,
        ),
    })
}
