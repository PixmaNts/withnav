//! Recurring schedules in classic five-field cron syntax, read in a zone's local time.
//!
//! `minute hour day-of-month month day-of-week`, numbers only: lists (`1,15`), ranges (`9-17`),
//! steps (`*/5`, `0-30/10`) and `*`. Day-of-week is 0-6 from Sunday, and 7 is Sunday too. As in
//! every cron, a day must match both day fields when one of them starts with `*`, a step such as
//! `*/2` included, and either one otherwise. The finest step is one minute: there is no seconds
//! field, and `@hourly`-style macros, names (`mon`) and `L`/`?`/`#` are refused rather than guessed.
//!
//! Daylight saving, in a zone that has it (the same rules as [`super::schedule::Daily`] and the
//! product specification: a 02:30 event on a day where 02:30 does not exist runs at 03:00):
//! - a wall time that does not exist when clocks go forward fires at the instant they change,
//!   once: `30 2 * * *` fires at 03:00, and so do all of `*/5 2 * * *`, folded into that one
//!   instant, which a real 03:00 match shares. Nothing is skipped and nothing fires twice.
//! - a wall time that occurs twice when clocks go back fires once, at its first occurrence,
//!   unless the expression matches every hour of the day (`*/5 * * * *`, `0 * * * *`): such a
//!   schedule counts elapsed time, so it fires on both passes and never leaves a hole an hour
//!   long.
//!
//! Occurrences are instants one minute or more apart: a schedule never fires twice in a minute.

use std::collections::VecDeque;
use std::fmt;

use ::time::{Date, Duration, OffsetDateTime, Time};

use super::schedule::CatchUp;
use super::zone::{self, Resolved, Zone, ZoneError};

/// The most occurrences one catch-up admits. A schedule that missed more than this runs once
/// (carrying the latest occurrence) whatever its policy, so a long stop never floods the runs.
pub const MAX_CATCH_UP: usize = 24;

/// An occurrence this close behind the scan that finds it is on time, not missed: the worker
/// wakes at each instant, and a scan may be a few seconds behind it.
pub(crate) const ON_TIME: Duration = Duration::minutes(2);

/// Days walked before a schedule is taken to never fire: past the longest gap between two
/// matches of any usual expression, which is 29 February between 2096 and 2104. A step that leaves
/// one date for one weekday (`0 0 */31 2 1`) can wait longer: it is taken to never fire then.
const MAX_WALK_DAYS: u32 = 366 * 9;

/// Why an expression, a zone name or a policy is refused.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CronError {
    /// Not five fields.
    Fields(usize),
    /// A field the syntax does not accept, with what is wrong.
    Field {
        name: &'static str,
        text: String,
        reason: &'static str,
    },
    /// Every day the expression names is a date that does not exist (`0 0 31 2 *`).
    Never,
    /// A zone this build has no rules for.
    Zone(String),
    /// A policy other than `once`, `all` or `skip`.
    Policy(String),
}

impl fmt::Display for CronError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Fields(n) => write!(
                f,
                "expected 5 fields (minute hour day-of-month month day-of-week), found {n}; the finest step is one minute, so there is no seconds field"
            ),
            Self::Field { name, text, reason } => write!(f, "{name} {text:?}: {reason}"),
            Self::Never => f.write_str(
                "the day-of-month and month name only dates that do not exist, such as 31 February",
            ),
            Self::Zone(zone) => write!(
                f,
                "unknown time zone {zone:?}; use an IANA name under a region such as Europe/Paris, or UTC"
            ),
            Self::Policy(policy) => {
                write!(f, "unknown catch-up {policy:?}; expected once, all or skip")
            }
        }
    }
}

impl std::error::Error for CronError {}

/// The rules of zone `name`, if this build has them.
#[must_use]
pub fn named_zone(name: &str) -> Option<&'static dyn Zone> {
    zone::named_zone(name).map(|(_, rules)| rules)
}

/// One field's accepted values, as bits.
struct Field {
    mask: u64,
    /// Written with a leading `*`, a step included: a day must then match both day fields.
    star: bool,
}

fn number(text: &str) -> Option<u8> {
    (!text.is_empty() && text.len() <= 2 && text.bytes().all(|b| b.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

fn parse_field(name: &'static str, text: &str, min: u8, max: u8) -> Result<Field, CronError> {
    let refuse = |reason| CronError::Field {
        name,
        text: text.to_owned(),
        reason,
    };
    let mut mask = 0u64;
    for item in text.split(',') {
        let (range, step) = match item.split_once('/') {
            Some((range, step)) => (range, Some(step)),
            None => (item, None),
        };
        let step = match step {
            None => 1,
            Some(step) => number(step)
                .filter(|step| (1..=max - min + 1).contains(step))
                .ok_or_else(|| refuse("a step is a number from 1 to the size of the field"))?,
        };
        let (low, high) = if range == "*" {
            (min, max)
        } else if let Some((low, high)) = range.split_once('-') {
            match (number(low), number(high)) {
                (Some(low), Some(high)) => (low, high),
                _ => return Err(refuse("a range is two numbers, such as 9-17")),
            }
        } else if let Some(value) = number(range) {
            if item.contains('/') {
                return Err(refuse("a step needs * or a range, such as */5 or 0-30/10"));
            }
            (value, value)
        } else {
            return Err(refuse(
                "numbers, ranges, lists and steps only (no names, macros or L ? #)",
            ));
        };
        if low < min || high > max || low > high {
            return Err(refuse("a value outside the field's range"));
        }
        let mut value = low;
        while value <= high {
            mask |= 1 << value;
            value += step;
        }
    }
    Ok(Field {
        mask,
        star: text.starts_with('*'),
    })
}

/// A parsed five-field expression.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Cron {
    /// The fields as written, for display.
    fields: [String; 5],
    minutes: u64,
    hours: u64,
    days: u64,
    months: u64,
    weekdays: u64,
    day_star: bool,
    weekday_star: bool,
}

impl Cron {
    /// Parses `expression`: five fields separated by blanks.
    ///
    /// # Errors
    /// [`CronError`] naming the field and what is wrong with it.
    pub fn parse(expression: &str) -> Result<Self, CronError> {
        let fields: Vec<&str> = expression.split_whitespace().collect();
        let [minute, hour, day, month, weekday] = fields[..] else {
            return Err(CronError::Fields(fields.len()));
        };
        let minutes = parse_field("minute", minute, 0, 59)?;
        let hours = parse_field("hour", hour, 0, 23)?;
        let days = parse_field("day-of-month", day, 1, 31)?;
        let months = parse_field("month", month, 1, 12)?;
        let weekdays = parse_field("day-of-week", weekday, 0, 7)?;
        // Seven is Sunday as well as zero.
        let weekday_mask = (weekdays.mask & 0x7f) | ((weekdays.mask >> 7) & 1);
        let cron = Self {
            fields: [minute, hour, day, month, weekday].map(str::to_owned),
            minutes: minutes.mask,
            hours: hours.mask,
            days: days.mask,
            months: months.mask,
            weekdays: weekday_mask,
            day_star: days.star,
            weekday_star: weekdays.star,
        };
        if !cron.names_a_real_date() {
            return Err(CronError::Never);
        }
        Ok(cron)
    }

    /// The five fields as written.
    #[must_use]
    pub fn fields(&self) -> &[String; 5] {
        &self.fields
    }

    /// The expression with single blanks between its fields.
    #[must_use]
    pub fn text(&self) -> String {
        self.fields.join(" ")
    }

    /// Whether some month named has a day named: `0 0 31 2 *` has none. Only a day-of-month
    /// restriction can fail, since a day-of-week that restricts always finds a day.
    fn names_a_real_date(&self) -> bool {
        if !self.weekday_star || self.day_star {
            return true;
        }
        (1..=12u8)
            .filter(|month| self.months >> month & 1 == 1)
            .any(|month| {
                let longest = match month {
                    2 => 29,
                    4 | 6 | 9 | 11 => 30,
                    _ => 31,
                };
                (1..=longest).any(|day| self.days >> day & 1 == 1)
            })
    }

    fn matches_day(&self, day: Date) -> bool {
        if self.months >> u8::from(day.month()) & 1 == 0 {
            return false;
        }
        let in_month = self.days >> day.day() & 1 == 1;
        let in_week = self.weekdays >> day.weekday().number_days_from_sunday() & 1 == 1;
        if self.day_star || self.weekday_star {
            in_month && in_week
        } else {
            in_month || in_week
        }
    }

    /// Whether the expression matches every hour of the day, so it counts elapsed time.
    fn every_hour(&self) -> bool {
        self.hours == (1 << 24) - 1
    }

    /// The instants of `day` (a local date), oldest first, each once.
    fn instants_on(&self, day: Date, zone: &dyn Zone) -> Result<Vec<OffsetDateTime>, ZoneError> {
        if !self.matches_day(day) {
            return Ok(Vec::new());
        }
        let elapsed_time = self.every_hour();
        let mut instants = Vec::new();
        for hour in (0..24u8).filter(|hour| self.hours >> hour & 1 == 1) {
            for minute in (0..60u8).filter(|minute| self.minutes >> minute & 1 == 1) {
                let time = Time::from_hms(hour, minute, 0).map_err(|_| ZoneError::OutOfRange)?;
                match zone::resolve(day.with_time(time), zone)? {
                    Resolved::One(at) | Resolved::Skipped { next: at } => instants.push(at),
                    Resolved::Twice(first, second) => {
                        instants.push(first);
                        if elapsed_time {
                            instants.push(second);
                        }
                    }
                }
            }
        }
        instants.sort_unstable();
        instants.dedup();
        Ok(instants)
    }

    /// The occurrences strictly after `after`, in order, each instant once. Endless; callers
    /// bound it by time. Ends (without error) when none comes within nine years.
    #[must_use]
    pub fn firings_after<'a>(&'a self, after: OffsetDateTime, zone: &'a dyn Zone) -> Firings<'a> {
        let start = zone::to_local(after, zone).map(|local| local.date());
        Firings {
            cron: self,
            zone,
            after,
            day: start.as_ref().ok().copied(),
            failed: start.err(),
            pending: VecDeque::new(),
            last: None,
            walked: 0,
        }
    }

    /// The next occurrence strictly after `after`, if one comes within nine years.
    ///
    /// # Errors
    /// [`ZoneError`] when the zone has no rule for the dates walked.
    pub fn next_after(
        &self,
        after: OffsetDateTime,
        zone: &dyn Zone,
    ) -> Result<Option<OffsetDateTime>, ZoneError> {
        self.firings_after(after, zone).next().transpose()
    }

    /// The latest occurrence at or before `at`, if one came within nine years before it.
    ///
    /// # Errors
    /// [`ZoneError`] when the zone has no rule for the dates walked.
    pub(crate) fn last_at_or_before(
        &self,
        at: OffsetDateTime,
        zone: &dyn Zone,
    ) -> Result<Option<OffsetDateTime>, ZoneError> {
        let mut day = Some(zone::to_local(at, zone)?.date());
        for _ in 0..MAX_WALK_DAYS {
            let Some(current) = day else { break };
            let latest = self
                .instants_on(current, zone)?
                .into_iter()
                .rfind(|instant| *instant <= at);
            if latest.is_some() {
                return Ok(latest);
            }
            day = current.previous_day();
        }
        Ok(None)
    }

    /// What to run at `cutoff` for the occurrences after `since`, the last instant already
    /// handled (admitted, or decided on): see [`Due`].
    ///
    /// # Errors
    /// [`ZoneError`] when the zone has no rule for the dates walked.
    pub fn due(
        &self,
        zone: &dyn Zone,
        since: OffsetDateTime,
        cutoff: OffsetDateTime,
        policy: CatchUp,
    ) -> Result<Due, ZoneError> {
        let mut window = Vec::new();
        for firing in self.firings_after(since, zone) {
            let firing = firing?;
            if firing > cutoff {
                break;
            }
            window.push(firing);
            if window.len() > MAX_CATCH_UP {
                break;
            }
        }
        let Some(&seen_last) = window.last() else {
            return Ok(Due::default());
        };
        let overflow = window.len() > MAX_CATCH_UP;
        let newest = if overflow {
            self.last_at_or_before(cutoff, zone)?.unwrap_or(seen_last)
        } else {
            seen_last
        };
        let on_time = cutoff - newest <= ON_TIME;
        let runs = if window.len() == 1 && on_time {
            vec![newest]
        } else {
            match policy {
                CatchUp::Skip if on_time => vec![newest],
                CatchUp::Skip => Vec::new(),
                CatchUp::One => vec![newest],
                CatchUp::Every if overflow => vec![newest],
                CatchUp::Every => window.clone(),
            }
        };
        Ok(Due {
            runs,
            missed: window.len(),
            overflow,
        })
    }
}

/// The occurrences after a given instant. See [`Cron::firings_after`].
pub struct Firings<'a> {
    cron: &'a Cron,
    zone: &'a dyn Zone,
    after: OffsetDateTime,
    day: Option<Date>,
    failed: Option<ZoneError>,
    pending: VecDeque<OffsetDateTime>,
    last: Option<OffsetDateTime>,
    walked: u32,
}

impl Iterator for Firings<'_> {
    type Item = Result<OffsetDateTime, ZoneError>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            while let Some(instant) = self.pending.pop_front() {
                if instant > self.after && self.last.is_none_or(|last| instant > last) {
                    self.last = Some(instant);
                    return Some(Ok(instant));
                }
            }
            if let Some(error) = self.failed.take() {
                self.day = None;
                return Some(Err(error));
            }
            let day = self.day?;
            if self.walked >= MAX_WALK_DAYS {
                self.day = None;
                return None;
            }
            self.walked += 1;
            self.day = day.next_day();
            match self.cron.instants_on(day, self.zone) {
                Ok(instants) => self.pending.extend(instants),
                Err(error) => self.failed = Some(error),
            }
        }
    }
}

/// What a scan admits for one schedule.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Due {
    /// The occurrences to admit, oldest first.
    pub runs: Vec<OffsetDateTime>,
    /// The occurrences found since the last one handled, at most `MAX_CATCH_UP + 1`.
    pub missed: usize,
    /// More than [`MAX_CATCH_UP`] came due: the policy gave way to one run of the latest.
    pub overflow: bool,
}

/// A validated schedule: the expression, its zone and what to do about the occurrences missed
/// while the host was off.
#[derive(Clone, Debug)]
pub struct Schedule {
    pub cron: Cron,
    /// The zone's name as the definition writes it.
    pub timezone: &'static str,
    pub zone: &'static dyn Zone,
    pub catch_up: CatchUp,
}

/// The policy's name in a definition.
#[must_use]
pub fn policy_name(policy: CatchUp) -> &'static str {
    match policy {
        CatchUp::One => "once",
        CatchUp::Every => "all",
        CatchUp::Skip => "skip",
    }
}

impl Schedule {
    /// Reads a subscription's three keys; `catch_up` defaults to `once`, the product's default.
    ///
    /// # Errors
    /// [`CronError`] for an expression, a zone or a policy this build does not accept.
    pub fn parse(
        expression: &str,
        timezone: &str,
        catch_up: Option<&str>,
    ) -> Result<Self, CronError> {
        let cron = Cron::parse(expression)?;
        let (timezone, zone) =
            zone::named_zone(timezone).ok_or_else(|| CronError::Zone(timezone.to_owned()))?;
        let catch_up = match catch_up {
            None | Some("once") => CatchUp::One,
            Some("all") => CatchUp::Every,
            Some("skip") => CatchUp::Skip,
            Some(other) => return Err(CronError::Policy(other.to_owned())),
        };
        Ok(Self {
            cron,
            timezone,
            zone,
            catch_up,
        })
    }
}

/// `at` as RFC 3339 in UTC to the second, `2026-12-15T13:00:00Z`: the stable form an
/// occurrence is named by. Every instant of a schedule is a whole minute.
#[must_use]
pub fn occurrence_text(at: OffsetDateTime) -> String {
    let at = at.to_offset(::time::UtcOffset::UTC);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        at.year(),
        u8::from(at.month()),
        at.day(),
        at.hour(),
        at.minute(),
        at.second()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A zone that never changes offset, so a test reads the expression alone.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    struct Utc;

    impl Zone for Utc {
        fn offset_at(&self, _: OffsetDateTime) -> Option<::time::UtcOffset> {
            Some(::time::UtcOffset::UTC)
        }
    }

    use crate::time::schedule::CatchUp;
    use crate::time::zone::Zone;
    use ::time::{Duration, OffsetDateTime};

    use crate::time::zone::PARIS;
    use ::time::format_description::well_known::Rfc3339;

    fn at(text: &str) -> OffsetDateTime {
        OffsetDateTime::parse(text, &Rfc3339).unwrap()
    }

    #[test]
    fn bundled_zones_preserve_wall_clock_rules() {
        for (name, cron, from, expected) in [
            (
                "Asia/Kolkata",
                "0 9 * * *",
                "2026-01-01T00:00:00Z",
                "2026-01-01T03:30:00Z",
            ),
            (
                "Australia/Lord_Howe",
                "15 2 * * *",
                "2026-10-03T00:00:00Z",
                "2026-10-03T15:30:00Z",
            ),
            (
                "America/New_York",
                "30 2 * * *",
                "2026-03-08T00:00:00Z",
                "2026-03-08T07:00:00Z",
            ),
            (
                "America/New_York",
                "30 1 * * *",
                "2026-11-01T00:00:00Z",
                "2026-11-01T05:30:00Z",
            ),
            (
                "Pacific/Apia",
                "0 12 * * *",
                "2011-12-30T00:00:00Z",
                "2011-12-30T10:00:00Z",
            ),
            (
                "Africa/Abidjan",
                "0 9 * * *",
                "2026-01-01T00:00:00Z",
                "2026-01-01T09:00:00Z",
            ),
        ] {
            let schedule = Schedule::parse(cron, name, None).unwrap();
            assert_eq!(
                schedule.cron.next_after(at(from), schedule.zone).unwrap(),
                Some(at(expected)),
                "{name}"
            );
        }
    }

    #[test]
    fn previous_zones_keep_hourly_occurrences_from_2020_through_2040() {
        let cron = Cron::parse("0 * * * *").unwrap();
        let start = at("2020-01-01T00:00:00Z");
        let end = at("2041-01-01T00:00:00Z");
        for (name, old) in [("Europe/Paris", &PARIS as &dyn Zone), ("UTC", &Utc)] {
            let occurrences = |zone| {
                cron.firings_after(start, zone)
                    .map(Result::unwrap)
                    .take_while(|instant| *instant < end)
                    .collect::<Vec<_>>()
            };
            assert_eq!(occurrences(named_zone(name).unwrap()), occurrences(old));
        }
    }

    // A name the tz database keeps as a link inside an accepted region is a zone like any other
    // and stays as written: an approved definition is never rewritten. Links outside those
    // regions are refused.
    #[test]
    fn a_link_is_accepted_as_written_only_inside_an_accepted_region() {
        for (link, target) in [
            ("Asia/Calcutta", "Asia/Kolkata"),
            ("Europe/Kiev", "Europe/Kyiv"),
            ("America/Buenos_Aires", "America/Argentina/Buenos_Aires"),
        ] {
            let schedule = Schedule::parse("0 9 * * *", link, None).unwrap();
            assert_eq!(schedule.timezone, link);
            let from = at("2026-01-01T00:00:00Z");
            assert_eq!(
                schedule.cron.next_after(from, schedule.zone).unwrap(),
                schedule
                    .cron
                    .next_after(from, named_zone(target).unwrap())
                    .unwrap(),
                "{link}"
            );
        }
        for name in [
            "US/Eastern",
            "GMT",
            "Canada/Eastern",
            "Factory",
            "Etc/Unknown",
        ] {
            let error = Schedule::parse("0 9 * * *", name, None).unwrap_err();
            assert_eq!(
                error.to_string(),
                format!(
                    "unknown time zone {name:?}; use an IANA name under a region such as Europe/Paris, or UTC"
                )
            );
        }
    }

    fn texts(cron: &str, zone: &dyn Zone, from: &str, to: &str) -> Vec<String> {
        let to = at(to);
        Cron::parse(cron)
            .unwrap()
            .firings_after(at(from), zone)
            .map(Result::unwrap)
            .take_while(|instant| *instant <= to)
            .map(occurrence_text)
            .collect()
    }

    #[test]
    fn the_three_basic_schedules_give_their_instants() {
        assert_eq!(
            texts(
                "*/5 * * * *",
                &Utc,
                "2026-12-15T10:02:00Z",
                "2026-12-15T10:20:00Z"
            ),
            [
                "2026-12-15T10:05:00Z",
                "2026-12-15T10:10:00Z",
                "2026-12-15T10:15:00Z",
                "2026-12-15T10:20:00Z"
            ]
        );
        assert_eq!(
            texts(
                "0 * * * *",
                &Utc,
                "2026-12-15T10:00:00Z",
                "2026-12-15T13:30:00Z"
            ),
            [
                "2026-12-15T11:00:00Z",
                "2026-12-15T12:00:00Z",
                "2026-12-15T13:00:00Z"
            ]
        );
        // 14:00 in Paris is 13:00 UTC in winter and 12:00 UTC in summer.
        assert_eq!(
            texts(
                "0 14 * * *",
                &PARIS,
                "2026-12-14T00:00:00Z",
                "2026-12-16T00:00:00Z"
            ),
            ["2026-12-14T13:00:00Z", "2026-12-15T13:00:00Z"]
        );
        assert_eq!(
            texts(
                "0 14 * * *",
                &PARIS,
                "2026-07-01T00:00:00Z",
                "2026-07-02T23:00:00Z"
            ),
            ["2026-07-01T12:00:00Z", "2026-07-02T12:00:00Z"]
        );
    }

    #[test]
    fn an_occurrence_at_the_instant_asked_from_is_not_repeated() {
        let cron = Cron::parse("0 14 * * *").unwrap();
        let fired = at("2026-12-15T14:00:00+01:00");
        assert_eq!(
            cron.next_after(fired, &PARIS).unwrap(),
            Some(at("2026-12-16T14:00:00+01:00"))
        );
        assert_eq!(
            cron.next_after(fired - Duration::seconds(1), &PARIS)
                .unwrap(),
            Some(fired)
        );
    }

    #[test]
    fn lists_ranges_steps_and_both_day_fields() {
        // Weekdays 9 to 17 on the hour, 2026-12-14 being a Monday.
        assert_eq!(
            texts(
                "0 9-10,17 * * 1-5",
                &Utc,
                "2026-12-11T18:00:00Z",
                "2026-12-14T18:00:00Z"
            ),
            [
                "2026-12-14T09:00:00Z",
                "2026-12-14T10:00:00Z",
                "2026-12-14T17:00:00Z"
            ]
        );
        // The 13th or a Friday: either day field matches.
        assert_eq!(
            texts(
                "0 0 13 * 5",
                &Utc,
                "2026-12-01T00:00:00Z",
                "2026-12-31T00:00:00Z"
            ),
            [
                "2026-12-04T00:00:00Z",
                "2026-12-11T00:00:00Z",
                "2026-12-13T00:00:00Z",
                "2026-12-18T00:00:00Z",
                "2026-12-25T00:00:00Z"
            ]
        );
        // `*/2` on a day field keeps its step: until 26 December 2026 it was read as `*`, and
        // `0 8 */2 * *` fired every day. 2026-12-28 is a Monday.
        assert_eq!(
            texts(
                "0 8 */2 * *",
                &Utc,
                "2026-12-28T00:00:00Z",
                "2027-01-07T00:00:00Z"
            ),
            [
                "2026-12-29T08:00:00Z",
                "2026-12-31T08:00:00Z",
                "2027-01-01T08:00:00Z",
                "2027-01-03T08:00:00Z",
                "2027-01-05T08:00:00Z"
            ]
        );
        assert_eq!(
            texts(
                "0 8 * * */2",
                &Utc,
                "2026-12-28T00:00:00Z",
                "2027-01-07T00:00:00Z"
            ),
            [
                "2026-12-29T08:00:00Z",
                "2026-12-31T08:00:00Z",
                "2027-01-02T08:00:00Z",
                "2027-01-03T08:00:00Z",
                "2027-01-05T08:00:00Z"
            ]
        );
        assert_eq!(
            texts(
                "0 8 */2 * 1-5",
                &Utc,
                "2026-12-28T00:00:00Z",
                "2027-01-07T00:00:00Z"
            ),
            [
                "2026-12-29T08:00:00Z",
                "2026-12-31T08:00:00Z",
                "2027-01-01T08:00:00Z",
                "2027-01-05T08:00:00Z"
            ]
        );
        // 0 and 7 are both Sunday.
        assert_eq!(
            texts(
                "0 0 * * 7",
                &Utc,
                "2026-12-01T00:00:00Z",
                "2026-12-14T00:00:00Z"
            ),
            ["2026-12-06T00:00:00Z", "2026-12-13T00:00:00Z"]
        );
        // A step restarts with each hour.
        assert_eq!(
            texts(
                "*/25 8 * * *",
                &Utc,
                "2026-12-14T00:00:00Z",
                "2026-12-14T23:00:00Z"
            ),
            [
                "2026-12-14T08:00:00Z",
                "2026-12-14T08:25:00Z",
                "2026-12-14T08:50:00Z"
            ]
        );
        // 29 February waits for a leap year.
        assert_eq!(
            texts(
                "0 0 29 2 *",
                &Utc,
                "2026-12-01T00:00:00Z",
                "2029-01-01T00:00:00Z"
            ),
            ["2028-02-29T00:00:00Z"]
        );
    }

    #[test]
    fn an_expression_the_syntax_does_not_accept_is_refused_with_its_field() {
        for (expression, wanted) in [
            ("", "found 0"),
            ("* * * *", "found 4"),
            ("*/30 * * * * *", "no seconds field"),
            ("@hourly", "found 1"),
            ("60 * * * *", "minute"),
            ("* 24 * * *", "hour"),
            ("* * 0 * *", "day-of-month"),
            ("* * 32 * *", "day-of-month"),
            ("* * * 13 *", "month"),
            ("* * * * 8", "day-of-week"),
            ("*/0 * * * *", "step"),
            ("*/61 * * * *", "step"),
            ("5/10 * * * *", "step needs"),
            ("10-5 * * * *", "outside"),
            ("a * * * *", "numbers"),
            ("* * * jan *", "numbers"),
            ("* * * * mon", "numbers"),
            ("* * L * *", "numbers"),
            ("1,,2 * * * *", "numbers"),
            ("-1 * * * *", "range"),
            ("+5 * * * *", "numbers"),
            ("0 0 31 2 *", "do not exist"),
            ("0 0 30 2 *", "do not exist"),
            ("0 0 31 4,6,9,11 *", "do not exist"),
        ] {
            let error = Cron::parse(expression).unwrap_err().to_string();
            assert!(
                error.contains(wanted),
                "{expression:?} gave {error:?}, wanted {wanted:?}"
            );
        }
        assert!(Cron::parse("0 0 31 1,2 *").is_ok(), "31 January exists");
        assert!(
            Cron::parse("0 0 31 2 1").is_ok(),
            "a day-of-week gives it days"
        );
        assert_eq!(
            Cron::parse("  0   14 *  * * ").unwrap().text(),
            "0 14 * * *"
        );
    }

    #[test]
    fn a_schedule_names_a_known_zone_and_policy() {
        let schedule = Schedule::parse("0 14 * * *", "Europe/Paris", Some("all")).unwrap();
        assert_eq!(
            (schedule.timezone, schedule.catch_up),
            ("Europe/Paris", CatchUp::Every)
        );
        assert_eq!(
            Schedule::parse("0 14 * * *", "UTC", None).unwrap().catch_up,
            CatchUp::One
        );
        for (zone, policy) in [("US/Eastern", None), ("europe/paris", None), ("", None)] {
            assert!(matches!(
                Schedule::parse("0 14 * * *", zone, policy),
                Err(CronError::Zone(_))
            ));
        }
        assert!(matches!(
            Schedule::parse("0 14 * * *", "UTC", Some("every")),
            Err(CronError::Policy(_))
        ));
    }

    // Europe/Paris goes forward on 2027-03-28 at 02:00 (01:00 UTC) and back on 2026-10-25 at
    // 03:00 (01:00 UTC).
    #[test]
    fn going_forward_skips_and_repeats_no_occurrence() {
        // Every five minutes: 01:55 CET, then 03:00 CEST, five real minutes later.
        let five = texts(
            "*/5 * * * *",
            &PARIS,
            "2027-03-28T00:50:00Z",
            "2027-03-28T01:10:00Z",
        );
        assert_eq!(
            five,
            [
                "2027-03-28T00:55:00Z",
                "2027-03-28T01:00:00Z",
                "2027-03-28T01:05:00Z",
                "2027-03-28T01:10:00Z"
            ]
        );
        // Hourly: 01:00 CET, 03:00 CEST, 04:00 CEST: consecutive real hours, 02:00 folded into
        // 03:00.
        assert_eq!(
            texts(
                "0 * * * *",
                &PARIS,
                "2027-03-27T23:30:00Z",
                "2027-03-28T03:30:00Z"
            ),
            [
                "2027-03-28T00:00:00Z",
                "2027-03-28T01:00:00Z",
                "2027-03-28T02:00:00Z",
                "2027-03-28T03:00:00Z"
            ]
        );
        // A daily 02:30 does not exist that day and runs when clocks change.
        assert_eq!(
            texts(
                "30 2 * * *",
                &PARIS,
                "2027-03-26T12:00:00Z",
                "2027-03-29T12:00:00Z"
            ),
            [
                "2027-03-27T01:30:00Z",
                "2027-03-28T01:00:00Z",
                "2027-03-29T00:30:00Z"
            ]
        );
        // Several wall times in the gap are one instant.
        assert_eq!(
            texts(
                "10,40 2 * * *",
                &PARIS,
                "2027-03-28T00:00:00Z",
                "2027-03-28T12:00:00Z"
            ),
            ["2027-03-28T01:00:00Z"]
        );
        // A daily 14:00 keeps its wall time: one hour earlier in UTC after the change.
        assert_eq!(
            texts(
                "0 14 * * *",
                &PARIS,
                "2027-03-27T00:00:00Z",
                "2027-03-29T23:00:00Z"
            ),
            [
                "2027-03-27T13:00:00Z",
                "2027-03-28T12:00:00Z",
                "2027-03-29T12:00:00Z"
            ]
        );
    }

    #[test]
    fn going_back_skips_and_repeats_no_occurrence() {
        // 02:55 CEST, 02:00 CET (the repeated hour), five real minutes later each time.
        assert_eq!(
            texts(
                "*/5 * * * *",
                &PARIS,
                "2026-10-25T00:50:00Z",
                "2026-10-25T01:10:00Z"
            ),
            [
                "2026-10-25T00:55:00Z",
                "2026-10-25T01:00:00Z",
                "2026-10-25T01:05:00Z",
                "2026-10-25T01:10:00Z"
            ]
        );
        // Hourly runs on both passes of the repeated 02:00: one every real hour.
        assert_eq!(
            texts(
                "0 * * * *",
                &PARIS,
                "2026-10-24T22:30:00Z",
                "2026-10-25T03:30:00Z"
            ),
            [
                "2026-10-24T23:00:00Z",
                "2026-10-25T00:00:00Z",
                "2026-10-25T01:00:00Z",
                "2026-10-25T02:00:00Z",
                "2026-10-25T03:00:00Z"
            ]
        );
        // A daily 02:30 exists twice and runs once, at the first.
        assert_eq!(
            texts(
                "30 2 * * *",
                &PARIS,
                "2026-10-24T12:00:00Z",
                "2026-10-26T12:00:00Z"
            ),
            ["2026-10-25T00:30:00Z", "2026-10-26T01:30:00Z"]
        );
        // A daily 14:00 is one occurrence a day on the 25 hours.
        assert_eq!(
            texts(
                "0 14 * * *",
                &PARIS,
                "2026-10-24T00:00:00Z",
                "2026-10-26T23:00:00Z"
            ),
            [
                "2026-10-24T12:00:00Z",
                "2026-10-25T13:00:00Z",
                "2026-10-26T13:00:00Z"
            ]
        );
    }

    // Counting real time across both changes: an every-five-minutes schedule has exactly
    // 12 a real hour, an hourly one exactly 24 a real day, a daily one exactly 1.
    #[test]
    fn every_real_interval_holds_across_both_changes() {
        for (cron, step) in [("*/5 * * * *", 5), ("0 * * * *", 60), ("*/15 * * * *", 15)] {
            let cron = Cron::parse(cron).unwrap();
            for (from, days) in [("2027-03-20T00:00:00Z", 15), ("2026-10-18T00:00:00Z", 15)] {
                let mut previous: Option<OffsetDateTime> = None;
                let mut count = 0;
                let end = at(from) + Duration::days(days);
                for firing in cron.firings_after(at(from), &PARIS) {
                    let firing = firing.unwrap();
                    if firing > end {
                        break;
                    }
                    if let Some(previous) = previous {
                        assert_eq!(
                            (firing - previous).whole_minutes(),
                            step,
                            "{previous} then {firing}"
                        );
                    }
                    previous = Some(firing);
                    count += 1;
                }
                assert_eq!(count, days * 24 * 60 / step, "{from}");
            }
        }
    }

    // At most one occurrence a minute, however dense the expression and whatever the zone does.
    #[test]
    fn occurrences_are_at_least_a_minute_apart() {
        let cron = Cron::parse("* * * * *").unwrap();
        for from in ["2027-03-27T00:00:00Z", "2026-10-24T00:00:00Z"] {
            let mut previous = at(from);
            for firing in cron.firings_after(at(from), &PARIS).take(3 * 24 * 60) {
                let firing = firing.unwrap();
                assert!(
                    firing - previous >= Duration::minutes(1),
                    "{previous} {firing}"
                );
                previous = firing;
            }
        }
    }

    #[test]
    fn the_latest_occurrence_is_found_backwards() {
        let cron = Cron::parse("0 14 * * *").unwrap();
        assert_eq!(
            cron.last_at_or_before(at("2026-12-15T13:00:00Z"), &PARIS)
                .unwrap(),
            Some(at("2026-12-15T13:00:00Z"))
        );
        assert_eq!(
            cron.last_at_or_before(at("2026-12-15T12:59:00Z"), &PARIS)
                .unwrap(),
            Some(at("2026-12-14T13:00:00Z"))
        );
        let hourly = Cron::parse("0 * * * *").unwrap();
        assert_eq!(
            hourly
                .last_at_or_before(at("2026-10-25T01:30:00Z"), &PARIS)
                .unwrap(),
            Some(at("2026-10-25T01:00:00Z")),
            "the second pass of the repeated hour"
        );
    }

    fn due(cron: &str, since: &str, cutoff: &str, policy: CatchUp) -> Due {
        Cron::parse(cron)
            .unwrap()
            .due(&Utc, at(since), at(cutoff), policy)
            .unwrap()
    }

    fn runs(due: &Due) -> Vec<String> {
        due.runs.iter().copied().map(occurrence_text).collect()
    }

    #[test]
    fn what_a_scan_admits_follows_the_policy() {
        let digest = |policy| {
            due(
                "0 * * * *",
                "2026-12-15T09:00:00Z",
                "2026-12-15T12:00:00Z",
                policy,
            )
        };
        // Three occurrences came due, the last one on time.
        assert_eq!(
            runs(&digest(CatchUp::One)),
            ["2026-12-15T12:00:00Z"],
            "one run carries the latest"
        );
        assert_eq!(
            runs(&digest(CatchUp::Every)),
            [
                "2026-12-15T10:00:00Z",
                "2026-12-15T11:00:00Z",
                "2026-12-15T12:00:00Z"
            ]
        );
        assert_eq!(
            runs(&digest(CatchUp::Skip)),
            ["2026-12-15T12:00:00Z"],
            "the one on time is not missed"
        );
        assert_eq!(digest(CatchUp::Every).missed, 3);
        // Late: the latest is an hour old.
        let late = |policy| {
            due(
                "0 * * * *",
                "2026-12-15T09:00:00Z",
                "2026-12-15T12:30:00Z",
                policy,
            )
        };
        assert_eq!(runs(&late(CatchUp::One)), ["2026-12-15T12:00:00Z"]);
        assert!(runs(&late(CatchUp::Skip)).is_empty());
        assert_eq!(late(CatchUp::Skip).missed, 3);
        assert_eq!(late(CatchUp::Every).runs.len(), 3);
        // A single occurrence on time is always admitted.
        let live = due(
            "*/5 * * * *",
            "2026-12-15T10:00:00Z",
            "2026-12-15T10:05:01Z",
            CatchUp::Skip,
        );
        assert_eq!(runs(&live), ["2026-12-15T10:05:00Z"]);
        // Nothing came due.
        let none = due(
            "*/5 * * * *",
            "2026-12-15T10:05:00Z",
            "2026-12-15T10:09:59Z",
            CatchUp::Every,
        );
        assert_eq!(none, Due::default());
    }

    #[test]
    fn more_than_the_limit_runs_once_with_the_latest() {
        // 288 occurrences a day.
        let many = |policy| {
            due(
                "*/5 * * * *",
                "2026-12-14T00:00:00Z",
                "2026-12-15T10:07:00Z",
                policy,
            )
        };
        for policy in [CatchUp::Every, CatchUp::One] {
            let due = many(policy);
            assert_eq!(runs(&due), ["2026-12-15T10:05:00Z"], "{policy:?}");
            assert_eq!(due.missed, MAX_CATCH_UP + 1);
            assert!(due.overflow, "{policy:?}");
        }
        // The limit itself is still run in full.
        let exact = due(
            "0 * * * *",
            "2026-12-14T11:00:00Z",
            "2026-12-15T11:00:00Z",
            CatchUp::Every,
        );
        assert_eq!((exact.runs.len(), exact.overflow), (MAX_CATCH_UP, false));
    }

    #[test]
    fn an_occurrence_is_named_in_utc_to_the_second() {
        assert_eq!(
            occurrence_text(at("2026-12-15T14:00:00+01:00")),
            "2026-12-15T13:00:00Z"
        );
        assert_eq!(
            occurrence_text(at("2027-03-28T03:00:00+02:00")),
            "2027-03-28T01:00:00Z"
        );
    }
}
