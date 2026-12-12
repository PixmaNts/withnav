//! Indexed waiting-task matching using a checked N0 expression.
#![allow(clippy::disallowed_macros)]

use super::*;
use crate::kanban::ValidatedMatch;
use assistant_core::n0::{eval, value::Value};
use std::collections::BTreeMap;
use time::OffsetDateTime;

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Matches {
    None,
    One { id: String, revision: u64 },
    Several,
}

/// Index entries and task waiting data must be updated atomically by the store.
pub(crate) fn find_waiting(
    tx: &Transaction<'_>,
    category: &str,
    key_value: (&str, &str),
    validated: &ValidatedMatch,
    now: OffsetDateTime,
) -> rusqlite::Result<Matches> {
    let (expression, waiting_type, fields) = validated.parts();
    // Pilot default, reversible: bound candidate scans until paging is specified.
    const MAX_CANDIDATES: usize = 1000;
    let mut query = tx.prepare("SELECT t.id,t.revision,t.waiting_for FROM waiting_task_key k JOIN task t ON t.id=k.task_id WHERE k.key=?1 AND k.value=?2 AND t.state='waiting' AND t.category=?3 ORDER BY t.id LIMIT 1001")?;
    let mut rows = query.query(params![key_value.0, key_value.1, category])?;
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
        let waiting =
            Value::from_json(&waiting, waiting_type).map_err(|_| rusqlite::Error::InvalidQuery)?;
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

#[cfg(test)]
mod tests;
