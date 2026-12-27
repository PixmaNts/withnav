//! The retention purge: erase for good the detail of runs finished long enough ago, a few runs
//! per transaction, and keep the rows other guarantees rest on.
//!
//! A run is erased whole or not at all, with its mark in `run_erasure`, in one transaction that
//! checks again that it is still eligible. Content columns are blanked; the rows and their
//! identities stay. What each kept row still guarantees is listed in
//! docs/adr/0035-run-retention.md.
#![allow(clippy::disallowed_macros)]

use crate::ids::{sql_agent_call_recovery, sql_step_task_of, sql_workflow_failure};
use std::sync::Arc;

use assistant_core::definitions::blocks;
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::{Value, json};

use super::{Store, StoreError};
use crate::settings::Retention;

mod watch;
pub(crate) use watch::{ClockWatch, Suspension};

/// The key of the setting, beside the other page-editable settings.
const KEY: &str = "retention";
/// The most runs one transaction erases, so a claim renewal or an admission queued behind it
/// waits milliseconds.
pub(crate) const BATCH_RUNS: usize = 20;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// The setting as stored, with the revision a write must name (0 while it was never saved).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct StoredRetention {
    pub(crate) revision: u64,
    pub(crate) retention: Retention,
}

/// What the owner's screen shows: the setting, the last completed purge and how many runs lost
/// their detail so far.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct RetentionRecord {
    pub(crate) stored: StoredRetention,
    /// When the last purge completed (Unix milliseconds) and how many runs it erased.
    pub(crate) last: Option<(i64, u64)>,
    pub(crate) erased_runs: u64,
    /// Set while the machine's date is not believed and nothing is erased.
    pub(crate) suspension: Option<Suspension>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RetentionWrite {
    Applied,
    Stale,
    /// The setting would erase this many runs at once and the owner did not confirm that many.
    Unconfirmed(u64),
}

/// Run `r` ended before ?1 and nothing still needs its detail:
/// - its state is final and it was not erased already; its end is the one the purge saw when its
///   own is missing or was recorded with a wrong date;
/// - none of its effects is being sent, or has an unknown outcome the owner has not settled by
///   closing its incident (a missing incident counts as open); the same for an agent step's tool
///   calls, whose one incident per step and iteration is named after the first call in doubt;
/// - no card of it waits for an answer, and no run that called it goes on;
/// - no open task was created by it, owns it, or is the incident naming it as the failure that
///   invalidated its workflow.
///
/// The purge and the count the owner confirms both read this one condition.
const ELIGIBLE: &str = concat!(
    "COALESCE((SELECT s.seen_at FROM run_end_seen s WHERE s.run_id=r.id),
        r.finished_at) < ?1
    AND r.state IN (",
    sql_finished_run_states!(),
    ")
    AND NOT EXISTS (SELECT 1 FROM run_erasure x WHERE x.run_id=r.id)
    AND NOT EXISTS (SELECT 1 FROM effect e WHERE e.run_id=r.id AND (e.state='dispatching'
        OR (e.state='unknown' AND NOT EXISTS (SELECT 1 FROM task t
            WHERE t.id=e.incident_task_id AND t.state IN ('done','cancelled')))))
    AND NOT EXISTS (SELECT 1 FROM agent_call c WHERE c.run_id=r.id AND c.read_only=0
        AND (c.outcome IS NULL OR c.outcome='interrupted')
        AND NOT EXISTS (SELECT 1 FROM task t WHERE t.state IN ('done','cancelled')
            AND t.id=",
    sql_agent_call_recovery!(
        "r.id",
        "c.step_id",
        "(SELECT MIN(d.seq) FROM agent_call d WHERE d.run_id=r.id AND d.step_id=c.step_id
                    AND d.iteration=c.iteration AND d.read_only=0
                    AND (d.outcome IS NULL OR d.outcome='interrupted'))"
    ),
    "))
    AND NOT EXISTS (SELECT 1 FROM card c WHERE c.run_id=r.id AND c.state='pending')
    AND NOT EXISTS (SELECT 1 FROM nested_call n JOIN run p ON p.id=n.parent_run_id
        WHERE n.child_run_id=r.id
          AND p.state NOT IN (",
    sql_finished_run_states!(),
    "))
    AND NOT EXISTS (SELECT 1 FROM task t
        WHERE ",
    sql_step_task_of!("t.id", "r.id"),
    "
          AND t.state NOT IN ('done','failure','cancelled'))
    AND NOT EXISTS (SELECT 1 FROM task t
        WHERE t.id IN (r.owning_task_id, ",
    sql_workflow_failure!("r.workflow_id", "r.id"),
    ")
          AND t.state NOT IN ('done','failure','cancelled'))"
);

fn count(value: i64) -> rusqlite::Result<u64> {
    u64::try_from(value).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(0, value))
}

fn invalid_setting(message: &'static str) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, message.into())
}

/// The setting `tx` sees; the default when it was never saved. One that cannot be read is an
/// error, never the default: nothing is erased on a guess.
fn stored(tx: &Transaction<'_>) -> rusqlite::Result<StoredRetention> {
    let row: Option<(String, i64)> = tx
        .query_row(
            "SELECT value,revision FROM setting WHERE key=?1",
            [KEY],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((text, revision)) = row else {
        return Ok(StoredRetention {
            revision: 0,
            retention: Retention::default(),
        });
    };
    let value: Value =
        serde_json::from_str(&text).map_err(|_| invalid_setting("retention is not JSON"))?;
    let retention = value["enabled"]
        .as_bool()
        .zip(value["days"].as_u64())
        .map(|(enabled, days)| Retention { enabled, days })
        .filter(|retention| retention.is_valid())
        .ok_or_else(|| invalid_setting("retention is not a duration and a switch"))?;
    Ok(StoredRetention {
        revision: count(revision)?,
        retention,
    })
}

/// Runs that ended before this instant are old enough at `now`; `None` while the purge is off.
fn cutoff(retention: Retention, now: i64) -> Option<i64> {
    if !retention.enabled {
        return None;
    }
    let days = i64::try_from(retention.days).ok()?;
    Some(now.saturating_sub(days.checked_mul(DAY_MS)?))
}

fn eligible_count(tx: &Transaction<'_>, cutoff: i64) -> rusqlite::Result<u64> {
    count(tx.query_row(
        &format!("SELECT count(*) FROM run r WHERE {ELIGIBLE}"),
        [cutoff],
        |r| r.get(0),
    )?)
}

/// Erase run `id`'s detail if it is still eligible at `cutoff`; whether it was.
fn erase_run(tx: &Transaction<'_>, id: &str, cutoff: i64, now: i64) -> rusqlite::Result<bool> {
    let eligible: bool = tx.query_row(
        &format!("SELECT EXISTS(SELECT 1 FROM run r WHERE r.id=?2 AND {ELIGIBLE})"),
        params![cutoff, id],
        |r| r.get(0),
    )?;
    if !eligible {
        return Ok(false);
    }
    keep_usage(tx, id)?;
    tx.execute(
        "UPDATE node_result SET result=NULL,masked_input=NULL WHERE run_id=?1",
        [id],
    )?;
    // The declared outputs keep their values: they are the workflow's journal, kept as long as it
    // declares and not as long as its traces, and what a repeated call of the same request reads.
    tx.execute(
        "UPDATE effect SET arguments=NULL,outcome=NULL WHERE run_id=?1",
        [id],
    )?;
    // What a send in progress would have committed; none is left, and a settled one has none.
    tx.execute(
        "DELETE FROM effect_checkpoint WHERE effect_id IN (SELECT id FROM effect WHERE run_id=?1)",
        [id],
    )?;
    tx.execute(
        "INSERT INTO run_erasure(run_id,erased_at) VALUES (?1,?2)",
        params![id, now],
    )?;
    // An event is read by every run it started: its content goes with the last of them.
    for blank in [
        "UPDATE event SET payload=NULL",
        "UPDATE event_conflict SET original_content=NULL,conflicting_content=NULL",
    ] {
        tx.execute(
            &format!(
                "{blank} WHERE admission_id=(SELECT event_admission_id FROM run WHERE id=?1)
                 AND NOT EXISTS (SELECT 1 FROM run o
                    WHERE o.event_admission_id=(SELECT event_admission_id FROM run WHERE id=?1)
                      AND NOT EXISTS (SELECT 1 FROM run_erasure x WHERE x.run_id=o.id))"
            ),
            [id],
        )?;
    }
    Ok(true)
}

/// Copy the token counts of run `id`'s decision steps out of their results, into the columns
/// that stay. Only a `decide` step's result has the engine's own `usage`: the same name in a
/// tool's or a program's answer is content.
fn keep_usage(tx: &Transaction<'_>, id: &str) -> rusqlite::Result<()> {
    let definition: Option<String> = tx
        .query_row(
            "SELECT d.definition FROM definition_version d JOIN run r
               ON d.target_kind='workflow' AND d.target_id=r.workflow_id AND d.version=r.definition_version
             WHERE r.id=?1",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    let Some(definition) = definition.and_then(|d| serde_json::from_str::<Value>(&d).ok()) else {
        return Ok(());
    };
    let results = tx
        .prepare("SELECT node_id,iteration,result FROM node_result WHERE run_id=?1 AND result IS NOT NULL")?
        .query_map([id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (node, iteration, result) in results {
        let decides = blocks::locate(&definition["steps"], &node)
            .is_some_and(|located| located.step.get("decide").is_some());
        if !decides {
            continue;
        }
        let Ok(result) = serde_json::from_str::<Value>(&result) else {
            continue;
        };
        tx.execute(
            "UPDATE node_result SET input_tokens=COALESCE(input_tokens,?4),
                output_tokens=COALESCE(output_tokens,?5)
             WHERE run_id=?1 AND node_id=?2 AND iteration=?3",
            params![
                id,
                node,
                iteration,
                result["usage"]["input_tokens"].as_i64().filter(|n| *n >= 0),
                result["usage"]["output_tokens"]
                    .as_i64()
                    .filter(|n| *n >= 0),
            ],
        )?;
    }
    Ok(())
}

impl Store {
    pub(crate) fn retention(&self) -> Result<RetentionRecord, StoreError> {
        self.read(|tx| {
            let last: Option<(i64, i64)> = tx
                .query_row(
                    "SELECT finished_at,runs FROM retention_pass WHERE finished_at IS NOT NULL",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            Ok(RetentionRecord {
                stored: stored(tx)?,
                last: last
                    .map(|(at, runs)| Ok::<_, rusqlite::Error>((at, count(runs)?)))
                    .transpose()?,
                erased_runs: count(
                    tx.query_row("SELECT count(*) FROM run_erasure", [], |r| r.get(0))?,
                )?,
                suspension: watch::suspension(tx)?,
            })
        })
    }

    /// Save the setting at the revision the owner read. When it erases sooner than before, or
    /// starts erasing, the runs it would erase at once are counted and refused unless
    /// `confirmed` covers them: an owner agrees to a number he was shown.
    ///
    /// The setting counts its own revisions instead of moving `settings_revision`: that one
    /// guards the model catalogue, whose open screens would be told their document changed.
    pub(crate) async fn write_retention(
        &self,
        expected: u64,
        retention: Retention,
        confirmed: u64,
        actor: String,
        watch: Arc<ClockWatch>,
    ) -> Result<RetentionWrite, StoreError> {
        if !retention.is_valid() || actor.is_empty() {
            return Err(StoreError::Input("invalid retention"));
        }
        self.write(move |tx| {
            let now = watch.now()?;
            let current = stored(tx)?;
            if current.revision != expected {
                return Ok(RetentionWrite::Stale);
            }
            let sooner = !current.retention.enabled || retention.days < current.retention.days;
            if sooner && let Some(cutoff) = cutoff(retention, now) {
                let runs = eligible_count(tx, cutoff)?;
                if runs > confirmed {
                    return Ok(RetentionWrite::Unconfirmed(runs));
                }
            }
            let revision = i64::try_from(expected)
                .ok()
                .and_then(|revision| revision.checked_add(1))
                .ok_or(rusqlite::Error::InvalidQuery)?;
            let old: Option<String> = tx
                .query_row("SELECT value FROM setting WHERE key=?1", [KEY], |r| {
                    r.get(0)
                })
                .optional()?;
            let new = json!({"enabled": retention.enabled, "days": retention.days}).to_string();
            tx.execute(
                "INSERT INTO setting(key,value,revision) VALUES(?1,?2,?3)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value,revision=excluded.revision",
                params![KEY, new, revision],
            )?;
            tx.execute(
                "INSERT INTO settings_audit(revision,key,changed_at,actor,old_value,new_value)
                 VALUES(?1,?2,?3,?4,?5,?6)",
                params![revision, KEY, now, actor, old, new],
            )?;
            tx.execute(
                "INSERT INTO change_log(entity_type,revision,projection) VALUES('retention',?1,?2)",
                params![revision, json!({"keys": [KEY]}).to_string()],
            )?;
            Ok(RetentionWrite::Applied)
        })
        .await
    }

    /// Read the clock, date the ended runs that recorded no end, once each, and return the date
    /// a purge may count from: `None` while the machine's date is not believed.
    pub(crate) async fn date_ended_runs(
        &self,
        watch: Arc<ClockWatch>,
    ) -> Result<Option<i64>, StoreError> {
        self.write(move |tx| {
            let Some(now) = watch.observe(tx)? else {
                return Ok(None);
            };
            if stored(tx)?.retention.enabled {
                tx.execute(
                    concat!(
                        "INSERT INTO run_end_seen(run_id,seen_at)
                     SELECT id,?1 FROM run
                     WHERE state IN (",
                        sql_finished_run_states!(),
                        ")
                       AND finished_at IS NULL
                     ON CONFLICT(run_id) DO NOTHING"
                    ),
                    [now],
                )?;
            }
            Ok(Some(now))
        })
        .await
    }

    /// Record that the machine's clock was read; whether its date is believed.
    pub(crate) async fn observe_clock(&self, watch: Arc<ClockWatch>) -> Result<bool, StoreError> {
        self.write(move |tx| Ok(watch.observe(tx)?.is_some())).await
    }

    /// The owner confirms the date `seen` he was shown; `false`, and nothing changed, when the
    /// clock is no longer there.
    pub(crate) async fn confirm_clock(
        &self,
        seen: i64,
        watch: Arc<ClockWatch>,
    ) -> Result<bool, StoreError> {
        self.write(move |tx| watch.confirm(tx, seen)).await
    }

    /// The next runs to erase at `now` in id order, after run `after`. Read outside the writer,
    /// so going through every run never holds a claim renewal back; [`Store::erase_runs`] checks
    /// each again.
    /// How many runs `retention` would erase at `now`, as its save counts them.
    pub(crate) fn would_erase(&self, retention: Retention, now: i64) -> Result<u64, StoreError> {
        self.read(|tx| cutoff(retention, now).map_or(Ok(0), |cutoff| eligible_count(tx, cutoff)))
    }

    pub(crate) fn erasable_runs(
        &self,
        now: i64,
        after: Option<String>,
    ) -> Result<Vec<String>, StoreError> {
        self.read(|tx| {
            let Some(cutoff) = cutoff(stored(tx)?.retention, now) else {
                return Ok(Vec::new());
            };
            tx.prepare(&format!(
                "SELECT r.id FROM run r WHERE {ELIGIBLE} AND r.id > ?2 ORDER BY r.id LIMIT ?3"
            ))?
            .query_map(
                params![cutoff, after.unwrap_or_default(), BATCH_RUNS as i64],
                |r| r.get(0),
            )?
            .collect()
        })
    }

    /// Erase the runs of `batch` that are still eligible under the setting as it is now, in one
    /// transaction with the count of the purge under way. Returns how many were erased, `None`
    /// when the machine's date stopped being believed since the batch was chosen.
    pub(crate) async fn erase_runs(
        &self,
        batch: Vec<String>,
        watch: Arc<ClockWatch>,
    ) -> Result<Option<u64>, StoreError> {
        self.write(move |tx| {
            let Some(now) = watch.observe(tx)? else {
                return Ok(None);
            };
            let Some(cutoff) = cutoff(stored(tx)?.retention, now) else {
                return Ok(Some(0));
            };
            let mut erased = 0;
            for id in batch.iter().take(BATCH_RUNS) {
                erased += u64::from(erase_run(tx, id, cutoff, now)?);
            }
            tx.execute(
                "UPDATE retention_pass SET running_runs=running_runs+?1",
                [i64::try_from(erased).map_err(|_| rusqlite::Error::InvalidQuery)?],
            )?;
            Ok(Some(erased))
        })
        .await
    }

    /// Record that a purge looked at every run: its date and count, those of a purge interrupted
    /// before it included. Nothing is recorded while the purge is off or suspended.
    pub(crate) async fn finish_retention_pass(
        &self,
        watch: Arc<ClockWatch>,
    ) -> Result<(), StoreError> {
        self.write(move |tx| {
            let Some(now) = watch.observe(tx)? else {
                return Ok(());
            };
            if stored(tx)?.retention.enabled {
                tx.execute(
                    "UPDATE retention_pass SET finished_at=?1,runs=running_runs,running_runs=0",
                    [now],
                )?;
            }
            Ok(())
        })
        .await
    }
}

/// An engine.db whose date was last believed at `trusted_at`, with one finished run per
/// `(id, end)`.
#[cfg(test)]
pub(crate) fn home_with_ended_runs_for_test(
    path: &std::path::Path,
    trusted_at: i64,
    runs: &[(&str, i64)],
) {
    let db = super::open_writer(path).unwrap();
    db.execute_batch("INSERT INTO workflow(id,mode,state) VALUES ('w','parallel','enabled');")
        .unwrap();
    for (sequence, (id, end)) in runs.iter().enumerate() {
        db.execute(
            "INSERT INTO run(id,workflow_id,state,admission_sequence,finished_at,finished_sequence)
             VALUES (?1,'w','cancelled',?2,?3,?2)",
            params![id, sequence as i64 + 1, end],
        )
        .unwrap();
    }
    db.execute(
        "UPDATE retention_clock SET trusted_at=?1,trusted_sequence=?2",
        params![trusted_at, runs.len() as i64],
    )
    .unwrap();
}

#[cfg(test)]
mod tests;
