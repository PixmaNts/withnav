//! Schedules in local time and what runs after downtime.
//!
//! A daily schedule fires at a local wall time in the configured zone. On the day clocks go
//! forward, a wall time that does not exist fires when they change (the product specification:
//! "a 02:30 event on a day where 02:30 does not exist runs at 03:00"); on the day clocks go back,
//! a wall time that occurs twice fires once, at its first occurrence, so a daily job never runs
//! twice in a day.
//!
//! Catch-up: when the assistant comes back, the firings missed while it was down produce one run
//! by default (the 08:00 digest missed while the host was off from 06:00 to 10:00 runs once at
//! 10:00); a schedule may instead catch up every firing, or skip them.

use super::zone::{self, Resolved, Zone, ZoneError};
use ::time::{Date, OffsetDateTime, Time};
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CatchUp {
    /// One run for all missed firings, carrying the latest one.
    One,
    /// One run per missed firing.
    Every,
    /// No run; the schedule resumes at its next firing.
    Skip,
}

/// A schedule firing every day at a local wall time.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Daily {
    pub at: Time,
}

impl Daily {
    /// The instant the schedule fires on a local `day`.
    pub fn on(&self, day: Date, zone: &dyn Zone) -> Result<OffsetDateTime, ZoneError> {
        Ok(match zone::resolve(day.with_time(self.at), zone)? {
            Resolved::One(t) | Resolved::Twice(t, _) => t,
            Resolved::Skipped { next } => next,
        })
    }

    /// The firings strictly after `after`, in order. Endless; callers bound it by time. The
    /// firing on the local day before `after` is always earlier, so the walk starts on its day.
    pub fn firings_after<'a>(
        &'a self,
        after: OffsetDateTime,
        zone: &'a dyn Zone,
    ) -> impl Iterator<Item = Result<OffsetDateTime, ZoneError>> + 'a {
        let mut day = zone::to_local(after, zone).map(|t| t.date());
        let mut done = false;
        std::iter::from_fn(move || {
            while !done {
                let current = match day {
                    Ok(d) => d,
                    Err(e) => {
                        done = true;
                        return Some(Err(e));
                    }
                };
                day = current.next_day().ok_or(ZoneError::OutOfRange);
                match self.on(current, zone) {
                    Ok(t) if t <= after => continue,
                    Err(e) => {
                        done = true;
                        return Some(Err(e));
                    }
                    ok => return Some(ok),
                }
            }
            None
        })
    }

    /// The next firing strictly after `after`.
    pub fn next_after(
        &self,
        after: OffsetDateTime,
        zone: &dyn Zone,
    ) -> Result<OffsetDateTime, ZoneError> {
        self.firings_after(after, zone)
            .next()
            .unwrap_or(Err(ZoneError::OutOfRange))
    }
}

/// The runs to make at `now` for the firings that came due while the assistant was down.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CaughtUp {
    /// The firing each run carries, oldest first.
    pub runs: Vec<OffsetDateTime>,
    /// Every firing missed, run or not.
    pub missed: u64,
}

/// What to run at `now` when the assistant comes back, for `firings`, the firings after the last
/// handled instant (from `Daily::firings_after`): those up to and including `now` count as
/// missed. Only for resuming after downtime: on a live tick, a firing at `now` is simply due, and
/// `Skip` would drop it. The caller then records `now` as handled. `Every` keeps at most
/// `max_runs`, the most recent; `missed` still counts them all, so the caller can report what was
/// dropped.
pub fn catch_up(
    firings: impl Iterator<Item = Result<OffsetDateTime, ZoneError>>,
    now: OffsetDateTime,
    policy: CatchUp,
    max_runs: usize,
) -> Result<CaughtUp, ZoneError> {
    let keep = match policy {
        CatchUp::One => 1,
        CatchUp::Every => max_runs,
        CatchUp::Skip => 0,
    };
    let mut runs = VecDeque::new();
    let mut missed = 0u64;
    for firing in firings {
        let firing = firing?;
        if firing > now {
            break;
        }
        missed += 1;
        runs.push_back(firing);
        if runs.len() > keep {
            runs.pop_front();
        }
    }
    Ok(CaughtUp {
        runs: runs.into(),
        missed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::zone::PARIS;
    use ::time::format_description::well_known::Rfc3339;

    fn at(text: &str) -> OffsetDateTime {
        OffsetDateTime::parse(text, &Rfc3339).unwrap()
    }

    fn daily(h: u8, m: u8) -> Daily {
        Daily {
            at: Time::from_hms(h, m, 0).unwrap(),
        }
    }

    #[test]
    fn time_rules_schedule_dst_and_catch_up() {
        let firings = |schedule: Daily, from: &str, to: &str| -> Vec<OffsetDateTime> {
            let to = at(to);
            schedule
                .firings_after(at(from), &PARIS)
                .map(Result::unwrap)
                .take_while(|t| *t <= to)
                .collect()
        };
        // 02:30 does not exist on 2027-03-28: it fires when clocks change, 03:00 local. On
        // 2026-10-25 it exists twice and fires once, at the first.
        let night = daily(2, 30);
        assert_eq!(
            firings(night, "2027-03-27T00:00:00Z", "2027-03-29T12:00:00Z"),
            [
                at("2027-03-27T02:30:00+01:00"),
                at("2027-03-28T03:00:00+02:00"),
                at("2027-03-29T02:30:00+02:00"),
            ]
        );
        assert_eq!(
            firings(night, "2026-10-24T12:00:00Z", "2026-10-26T12:00:00Z"),
            [
                at("2026-10-25T02:30:00+02:00"),
                at("2026-10-26T02:30:00+01:00")
            ]
        );
        // Strictly after: a firing at exactly `after` is not repeated.
        let digest = daily(8, 0);
        let fired = at("2026-12-09T08:00:00+01:00");
        assert_eq!(
            digest.next_after(fired, &PARIS).unwrap(),
            at("2026-12-10T08:00:00+01:00")
        );
        assert_eq!(
            digest
                .next_after(at("2026-12-09T07:59:59+01:00"), &PARIS)
                .unwrap(),
            fired
        );

        // The product example: the 08:00 digest, host off from 06:00 to 10:00, runs once at 10:00.
        let last = at("2026-12-09T06:00:00+01:00");
        let now = at("2026-12-09T10:00:00+01:00");
        let run =
            |policy, max| catch_up(digest.firings_after(last, &PARIS), now, policy, max).unwrap();
        assert_eq!(
            run(CatchUp::One, 10),
            CaughtUp {
                runs: vec![fired],
                missed: 1
            }
        );
        assert_eq!(
            run(CatchUp::Skip, 10),
            CaughtUp {
                runs: vec![],
                missed: 1
            }
        );
        // Three days off across the autumn change: one run carrying the latest firing, every
        // firing, or the most recent two when `Every` is capped.
        let last = at("2026-10-23T09:00:00+02:00");
        let now = at("2026-10-26T09:00:00+01:00");
        let run =
            |policy, max| catch_up(digest.firings_after(last, &PARIS), now, policy, max).unwrap();
        let (sat, sun, mon) = (
            at("2026-10-24T08:00:00+02:00"),
            at("2026-10-25T08:00:00+01:00"),
            at("2026-10-26T08:00:00+01:00"),
        );
        assert_eq!(
            run(CatchUp::One, 10),
            CaughtUp {
                runs: vec![mon],
                missed: 3
            }
        );
        assert_eq!(
            run(CatchUp::Every, 10),
            CaughtUp {
                runs: vec![sat, sun, mon],
                missed: 3
            }
        );
        assert_eq!(
            run(CatchUp::Every, 2),
            CaughtUp {
                runs: vec![sun, mon],
                missed: 3
            }
        );
        assert!(run(CatchUp::Skip, 10).runs.is_empty());
        // A firing at exactly `now` is included; `Every` with no room keeps none but counts them.
        let resumed =
            catch_up(digest.firings_after(last, &PARIS), mon, CatchUp::Every, 10).unwrap();
        assert_eq!(
            resumed,
            CaughtUp {
                runs: vec![sat, sun, mon],
                missed: 3
            }
        );
        assert_eq!(
            run(CatchUp::Every, 0),
            CaughtUp {
                runs: vec![],
                missed: 3
            }
        );
        // Nothing missed.
        let quiet = catch_up(digest.firings_after(now, &PARIS), now, CatchUp::Every, 10).unwrap();
        assert_eq!(
            quiet,
            CaughtUp {
                runs: vec![],
                missed: 0
            }
        );
        // Before the zone's rules, nothing is guessed.
        let early = at("1995-06-01T12:00:00Z");
        assert_eq!(digest.next_after(early, &PARIS), Err(ZoneError::NoRule));
    }
}
