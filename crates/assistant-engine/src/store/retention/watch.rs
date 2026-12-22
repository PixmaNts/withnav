//! Whether the machine's date can be believed before anything is erased by age.
//!
//! A machine with a dead battery boots with a wrong date until NTP answers; a year ahead, every
//! run would look old enough and be erased for good. The last instant known to be right is kept
//! in the database and advanced while the engine runs. A date that moved from it by more than
//! the time that can have passed suspends the purge: nothing is dated, nothing is erased.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use rusqlite::{Transaction, params};

use super::DAY_MS;
use crate::ports::clock::Clock;

const HOUR_MS: i64 = 60 * 60 * 1000;
/// How long the machine may have been off, or asleep, beyond the running time measured: a
/// weekend.
const OFF_MS: i64 = 3 * DAY_MS;
/// How far back a clock may be corrected without doubting it.
const BACK_MS: i64 = HOUR_MS;
/// Running time after which a date that stayed consistent is believed again.
const STEADY_MS: i64 = DAY_MS;

/// The engine's clock with the monotonic instant it was last read at by this process.
pub(crate) struct ClockWatch {
    clock: Arc<dyn Clock>,
    last: Mutex<Option<Instant>>,
}

/// A suspended purge as the owner's screen shows it, in Unix milliseconds of the machine's date.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Suspension {
    /// The date the machine gave when it stopped being believed.
    pub(crate) since: i64,
    /// The last date believed.
    pub(crate) trusted_at: i64,
}

struct Stored {
    trusted_at: Option<i64>,
    trusted_sequence: i64,
    suspended_at: Option<i64>,
    observed_at: i64,
    steady_ms: i64,
}

impl ClockWatch {
    pub(crate) fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            clock,
            last: Mutex::new(None),
        }
    }

    pub(super) fn now(&self) -> rusqlite::Result<i64> {
        crate::run::clock_ms(self.clock.as_ref()).map_err(|_| rusqlite::Error::InvalidQuery)
    }

    /// Running time since the last reading by this process, 0 at its first. Read in a
    /// transaction that then rolls back, the time is lost: the next reading allows less, never
    /// more.
    fn elapsed_ms(&self) -> i64 {
        let now = self.clock.monotonic_now();
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        let elapsed = last.map_or(0, |last| now.saturating_duration_since(last).as_millis());
        *last = Some(now);
        i64::try_from(elapsed).unwrap_or(i64::MAX)
    }

    /// Read the clock in `tx` and record it: the date when it is believed, `None` while the
    /// purge is suspended. Every transaction that dates or erases a run asks this first.
    pub(super) fn observe(&self, tx: &Transaction<'_>) -> rusqlite::Result<Option<i64>> {
        let now = self.now()?;
        let elapsed = self.elapsed_ms();
        let stored = read(tx)?;
        let follows = |from: i64| {
            now >= from.saturating_sub(BACK_MS)
                && now <= from.saturating_add(elapsed).saturating_add(OFF_MS)
        };
        if stored.suspended_at.is_some() {
            let steady = if follows(stored.observed_at) {
                stored.steady_ms.saturating_add(elapsed)
            } else {
                0
            };
            if steady >= STEADY_MS {
                trust(tx, &stored, now)?;
                return Ok(Some(now));
            }
            tx.execute(
                "UPDATE retention_clock SET observed_at=?1,steady_ms=?2",
                params![now, steady],
            )?;
            return Ok(None);
        }
        if stored.trusted_at.is_some_and(|trusted| !follows(trusted)) {
            tx.execute(
                "UPDATE retention_clock SET suspended_at=?1,observed_at=?1,steady_ms=0",
                [now],
            )?;
            return Ok(None);
        }
        trust(tx, &stored, now)?;
        Ok(Some(now))
    }

    /// The owner says the date `seen` he was shown is right: believed from now on, unless the
    /// clock is no longer there. Whether the purge may go on.
    pub(super) fn confirm(&self, tx: &Transaction<'_>, seen: i64) -> rusqlite::Result<bool> {
        if self.observe(tx)?.is_some() {
            return Ok(true);
        }
        let now = self.now()?;
        if now.abs_diff(seen) > HOUR_MS.unsigned_abs() {
            return Ok(false);
        }
        trust(tx, &read(tx)?, now)?;
        Ok(true)
    }
}

fn read(tx: &Transaction<'_>) -> rusqlite::Result<Stored> {
    tx.query_row(
        "SELECT trusted_at,trusted_sequence,suspended_at,observed_at,steady_ms FROM retention_clock",
        [],
        |r| {
            Ok(Stored {
                trusted_at: r.get(0)?,
                trusted_sequence: r.get(1)?,
                suspended_at: r.get(2)?,
                observed_at: r.get::<_, Option<i64>>(3)?.unwrap_or_default(),
                steady_ms: r.get(4)?,
            })
        },
    )
}

pub(super) fn suspension(tx: &Transaction<'_>) -> rusqlite::Result<Option<Suspension>> {
    let stored = read(tx)?;
    Ok(stored
        .suspended_at
        .zip(stored.trusted_at)
        .map(|(since, trusted_at)| Suspension { since, trusted_at }))
}

/// Believe `now`. The runs that ended since the last date believed recorded their end with a
/// clock that may have been wrong: every one of them after a suspension, otherwise those whose
/// end lies outside the interval. They are dated now, so a run ended while the machine believed
/// it was 2020 is not taken for an old one.
fn trust(tx: &Transaction<'_>, stored: &Stored, now: i64) -> rusqlite::Result<()> {
    if let Some(trusted) = stored.trusted_at {
        tx.execute(
            "INSERT INTO run_end_seen(run_id,seen_at)
             SELECT id,?1 FROM run WHERE finished_sequence>?2
                AND (?3 OR finished_at NOT BETWEEN ?4 AND ?5)
             ON CONFLICT(run_id) DO NOTHING",
            params![
                now,
                stored.trusted_sequence,
                stored.suspended_at.is_some(),
                trusted.saturating_sub(BACK_MS),
                now.saturating_add(BACK_MS)
            ],
        )?;
    }
    // A small correction backwards does not move the instant back, so repeated ones cannot add up.
    let trusted = match (stored.suspended_at, stored.trusted_at) {
        (None, Some(trusted)) => trusted.max(now),
        _ => now,
    };
    tx.execute(
        "UPDATE retention_clock SET trusted_at=?1,suspended_at=NULL,observed_at=NULL,steady_ms=0,
            trusted_sequence=COALESCE((SELECT MAX(finished_sequence) FROM run
                WHERE finished_sequence IS NOT NULL),0)",
        [trusted],
    )?;
    Ok(())
}
