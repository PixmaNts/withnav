//! Indexed waiting-task matching using a checked N0 expression.
#![allow(clippy::disallowed_macros)]

use super::*;
use assistant_core::n0::{eval, syntax::Expr, value::Value};
use std::collections::BTreeMap;
use time::OffsetDateTime;

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Matches {
    None,
    One { id: String, revision: u64 },
    Several,
}

/// Caller supplies validated N0 values and checked expression. Index entries
/// and task waiting data must be updated atomically by the owning task store.
pub(crate) fn find_waiting(
    tx: &Transaction<'_>,
    category: &str,
    key: &str,
    value: &str,
    expression: &Expr,
    fields: Value,
    now: OffsetDateTime,
) -> rusqlite::Result<Matches> {
    // Pilot default, reversible: bound candidate scans until paging is specified.
    const MAX_CANDIDATES: usize = 1000;
    let mut query = tx.prepare("SELECT t.id,t.revision,t.waiting_for FROM waiting_task_key k JOIN task t ON t.id=k.task_id WHERE k.key=?1 AND k.value=?2 AND t.state='waiting' AND t.category=?3 ORDER BY t.id LIMIT 1001")?;
    let mut rows = query.query(params![key, value, category])?;
    let mut matched = None;
    let mut seen = 0;
    while let Some(row) = rows.next()? {
        seen += 1;
        if seen > MAX_CANDIDATES {
            return Err(rusqlite::Error::InvalidQuery);
        }
        let waiting: String = row.get(2)?;
        let waiting: serde_json::Value = serde_json::from_str(&waiting).map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, Box::new(e))
        })?;
        let waiting = json_value(&waiting)?;
        let env = eval::Env::new(
            BTreeMap::from([
                ("waiting_for".into(), waiting),
                ("fields".into(), fields.clone()),
            ]),
            now,
        );
        match eval::evaluate(expression, &env, &eval::Limits::default())
            .map_err(|_| rusqlite::Error::InvalidQuery)?
        {
            Value::Bool(false) => {}
            Value::Bool(true) => {
                if matched.is_some() {
                    return Ok(Matches::Several);
                }
                let revision: i64 = row.get(1)?;
                matched = Some((
                    row.get(0)?,
                    u64::try_from(revision).map_err(|_| rusqlite::Error::InvalidQuery)?,
                ));
            }
            _ => return Err(rusqlite::Error::InvalidQuery),
        }
    }
    Ok(match matched {
        Some((id, revision)) => Matches::One { id, revision },
        None => Matches::None,
    })
}

fn json_value(value: &serde_json::Value) -> rusqlite::Result<Value> {
    Ok(match value {
        serde_json::Value::Null => Value::None,
        serde_json::Value::Bool(v) => Value::Bool(*v),
        serde_json::Value::Number(v) => {
            if let Some(i) = v.as_i64() {
                Value::Int(i)
            } else {
                Value::Float(v.as_f64().ok_or(rusqlite::Error::InvalidQuery)?)
            }
        }
        serde_json::Value::String(v) => Value::Str(v.clone()),
        serde_json::Value::Array(values) => Value::List(
            values
                .iter()
                .map(json_value)
                .collect::<rusqlite::Result<_>>()?,
        ),
        serde_json::Value::Object(values) => Value::Object(
            values
                .iter()
                .map(|(key, value)| Ok((key.clone(), json_value(value)?)))
                .collect::<rusqlite::Result<_>>()?,
        ),
    })
}

#[cfg(test)]
mod tests;
