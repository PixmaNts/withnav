//! The admission of a start the owner asked for by hand: an event of the workflow's own clock,
//! under an id no occurrence can have, so the schedule neither counts it nor moves.
#![allow(clippy::disallowed_macros)]

use std::sync::{Arc, Mutex};

use assistant_api::input::Admission;
use assistant_core::definitions::validator;
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::{Value, json};

use super::admission::{Policy, SourceProof};
use super::webhook::pause;
use super::{Store, StoreError};
use crate::admission::ParsedEvent;
use crate::engine::HandStart;
use crate::ports::clock::Clock;

/// A second press within this time of a start by hand is the same request.
const SAME_PRESS_MS: i64 = 10_000;

/// The version in service of a scheduled workflow, and the clock that starts it.
pub(crate) struct Scheduled {
    pub(crate) version: i64,
    /// `cron` or `clock`: the source its occurrences come from.
    pub(crate) source: &'static str,
}

fn scheduled(
    tx: &Transaction<'_>,
    workflow: &str,
) -> rusqlite::Result<Result<Scheduled, HandStart>> {
    let row: Option<(String, Option<i64>, Option<String>)> = tx
        .query_row(
            "SELECT w.state, w.active_version, v.definition FROM workflow w
             LEFT JOIN definition_version v ON v.target_kind='workflow' AND v.target_id=w.id
               AND v.version=w.active_version
             WHERE w.id=?1",
            [workflow],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((state, version, definition)) = row else {
        return Ok(Err(HandStart::Missing));
    };
    let definition: Value = definition
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    let source = if validator::cron_schedule(&definition).is_some() {
        crate::cron::SOURCE
    } else if validator::clock_instant(&definition).is_some() {
        crate::clock::SOURCE
    } else {
        return Ok(Err(HandStart::Refused("not_scheduled")));
    };
    Ok(match version {
        Some(version) if state == "enabled" => Ok(Scheduled { version, source }),
        _ => Err(HandStart::Refused("not_in_service")),
    })
}

/// The run a start by hand of `workflow` still stands for at `now`, if one does.
fn standing(
    tx: &Transaction<'_>,
    workflow: &str,
    version: i64,
    now: i64,
) -> rusqlite::Result<Option<String>> {
    tx.query_row(
        "SELECT r.id FROM run r JOIN event e ON e.admission_id=r.event_admission_id
         WHERE r.workflow_id=?1 AND instr(e.event_id, ?2)>0
           AND (r.state IN ('held','queued','running','waiting') OR e.received>?3)
         ORDER BY r.admission_sequence DESC LIMIT 1",
        params![
            workflow,
            crate::ids::hand_marker(workflow, version),
            now - SAME_PRESS_MS
        ],
        |r| r.get(0),
    )
    .optional()
}

/// Why `workflow` cannot be started now, or the run that already answers the request.
fn held(
    tx: &Transaction<'_>,
    workflow: &str,
    version: i64,
    now: i64,
) -> rusqlite::Result<Option<HandStart>> {
    if let Some(run) = standing(tx, workflow, version, now)? {
        return Ok(Some(HandStart::Already(run)));
    }
    let persona_paused: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM workflow w JOIN persona p ON p.id=w.persona_id
           WHERE w.id=?1 AND p.state='paused')",
        [workflow],
        |r| r.get(0),
    )?;
    Ok(if persona_paused {
        Some(HandStart::Refused("persona_paused"))
    } else if pause::paused(tx, workflow)? {
        Some(HandStart::Refused("paused"))
    } else if super::limits::stopped_by_cap(tx, workflow, now)? {
        Some(HandStart::Refused(super::limits::RUNS_PER_DAY_REACHED))
    } else {
        None
    })
}

/// Admits one start, unless [`held`] says otherwise in the same transaction.
struct HandPolicy {
    workflow: String,
    version: i64,
    source: &'static str,
    held: Arc<Mutex<Option<HandStart>>>,
}

impl Policy for HandPolicy {
    fn recheck(&self, _: &Transaction<'_>, proof: &SourceProof, _: i64) -> rusqlite::Result<bool> {
        Ok(proof.is_internal(self.source))
    }

    fn accepts_new(
        &self,
        tx: &Transaction<'_>,
        _: &str,
        _: &ParsedEvent,
        now: i64,
    ) -> rusqlite::Result<Vec<String>> {
        // The version may have changed since it was read.
        let why = match scheduled(tx, &self.workflow)? {
            Ok(found) if found.version == self.version => {
                held(tx, &self.workflow, self.version, now)?
            }
            Ok(_) => Some(HandStart::Refused("not_in_service")),
            Err(why) => Some(why),
        };
        let refused = why.is_some();
        *self.held.lock().expect("not poisoned") = why;
        Ok(refused
            .then(|| "not started".to_owned())
            .into_iter()
            .collect())
    }

    fn routes(&self, workflow: &str) -> bool {
        workflow == self.workflow
    }
}

impl Store {
    /// Admits one run of `workflow` asked for by hand at `now_ms`; with what started it, the
    /// source whose driver must be woken.
    pub(crate) async fn admit_by_hand(
        &self,
        workflow: String,
        occurred: String,
        now_ms: i64,
        clock: Arc<dyn Clock>,
    ) -> Result<(HandStart, Option<&'static str>), StoreError> {
        let id = workflow.clone();
        let found = self.read(move |tx| scheduled(tx, &id))?;
        let Scheduled { version, source } = match found {
            Ok(found) => found,
            Err(why) => return Ok((why, None)),
        };
        let (prefix, kind) = if source == crate::cron::SOURCE {
            (
                "cron",
                format!("{}@{}", crate::cron::KIND, crate::cron::KIND_VERSION),
            )
        } else {
            (
                "once",
                format!("{}@{}", crate::clock::KIND, crate::clock::KIND_VERSION),
            )
        };
        let envelope = json!({
            "id": format!("{prefix}:{}{now_ms}", crate::ids::hand_marker(&workflow, version)),
            "kind": kind,
            "occurred": occurred,
            "payload": {}
        });
        let bytes = envelope.to_string().into_bytes();
        let event = ParsedEvent::parse(&bytes)
            .map_err(|_| StoreError::Input("a start by hand did not parse"))?;
        let held = Arc::new(Mutex::new(None));
        let proof = SourceProof::internal(source);
        let policy = HandPolicy {
            workflow: workflow.clone(),
            version,
            source,
            held: held.clone(),
        };
        let outcome = self
            .admit_one(proof, event, clock, Arc::new(policy))
            .await?;
        if let Some(why) = held.lock().expect("not poisoned").take() {
            return Ok((why, None));
        }
        // The same millisecond makes the same id: the second press is a duplicate.
        let (admission_id, again) = match outcome {
            Admission::Admitted { admission_id } => (admission_id, false),
            Admission::Duplicate { admission_id } => (admission_id, true),
            _ => return Err(StoreError::Input("a start by hand was not admitted")),
        };
        let run = self.read(move |tx| {
            tx.query_row(
                "SELECT id FROM run WHERE event_admission_id=?1",
                [admission_id],
                |r| r.get(0),
            )
        })?;
        Ok(if again {
            (HandStart::Already(run), None)
        } else {
            (HandStart::Started(run), Some(source))
        })
    }
}
