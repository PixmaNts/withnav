//! Admission and readback of one call of an approved callable workflow.
//!
//! The authenticated caller persona and its stable request id are the call identity, persisted in
//! `workflow_call`. Admission validates the active version, workflow and persona state, pause,
//! the caller's unrevoked execute grant, the typed arguments against the callable input schema
//! and the daily cap, then stores one call event, one version-pinned run and the identity row in
//! the same writer transaction. No event fan-out happens: only the named workflow gets a run.
#![allow(clippy::disallowed_macros)]

use std::collections::BTreeMap;
use std::sync::Arc;

use assistant_core::canonical;
use assistant_core::n0::{schema, value};
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::Value;

use super::admission::{Boundary, check_boundary, next_admission_sequence};
use super::definitions::callable;
use super::demo::pinned_allowance_ms;
use super::{Store, StoreError};
use crate::admission::ParsedEvent;
use crate::ports::clock::Clock;

/// The source every call event is admitted from.
pub(crate) const SOURCE: &str = "workflow_call";
/// The event kind a call event carries; call expressions still read `event.payload`.
pub(crate) const KIND: &str = "workflow.call";
pub(crate) const KIND_VERSION: i64 = 1;

/// The longest caller, request or workflow identity accepted.
const MAX_IDENTITY: usize = 200;
/// The largest canonical arguments text stored with a call.
const MAX_ARGUMENTS_BYTES: usize = 64 * 1024;
/// A paused callee must not hold its caller forever; the owner can relaunch the failed run.
pub(crate) const NESTED_WAIT_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum CallOutcome {
    Parked,
    CancelRequested,
    WaitExpired { run_id: String },
    Admitted { run_id: String },
    Duplicate { run_id: String },
    Conflict,
    Refused(String),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CallSnapshot {
    pub(crate) run_id: String,
    pub(crate) state: String,
    pub(crate) terminal: bool,
    pub(crate) failure_cause: Option<String>,
    pub(crate) outputs: BTreeMap<String, Value>,
    pub(crate) declared: BTreeMap<String, Value>,
}

impl Store {
    /// The personas whose calls led to the run `run_id`: its caller, then its ancestors'.
    pub(crate) fn callers_of(&self, run_id: String) -> Result<Vec<String>, StoreError> {
        self.read(|tx| {
            tx.prepare(
                "WITH RECURSIVE up(id) AS (
                    SELECT ?1
                    UNION SELECT n.parent_run_id FROM nested_call n JOIN up ON n.child_run_id=up.id
                 )
                 SELECT DISTINCT c.caller_persona FROM workflow_call c JOIN up ON c.run_id=up.id",
            )?
            .query_map([&run_id], |row| row.get(0))?
            .collect()
        })
    }
}

pub(super) fn cancel_linked_child(
    tx: &Transaction<'_>,
    parent: &str,
    step: &str,
) -> rusqlite::Result<()> {
    tx.execute(
        "UPDATE run SET cancel_requested=1 WHERE state IN ('queued','running','waiting')
        AND id=(SELECT child_run_id FROM nested_call WHERE parent_run_id=?1 AND step_id=?2)",
        params![parent, step],
    )?;
    Ok(())
}

fn valid_identity(text: &str) -> bool {
    !text.trim().is_empty()
        && text.chars().count() <= MAX_IDENTITY
        && !text.chars().any(char::is_control)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn occurred_text(now: i64) -> rusqlite::Result<String> {
    time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(now) * 1_000_000)
        .ok()
        .and_then(|at| {
            at.format(&time::format_description::well_known::Rfc3339)
                .ok()
        })
        .ok_or(rusqlite::Error::InvalidQuery)
}

/// Reject undeclared fields at every object level: the callable input schema is closed and
/// `Value::from_json` only decodes declared properties.
fn closed(schema: &Value, value: &Value, path: &str) -> Result<(), String> {
    match (schema.get("type").and_then(Value::as_str), value) {
        (Some("object"), Value::Object(map)) => {
            let properties = schema.get("properties").and_then(Value::as_object);
            for (key, item) in map {
                let child = format!("{path}/{key}");
                let Some(property) = properties.and_then(|properties| properties.get(key)) else {
                    return Err(format!("input at `{child}`: unknown field"));
                };
                closed(property, item, &child)?;
            }
        }
        (Some("array"), Value::Array(items)) => {
            if let Some(item) = schema.get("items") {
                for (index, value) in items.iter().enumerate() {
                    closed(item, value, &format!("{path}/{index}"))?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn validate_arguments(input_schema: &Value, arguments: &Value) -> Result<(), String> {
    let ty = schema::from_schema(input_schema).map_err(|error| error.message)?;
    if !matches!(ty, schema::Type::Object(_)) {
        return Err("callable input is not an object schema".into());
    }
    value::Value::from_json(arguments, &ty).map_err(|error| error.message)?;
    closed(input_schema, arguments, "")
}

struct Request<'a> {
    caller: &'a str,
    request_id: &'a str,
    workflow: &'a str,
    arguments: &'a Value,
}

fn admit_call(
    tx: &Transaction<'_>,
    boundary: &Boundary,
    Request {
        caller,
        request_id,
        workflow,
        arguments,
    }: Request<'_>,
    clock: &dyn Clock,
    parent: Option<(&crate::run::ClaimToken, i64, &str)>,
) -> rusqlite::Result<CallOutcome> {
    if !valid_identity(caller) || !valid_identity(request_id) || !valid_identity(workflow) {
        return Ok(CallOutcome::Refused("invalid_request".into()));
    }
    if check_boundary(tx, boundary).is_err() {
        return Ok(CallOutcome::Refused("unavailable".into()));
    }
    let now = crate::run::clock_ms(clock).map_err(|_| rusqlite::Error::InvalidQuery)?;
    let ancestry = if let Some((token, generation, node)) = parent {
        let cancelled: Option<bool> = tx
            .query_row(
                "SELECT cancel_requested<>0 FROM run WHERE id=?1 AND state='running'
             AND claim_owner=?2 AND claim_generation=?3 AND claim_expiry>?4
             AND next_node=?5",
                params![token.run_id(), token.owner(), generation, now, node],
                |row| row.get(0),
            )
            .optional()?;
        match cancelled {
            None => return Ok(CallOutcome::Refused("stale_parent_claim".into())),
            Some(true) => return Ok(CallOutcome::CancelRequested),
            Some(false) => {}
        }
        let mut ancestor = Some(token.run_id().to_owned());
        let mut child_depth = 0;
        for depth in 1..=6 {
            let Some(id) = ancestor else { break };
            let (ancestor_workflow, next): (String, Option<String>) = tx.query_row(
                "SELECT r.workflow_id,n.parent_run_id FROM run r
                 LEFT JOIN nested_call n ON n.child_run_id=r.id WHERE r.id=?1",
                [&id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            if ancestor_workflow == workflow {
                return Ok(CallOutcome::Refused("workflow_call_cycle".into()));
            }
            if depth == 6 {
                return Ok(CallOutcome::Refused("workflow_call_depth_exceeded".into()));
            }
            ancestor = next;
            child_depth = depth;
        }
        Some((token.run_id(), node, child_depth))
    } else {
        None
    };
    let canonical = match canonical::encode(arguments) {
        Ok(canonical) => canonical,
        Err(_) => return Ok(CallOutcome::Refused("invalid_input: arguments".into())),
    };
    if canonical.bytes.len() > MAX_ARGUMENTS_BYTES {
        return Ok(CallOutcome::Refused(
            "invalid_input: arguments too large".into(),
        ));
    }
    let arguments_hash = hex(&canonical.sha256);
    let existing: Option<(String, String, String)> = tx
        .query_row(
            "SELECT wc.run_id, r.workflow_id, wc.arguments_hash FROM workflow_call wc
             JOIN run r ON r.id=wc.run_id
             WHERE wc.caller_persona=?1 AND wc.request_id=?2",
            params![caller, request_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    if let Some((run_id, existing_workflow, existing_hash)) = existing {
        if let Some((parent, step, _)) = ancestry {
            let linked: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM nested_call WHERE parent_run_id=?1 AND step_id=?2 AND child_run_id=?3)",
                params![parent, step, run_id], |row| row.get(0),
            )?;
            if !linked {
                return Ok(CallOutcome::Conflict);
            }
        }
        return Ok(
            if existing_workflow == workflow && existing_hash == arguments_hash {
                CallOutcome::Duplicate { run_id }
            } else {
                CallOutcome::Conflict
            },
        );
    }
    type WorkflowCallRow = (
        String,
        Option<i64>,
        Option<String>,
        Option<String>,
        Option<String>,
    );
    let row: Option<WorkflowCallRow> = tx
        .query_row(
            "SELECT w.state, w.active_version, v.definition, w.persona_id, p.state
             FROM workflow w
             LEFT JOIN definition_version v ON v.target_kind='workflow'
               AND v.target_id=w.id AND v.version=w.active_version
             LEFT JOIN persona p ON p.id=w.persona_id
             WHERE w.id=?1",
            [workflow],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .optional()?;
    let Some((state, active_version, definition, persona, persona_state)) = row else {
        return Ok(CallOutcome::Refused("unknown_workflow".into()));
    };
    let Some(active_version) = active_version else {
        return Ok(CallOutcome::Refused("no_active_version".into()));
    };
    let Some(definition) = definition else {
        return Ok(CallOutcome::Refused("no_active_version".into()));
    };
    if state != "enabled" {
        return Ok(CallOutcome::Refused("workflow_not_enabled".into()));
    }
    if super::webhook::pause::paused(tx, workflow)? {
        return Ok(CallOutcome::Refused("workflow_paused".into()));
    }
    if persona.is_some() {
        match persona_state.as_deref() {
            Some("paused") => return Ok(CallOutcome::Refused("persona_paused".into())),
            Some("enabled") => {}
            _ => return Ok(CallOutcome::Refused("persona_unavailable".into())),
        }
    }
    let Ok(document) = serde_json::from_str::<Value>(&definition) else {
        return Ok(CallOutcome::Refused("not_callable".into()));
    };
    let Some(contract) = callable::contract(&document) else {
        return Ok(CallOutcome::Refused("not_callable".into()));
    };
    if !contract.allow.iter().any(|allowed| allowed == caller) {
        return Ok(CallOutcome::Refused("unauthorized".into()));
    }
    let granted: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM grant_right
         WHERE holder_kind='persona' AND holder_id=?1 AND target_kind='workflow'
           AND target_id=?2 AND right_name='execute' AND provenance='definition'
           AND definition_kind='workflow' AND definition_id=?2 AND definition_version=?3
           AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at>?4))",
        params![caller, workflow, active_version, now],
        |row| row.get(0),
    )?;
    if !granted {
        return Ok(CallOutcome::Refused("unauthorized".into()));
    }
    if let Err(error) = validate_arguments(&contract.input, arguments) {
        return Ok(CallOutcome::Refused(format!("invalid_input: {error}")));
    }
    if super::webhook::pause::cap_reached(tx, workflow, now)? {
        super::webhook::pause::record_cap_hit(tx, workflow, now)?;
        return Ok(CallOutcome::Refused("runs_per_day_reached".into()));
    }
    let allowance = pinned_allowance_ms(tx, workflow)?;
    let identity = serde_json::json!({"caller": caller, "request_id": request_id});
    let identity_hash = canonical::encode(&identity)
        .map(|canonical| hex(&canonical.sha256))
        .map_err(|_| rusqlite::Error::InvalidQuery)?;
    let event_id = format!("call:{identity_hash}");
    let occurred = occurred_text(now)?;
    let envelope = serde_json::json!({
        "id": event_id,
        "kind": format!("{KIND}@{KIND_VERSION}"),
        "occurred": occurred,
        "payload": arguments,
    });
    let bytes = serde_json::to_vec(&envelope)
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
    let event = match ParsedEvent::parse(&bytes) {
        Ok(event) => event,
        Err(_) => return Ok(CallOutcome::Refused("invalid_input: arguments".into())),
    };
    let payload = serde_json::to_string(&event.envelope().payload)
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
    tx.execute(
        "INSERT INTO source(id,kind) VALUES (?1,'workflow_call') ON CONFLICT(id) DO NOTHING",
        [SOURCE],
    )?;
    let sequence = next_admission_sequence(tx)?;
    tx.execute(
        "INSERT INTO event (admission_id,source_id,event_id,kind,kind_version,trust,occurred,
            received,admission_sequence,content_hash,payload,evidence)
         VALUES (?1,?2,?3,?4,?5,'external',?6,?7,?1,?8,?9,NULL)",
        params![
            sequence,
            SOURCE,
            event_id,
            KIND,
            KIND_VERSION,
            occurred,
            now,
            event.digest(),
            payload
        ],
    )?;
    let run_id = format!("event:{sequence}:{workflow}");
    tx.execute(
        "INSERT INTO run (id,event_admission_id,workflow_id,definition_version,state,
            admission_sequence,remaining_allowance_ms)
         VALUES (?1,?2,?3,?4,'queued',?5,?6)",
        params![
            run_id,
            sequence,
            workflow,
            active_version,
            sequence,
            allowance
        ],
    )?;
    tx.execute(
        "INSERT INTO workflow_call (caller_persona,request_id,run_id,arguments_hash,created_at)
         VALUES (?1,?2,?3,?4,?5)",
        params![caller, request_id, run_id, arguments_hash, now],
    )?;
    if let Some((parent, step, depth)) = ancestry {
        tx.execute(
            "INSERT INTO nested_call VALUES (?1,?2,?3,?4,?5)",
            params![parent, step, run_id, depth, now],
        )?;
    }
    Ok(CallOutcome::Admitted { run_id })
}

impl Store {
    pub(crate) async fn wake_workflow_call_parents(&self, now: i64) -> Result<(), StoreError> {
        let changed = self.write(move |tx| {
            let deadline = now.saturating_sub(NESTED_WAIT_MS);
            let cancel: Vec<(String, String)> = tx.prepare(
                "SELECT r.id,r.next_node FROM run r JOIN nested_call n
                   ON n.parent_run_id=r.id AND n.step_id=r.next_node
                 JOIN run child ON child.id=n.child_run_id
                 WHERE child.cancel_requested=0 AND child.state IN ('queued','running','waiting')
                   AND ((r.state='waiting' AND r.wait_reason='call' AND
                        (r.cancel_requested<>0 OR n.created_at<=?1))
                    OR r.state IN ('cancelled','timed_out','stopped'))")?
                .query_map([deadline], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            for (parent, step) in &cancel {
                cancel_linked_child(tx, parent, step)?;
            }
            let woken = tx.execute(
                "UPDATE run SET state='queued', wait_reason=NULL
                  WHERE state='waiting' AND wait_reason IS NOT 'schedule' AND ((cancel_requested<>0 AND (wait_reason='call' OR
                   EXISTS(SELECT 1 FROM nested_call n WHERE n.child_run_id=run.id))) OR
                  (wait_reason='call' AND EXISTS
                 (SELECT 1 FROM nested_call n JOIN run child ON child.id=n.child_run_id
                  WHERE n.parent_run_id=run.id AND n.step_id=run.next_node
                  AND (n.created_at<=?1 OR child.state IN ('succeeded','failed','timed_out','stopped','cancelled')))))",
                [deadline],
            )?;
            Ok(!cancel.is_empty() || woken > 0)
        })
        .await?;
        // A run woken here may be another source's than the drain that woke it.
        if changed {
            self.schedule_changed.notify_one();
        }
        Ok(())
    }
    /// Admit one call by authenticated `caller` under `request_id`: validate the active version,
    /// state, pause, grant, typed arguments and daily cap, then store the event, pinned run and
    /// call identity in one writer transaction. A new call for an existing caller/request key
    /// compares workflow and arguments hash for duplicate or conflict.
    pub(crate) async fn call_workflow(
        &self,
        caller_persona: String,
        request_id: String,
        workflow_id: String,
        arguments: Value,
        clock: Arc<dyn Clock>,
    ) -> Result<CallOutcome, StoreError> {
        let boundary = self.admission_boundary();
        self.write(move |tx| {
            admit_call(
                tx,
                &boundary,
                Request {
                    caller: &caller_persona,
                    request_id: &request_id,
                    workflow: &workflow_id,
                    arguments: &arguments,
                },
                clock.as_ref(),
                None,
            )
        })
        .await
    }

    pub(crate) async fn call_from_run(
        &self,
        token: crate::run::ClaimToken,
        node: String,
        caller: String,
        workflow: String,
        arguments: Value,
        clock: Arc<dyn Clock>,
    ) -> Result<CallOutcome, StoreError> {
        let boundary = self.admission_boundary();
        let request = format!("{}:{node}", token.run_id());
        let result = self
            .write(move |tx| {
                let generation = token
                    .stored_generation()
                    .map_err(|_| rusqlite::Error::InvalidQuery)?;
                let outcome = admit_call(
                    tx,
                    &boundary,
                    Request {
                        caller: &caller,
                        request_id: &request,
                        workflow: &workflow,
                        arguments: &arguments,
                    },
                    clock.as_ref(),
                    Some((&token, generation, &node)),
                )?;
                if let CallOutcome::Admitted { run_id } | CallOutcome::Duplicate { run_id } =
                    &outcome
                {
                    let now = crate::run::clock_ms(clock.as_ref())
                        .map_err(|_| rusqlite::Error::InvalidQuery)?;
                    let (pending, expired): (bool, bool) = tx.query_row(
                        "SELECT r.state IN ('queued','running','waiting'),
                     COALESCE(r.finished_at,?2)>=n.created_at+?3 AND ?2>=n.created_at+?3
                     FROM run r JOIN nested_call n ON n.child_run_id=r.id WHERE r.id=?1",
                        params![run_id, now, NESTED_WAIT_MS],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )?;
                    if expired {
                        cancel_linked_child(tx, token.run_id(), &node)?;
                        return Ok(CallOutcome::WaitExpired {
                            run_id: run_id.clone(),
                        });
                    }
                    if pending {
                        if !super::cards::park_run(
                            tx,
                            token.run_id(),
                            token.owner(),
                            generation,
                            now,
                            "call",
                        )? {
                            // Roll back admission if the claim expired before we could park it.
                            return Err(rusqlite::Error::QueryReturnedNoRows);
                        }
                        return Ok(CallOutcome::Parked);
                    }
                }
                Ok(outcome)
            })
            .await;
        match result {
            // Parked: the run it called was admitted here, and only the event-run worker drives it.
            Ok(outcome @ (CallOutcome::Parked | CallOutcome::WaitExpired { .. })) => {
                self.schedule_changed.notify_one();
                Ok(outcome)
            }
            Err(StoreError::Sqlite(rusqlite::Error::QueryReturnedNoRows)) => {
                Ok(CallOutcome::Refused("stale_parent_claim".into()))
            }
            result => result,
        }
    }

    pub(crate) fn nested_outputs_match(
        &self,
        parent: &str,
        node: &str,
        child: &CallSnapshot,
    ) -> Result<bool, StoreError> {
        let expected = self.read(|tx| {
            tx.query_row(
                "SELECT c.outputs FROM workflow_call_output_contract c JOIN run r
              ON r.workflow_id=c.workflow_id AND r.definition_version=c.version
              WHERE r.id=?1 AND c.step_id=?2",
                params![parent, node],
                |row| row.get::<_, String>(0),
            )
            .optional()
        })?;
        let expected = match expected {
            Some(text) => match serde_json::from_str(&text) {
                Ok(expected) => expected,
                Err(_) => return Ok(false),
            },
            // Earlier approvals did not record their callee contract. At least check the
            // outputs against the version this child actually executed.
            None => child.declared.clone(),
        };
        Ok(expected.iter().all(|(name, field)| {
            child.declared.get(name) == Some(field)
                && child
                    .outputs
                    .get(name)
                    .zip(schema::from_schema(field).ok())
                    .is_some_and(|(value, ty)| {
                        value::Value::from_committed_json(value, &ty).is_ok()
                    })
        }))
    }

    /// The time budget, in milliseconds, of the version the call `caller_persona` made under
    /// `request_id` for `workflow_id` is pinned to: its `limits.allowance_s`. `None` when no such
    /// call belongs to this caller and workflow.
    pub(crate) fn workflow_call_allowance_ms(
        &self,
        caller_persona: String,
        request_id: String,
        workflow_id: String,
    ) -> Result<Option<i64>, StoreError> {
        self.read(move |tx| {
            Ok(tx
                .query_row(
                    "SELECT CAST(json_extract(d.definition,'$.limits.allowance_s') * 1000 AS INTEGER)
                     FROM workflow_call wc
                     JOIN run r ON r.id=wc.run_id
                     LEFT JOIN definition_version d ON d.target_kind='workflow'
                       AND d.target_id=r.workflow_id AND d.version=r.definition_version
                     WHERE wc.caller_persona=?1 AND wc.request_id=?2 AND r.workflow_id=?3",
                    params![caller_persona, request_id, workflow_id],
                    |row| row.get::<_, Option<i64>>(0),
                )
                .optional()?
                .flatten())
        })
    }

    /// The call `caller_persona` made under `request_id` for `workflow_id`, with its current run
    /// state and declared outputs; `None` when no such call belongs to this caller and workflow.
    pub(crate) fn workflow_call_state(
        &self,
        caller_persona: String,
        request_id: String,
        workflow_id: String,
    ) -> Result<Option<CallSnapshot>, StoreError> {
        self.read(move |tx| {
            let row: Option<(String, String, Option<String>, Option<String>)> = tx
                .query_row(
                    "SELECT wc.run_id, r.state, r.failure_cause, d.definition
                     FROM workflow_call wc
                     JOIN run r ON r.id=wc.run_id
                     LEFT JOIN definition_version d ON d.target_kind='workflow'
                       AND d.target_id=r.workflow_id AND d.version=r.definition_version
                     WHERE wc.caller_persona=?1 AND wc.request_id=?2 AND r.workflow_id=?3",
                    params![caller_persona, request_id, workflow_id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()?;
            let Some((run_id, state, failure_cause, definition)) = row else {
                return Ok(None);
            };
            let declared: BTreeMap<String, Value> = definition
                .as_deref()
                .and_then(|text| serde_json::from_str::<Value>(text).ok())
                .and_then(|definition| definition["outputs"].as_object().cloned())
                .map(|outputs| outputs.into_iter().collect())
                .unwrap_or_default();
            let mut outputs = BTreeMap::new();
            let mut statement =
                tx.prepare("SELECT name, value FROM output WHERE run_id=?1 ORDER BY id")?;
            let rows = statement.query_map([&run_id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
            })?;
            for row in rows {
                let (name, value) = row?;
                if !declared.contains_key(&name) {
                    continue;
                }
                let value = match value {
                    Some(text) => serde_json::from_str(&text).map_err(|error| {
                        rusqlite::Error::FromSqlConversionFailure(
                            1,
                            rusqlite::types::Type::Text,
                            Box::new(error),
                        )
                    })?,
                    None => Value::Null,
                };
                outputs.insert(name, value);
            }
            let terminal = matches!(
                state.as_str(),
                "succeeded" | "failed" | "timed_out" | "stopped" | "cancelled"
            );
            Ok(Some(CallSnapshot {
                run_id,
                state,
                terminal,
                failure_cause,
                outputs,
                declared,
            }))
        })
    }
}
