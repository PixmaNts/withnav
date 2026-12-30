//! The admission of a start the owner asked for by hand: an event of the workflow's own clock,
//! under an id no occurrence can have, so the schedule neither counts it nor moves.
#![allow(clippy::disallowed_macros)]

use bosco_core::definitions::validator;
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::{Value, json};

use super::admission::{self, Event};
use super::{Store, StoreError, pause};
use crate::engine::HandStart;

/// A second press within this time of a start by hand is the same request.
const SAME_PRESS_MS: i64 = 10_000;

/// The version in service of a scheduled workflow, and the clock that starts it.
pub(crate) struct Scheduled {
    pub(crate) version: i64,
    /// `cron` or `clock`: the source its occurrences come from.
    pub(crate) recurring: bool,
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
    let recurring = if validator::cron_schedule(&definition).is_some() {
        true
    } else if validator::clock_instant(&definition).is_some() {
        false
    } else {
        return Ok(Err(HandStart::Refused("not_scheduled")));
    };
    Ok(match version {
        Some(version) if state == "enabled" => Ok(Scheduled { version, recurring }),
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
        concat!(
            "SELECT r.id FROM run r JOIN event e ON e.admission_id=r.event_admission_id
         WHERE r.workflow_id=?1 AND instr(e.event_id, ?2)>0
           AND (r.state IN (",
            sql_unfinished_run_states!(),
            ") OR e.received>?3)
         ORDER BY r.admission_sequence DESC LIMIT 1"
        ),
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

impl Store {
    /// Admits one run of `workflow` asked for by hand at `now`, written `occurred`.
    pub(crate) async fn admit_by_hand(
        &self,
        workflow: String,
        occurred: String,
        now: i64,
    ) -> Result<HandStart, StoreError> {
        self.write(move |tx| {
            let Scheduled { version, recurring } = match scheduled(tx, &workflow)? {
                Ok(found) => found,
                Err(why) => return Ok(why),
            };
            if let Some(why) = held(tx, &workflow, version, now)? {
                return Ok(why);
            }
            let kind = if recurring {
                crate::clock::CRON_KIND
            } else {
                crate::clock::ONCE_KIND
            };
            let event = Event {
                source: crate::clock::SOURCE.into(),
                id: crate::ids::hand_event(recurring, &workflow, version, now),
                kind: kind.into(),
                kind_version: crate::clock::KIND_VERSION,
                occurred,
                payload: json!({}),
            };
            let id = admission::store_for(tx, &event, now, &[(workflow.clone(), version)])?;
            Ok(HandStart::Started(crate::ids::event_run(id, &workflow)))
        })
        .await
    }
}
