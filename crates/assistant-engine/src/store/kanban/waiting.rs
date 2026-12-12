//! Indexed waiting-task matching using a checked N0 expression.
#![allow(clippy::disallowed_macros)]

use super::*;
use crate::kanban::ValidatedMatch;
use assistant_core::n0::{eval, value::Value};
use std::collections::BTreeMap;
use time::OffsetDateTime;

/// Matches only the dedicated invoice wait key. Lookup, revision fence and receipt evidence
/// share the workflow checkpoint transaction, so no other receipt can interleave.
pub(in crate::store) fn match_receipt(
    tx: &Transaction<'_>,
    category: &str,
    fields: &serde_json::Value,
) -> rusqlite::Result<Result<String, &'static str>> {
    let key = fields["reference"]
        .as_str()
        .ok_or(rusqlite::Error::InvalidQuery)?;
    let evidence = format!(
        "mail:{}",
        fields["message_ref"]
            .as_str()
            .ok_or(rusqlite::Error::InvalidQuery)?
    );
    if let Some(id) = tx
        .query_row(
            "SELECT task_id FROM task_receipt WHERE evidence=?1 LIMIT 1",
            [&evidence],
            |row| row.get(0),
        )
        .optional()?
    {
        // Even if two approved workflows subscribe to this event, the same receipt cannot
        // close a second task. The next receipt message has its own evidence reference.
        return Ok(Ok(id));
    }
    let validated = receipt_match(fields)?;
    let (id, revision) = match find_waiting(
        tx,
        category,
        ("receipt_reference", key),
        &validated,
        OffsetDateTime::UNIX_EPOCH,
    )? {
        Matches::None => return Ok(Err("no_exact_match")),
        Matches::Several => return Ok(Err("ambiguous_match")),
        Matches::One { id, revision } => (id, revision),
    };
    if !close_receipt(tx, &id, revision, fields, &evidence)? {
        return Ok(Err("task_changed"));
    }
    Ok(Ok(id))
}

pub(super) fn receipt_match(fields: &serde_json::Value) -> rusqlite::Result<ValidatedMatch> {
    use assistant_core::n0::{schema, syntax};
    use serde_json::json;
    let shape = schema::from_schema(&json!({"type":"object", "additionalProperties":false,
        "required":["receipt_reference","issuer","amount_cents"], "properties": {
            "receipt_reference":{"type":"string"}, "issuer":{"type":"string"}, "amount_cents":{"type":"string"}
        }})).map_err(|_| rusqlite::Error::InvalidQuery)?;
    let match_fields = json!({"receipt_reference":fields["reference"],"issuer":fields["issuer"],"amount_cents":fields["amount_cents"].to_string()});
    let expression = syntax::parse("waiting_for.receipt_reference == fields.receipt_reference and waiting_for.issuer == fields.issuer and waiting_for.amount_cents == fields.amount_cents", &syntax::Limits::default())
        .map_err(|_| rusqlite::Error::InvalidQuery)?;
    ValidatedMatch::new(expression, shape.clone(), shape, &match_fields)
        .map_err(|_| rusqlite::Error::InvalidQuery)
}

pub(super) fn close_receipt(
    tx: &Transaction<'_>,
    id: &str,
    revision: u64,
    fields: &serde_json::Value,
    evidence: &str,
) -> rusqlite::Result<bool> {
    let status = apply_state_update(
        tx,
        StateUpdate {
            task_id: id.to_owned(),
            expected_revision: revision,
            target: TaskState::Done,
            actor: Actor::Workflow,
        },
    )?;
    if !matches!(status, UpdateResult::Applied { .. }) {
        return Ok(false);
    }
    let receipt = serde_json::json!({"reference":fields["reference"],"paid_on":fields["paid_on"],"message_ref":fields["message_ref"]});
    tx.execute(
        "INSERT INTO task_receipt(task_id,evidence) VALUES (?1,?2)",
        params![id, evidence],
    )?;
    tx.execute(
        "UPDATE task SET waiting_for=NULL, evidence=json_insert(evidence,'$[#]',?2),
               result=CASE WHEN result IS NULL THEN json_object('receipt',json(?3))
                 WHEN json_type(result)='object' THEN json_set(result,'$.receipt',json(?3))
                 ELSE json_object('previous',json(result),'receipt',json(?3)) END WHERE id=?1",
        params![id, evidence, receipt.to_string()],
    )?;
    Ok(true)
}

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
    let (matches, truncated) = waiting_matches(tx, category, key_value, validated, now, 1)?;
    Ok(if truncated {
        Matches::Several
    } else if let Some((id, revision)) = matches.into_iter().next() {
        Matches::One { id, revision }
    } else {
        Matches::None
    })
}

pub(super) fn waiting_matches(
    tx: &Transaction<'_>,
    category: &str,
    key_value: (&str, &str),
    validated: &ValidatedMatch,
    now: OffsetDateTime,
    limit: usize,
) -> rusqlite::Result<(Vec<(String, u64)>, bool)> {
    let (expression, waiting_type, fields) = validated.parts();
    // Pilot default, reversible: bound candidate scans until paging is specified.
    const MAX_CANDIDATES: usize = 1000;
    let mut query = tx.prepare("SELECT t.id,t.revision,t.waiting_for FROM waiting_task_key k JOIN task t ON t.id=k.task_id WHERE k.key=?1 AND k.value=?2 AND t.state='waiting' AND t.category=?3 ORDER BY t.id LIMIT 1001")?;
    let mut rows = query.query(params![key_value.0, key_value.1, category])?;
    let mut matched = Vec::new();
    let mut seen = 0;
    while let Some(row) = rows.next()? {
        seen += 1;
        if seen > MAX_CANDIDATES {
            // Cannot prove uniqueness without reading the rest of this bucket.
            return Ok((matched, true));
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
                if matched.len() == limit {
                    return Ok((matched, true));
                }
                let revision: i64 = row.get(1)?;
                matched.push((
                    row.get(0)?,
                    u64::try_from(revision).map_err(|_| rusqlite::Error::InvalidQuery)?,
                ));
            }
            _ => return Err(rusqlite::Error::InvalidQuery),
        }
    }
    Ok((matched, false))
}

#[cfg(test)]
mod tests;
