//! What the run driver (`workers::drive`) reads of a claimed run: its pinned definition, and the
//! event that started it with the source it was admitted from and its approved kind.
#![allow(clippy::disallowed_macros)]

use rusqlite::OptionalExtension;

use super::{Store, StoreError};
use crate::{
    ports::clock::Clock,
    run::{ClaimToken, RunError, clock_ms},
};
use rusqlite::params;
use std::sync::Arc;

pub(crate) enum ScheduleDeadline {
    Relative(i64),
    Absolute(i64),
    Invalid,
}
pub(crate) enum Scheduled {
    Ready,
    Parked,
    Lost,
    Cancelled,
    TooFar,
    Invalid,
}

// Match the parked position, not just the run: loop iterations have separate deadlines.
const SCHEDULE_DUE: &str = "SELECT s.due_ms FROM run_schedule s
    WHERE s.run_id=r.id AND s.node_id=r.next_node AND s.iteration=r.iteration";
const SCHEDULE_ENABLED: &str = "EXISTS(SELECT 1 FROM workflow w WHERE w.id=r.workflow_id
    AND w.state<>'invalid' AND NOT EXISTS(SELECT 1 FROM workflow_pause_control c
    WHERE c.workflow_id=w.id AND c.paused=1) AND NOT EXISTS(SELECT 1 FROM persona p
     WHERE p.id=w.persona_id AND p.state='paused') AND NOT EXISTS(
       SELECT 1 FROM workflow_pause_control c WHERE c.workflow_id=w.id AND w.persona_id IS NOT NULL
       AND NOT EXISTS(SELECT 1 FROM persona p WHERE p.id=w.persona_id AND p.state='enabled')))";

impl Store {
    pub(crate) async fn schedule_step(
        &self,
        token: ClaimToken,
        position: (String, i64),
        clock: Arc<dyn Clock>,
        deadline: impl FnOnce() -> ScheduleDeadline + Send + 'static,
    ) -> Result<Scheduled, RunError> {
        let generation = token.stored_generation()?;
        let result = self.write(move |tx| {
            let now = match clock_ms(clock.as_ref()) { Ok(now) => now, Err(e) => return Ok(Err(e)) };
            let (node, iteration) = position;
            let cancel: Option<bool> = tx.query_row(
                "SELECT cancel_requested<>0 FROM run WHERE id=?1 AND next_node=?2 AND iteration=?3
                 AND state='running' AND claim_owner=?4 AND claim_generation=?5 AND claim_expiry>?6",
                params![token.run_id(), node, iteration, token.owner(), generation, now], |r| r.get(0),
            ).optional()?;
            match cancel {
                None => return Ok(Ok(Scheduled::Lost)),
                Some(true) => return Ok(Ok(Scheduled::Cancelled)),
                Some(false) => {}
            }
            let due: Option<i64> = tx.query_row(
                "SELECT due_ms FROM run_schedule WHERE run_id=?1 AND node_id=?2 AND iteration=?3",
                params![token.run_id(), node, iteration], |r| r.get(0),
            ).optional()?;
            let due = if let Some(due) = due { due } else {
                let due = match deadline() {
                    ScheduleDeadline::Relative(ms) => now.saturating_add(ms),
                    ScheduleDeadline::Absolute(ms) => ms,
                    ScheduleDeadline::Invalid => return Ok(Ok(Scheduled::Invalid)),
                };
                if due > now.saturating_add(30 * 24 * 60 * 60 * 1000) {
                    return Ok(Ok(Scheduled::TooFar));
                }
                tx.execute("INSERT INTO run_schedule VALUES (?1,?2,?3,?4)", params![token.run_id(), node, iteration, due])?;
                due
            };
            if due <= now { return Ok(Ok(Scheduled::Ready)); }
            if !super::cards::park_run(tx, token.run_id(), token.owner(), generation, now, super::cards::WaitReason::Schedule)? {
                return Err(rusqlite::Error::QueryReturnedNoRows);
            }
            Ok(Ok(Scheduled::Parked))
        }).await.map_err(super::claim::map_store_error)?;
        if matches!(result, Ok(Scheduled::Parked)) {
            self.schedule_changed.notify_one();
        }
        result
    }

    pub(crate) async fn wake_schedules(
        &self,
        now: i64,
        sources: Option<&[String]>,
    ) -> Result<usize, StoreError> {
        let sources = sources.map(|sources| serde_json::json!(sources).to_string());
        self.write(move |tx| tx.execute(&format!(
            "UPDATE run AS r SET state='queued' WHERE state='waiting'
             AND (?2 IS NULL OR EXISTS (SELECT 1 FROM event e JOIN json_each(?2) s ON s.value=e.source_id WHERE e.admission_id=r.event_admission_id))
             AND wait_reason='schedule' AND (cancel_requested<>0 OR
             (({SCHEDULE_DUE})<=?1 AND {SCHEDULE_ENABLED}))"), params![now,sources])).await
    }

    pub(crate) fn next_schedule(&self) -> Result<Option<i64>, StoreError> {
        self.read(move |tx| tx.query_row(&format!(
            "SELECT MIN(({SCHEDULE_DUE})) FROM run r WHERE state='waiting' AND wait_reason='schedule'
             AND {SCHEDULE_ENABLED}"), [], |r| r.get(0)))
    }

    /// The sources of the runs to go on with now: those already started and queued again (by an
    /// answer, the end of a called workflow, a due instant or a resume), even if the host stopped
    /// after that wake committed; those asked to stop that are queued or whose claim expired; and
    /// every run of an HTTP source that is queued or whose claim expired, since its own loop
    /// drives them only after it reads an event, so never again once the source is stopped. A run
    /// of another source that never started, or whose claim expired, is its own driver's.
    pub(crate) fn resumable_sources(&self, now: i64) -> Result<Vec<String>, StoreError> {
        self.read(move |tx| {
            let mut query = tx.prepare(&format!(
                "SELECT DISTINCT e.source_id FROM run r JOIN event e ON e.admission_id=r.event_admission_id
                 LEFT JOIN source s ON s.id=e.source_id
                 WHERE (r.state='queued' AND (r.cancel_requested<>0
                     OR ((s.kind=?2 OR r.next_node IS NOT NULL) AND {SCHEDULE_ENABLED})))
                 OR (r.state='running' AND (r.cancel_requested<>0 OR s.kind=?2) AND r.claim_expiry<=?1)
                 ORDER BY e.source_id"
            ))?;
            query
                .query_map(params![now, crate::source::SOURCE_KIND], |row| row.get(0))?
                .collect()
        })
    }
}

/// A claimed run's pinned definition and its event. `kind` is the approved event kind's stored
/// definition (its payload schema and label), when that version is installed.
#[derive(Clone, Debug)]
pub(crate) struct StepContext {
    pub(crate) workflow_id: String,
    pub(crate) definition: String,
    pub(crate) source_id: String,
    pub(crate) occurred: String,
    pub(crate) payload: Option<String>,
    pub(crate) kind: Option<String>,
}

impl Store {
    /// The pinned definition and event of `run_id`, if it has both.
    pub(crate) fn step_context(&self, run_id: String) -> Result<Option<StepContext>, StoreError> {
        self.read(move |tx| {
            tx.query_row(
                "SELECT r.workflow_id, v.definition, e.source_id, e.occurred, e.payload, k.definition FROM run r
                 JOIN definition_version v ON v.target_kind='workflow' AND v.target_id=r.workflow_id AND v.version=r.definition_version
                 JOIN event e ON e.admission_id=r.event_admission_id
                 LEFT JOIN definition_version k ON k.target_kind='event_kind' AND k.target_id=e.kind AND k.version=e.kind_version
                 WHERE r.id=?1",
                [run_id],
                |r| {
                    Ok(StepContext {
                        workflow_id: r.get(0)?,
                        definition: r.get(1)?,
                        source_id: r.get(2)?,
                        occurred: r.get(3)?,
                        payload: r.get(4)?,
                        kind: r.get(5)?,
                    })
                },
            )
            .optional()
        })
    }
}

impl Store {
    /// The results `run_id`'s committed steps recorded, as `(node id, iteration, result JSON)`, in commit
    /// order. A result cleared by retention is left out.
    pub(crate) fn node_results(
        &self,
        run_id: String,
    ) -> Result<Vec<(String, i64, String)>, StoreError> {
        self.read(move |tx| {
            tx.prepare(
                "SELECT node_id, iteration, result FROM node_result WHERE run_id=?1 AND result IS NOT NULL ORDER BY rowid",
            )?
            .query_map([run_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect()
        })
    }
}

impl Store {
    /// The claims held now, as `(run, generation)`. Read when the database is opened: it is locked
    /// to one process, so those claims are a stopped one's.
    pub(crate) fn held_claims(&self) -> Result<Vec<(String, i64)>, StoreError> {
        self.read(|tx| {
            tx.prepare("SELECT id, claim_generation FROM run WHERE state='running'")?
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect()
        })
    }

    /// Ends those claims now, unless a run was claimed again since.
    pub(crate) async fn expire_claims(
        &self,
        claims: Vec<(String, i64)>,
        now: i64,
    ) -> Result<(), StoreError> {
        self.write(move |tx| {
            for (run, generation) in &claims {
                tx.execute(
                    "UPDATE run SET claim_expiry=min(claim_expiry, ?3)
                     WHERE id=?1 AND claim_generation=?2 AND state='running'",
                    rusqlite::params![run, generation, now],
                )?;
            }
            Ok(())
        })
        .await
    }
}

/// Whether a claimed run may go on at its step, read just before a step reaches outside.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Pinned {
    /// The claim or the position no longer holds: the run is another's now.
    Stale,
    /// Its workflow is no longer enabled, or the version this run was pinned to is gone.
    Withdrawn,
    /// The persona its workflow runs as is paused.
    PersonaPaused,
    /// The owner asked to cancel the run.
    CancelRequested,
    Ready,
}

impl Store {
    /// Whether `run_id`, claimed by `owner` at `generation` until after `now` and standing at
    /// `node`/`iteration`, may go on now; see [`Pinned`]. A cancellation asked for comes first,
    /// then a withdrawn version, then a paused persona.
    pub(crate) fn pinned_at(
        &self,
        run_id: String,
        owner: String,
        generation: i64,
        node: String,
        iteration: i64,
        now: i64,
    ) -> Result<Pinned, StoreError> {
        self.read(move |tx| {
            let row: Option<(bool, bool, bool)> = tx
                .query_row(
                    "SELECT r.cancel_requested=1,
                       EXISTS(SELECT 1 FROM workflow w WHERE w.id=r.workflow_id AND w.state<>'invalid'
                         AND EXISTS(SELECT 1 FROM definition_version v WHERE v.target_kind='workflow'
                           AND v.target_id=w.id AND v.version=r.definition_version)),
                       EXISTS(SELECT 1 FROM workflow w JOIN persona p ON p.id=w.persona_id
                         WHERE w.id=r.workflow_id AND p.state='paused')
                     FROM run r WHERE r.id=?1 AND r.state='running' AND r.claim_owner=?2
                       AND r.claim_generation=?3 AND r.claim_expiry>?4 AND r.next_node=?5 AND r.iteration=?6",
                    rusqlite::params![run_id, owner, generation, now, node, iteration],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            Ok(match row {
                None => Pinned::Stale,
                Some((true, _, _)) => Pinned::CancelRequested,
                Some((_, false, _)) => Pinned::Withdrawn,
                Some((_, _, true)) => Pinned::PersonaPaused,
                Some(_) => Pinned::Ready,
            })
        })
    }
}
