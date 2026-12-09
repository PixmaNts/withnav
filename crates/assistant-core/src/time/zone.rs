//! Time zones: the offset from UTC in force at an instant, and conversions between instants and
//! local wall time. Shared by N0's `dates` functions, quiet hours, card deadlines and schedules,
//! so "local time" means the same thing everywhere.
//!
//! Core holds no tz database. The built-in rule is the European Union's, enough for the default
//! Europe/Paris; another zone is supplied by the engine through the `Zone` trait.

use ::time::{Date, Month, OffsetDateTime, Time, UtcOffset};
use std::fmt::Debug;

/// A time zone: the offset from UTC in force at an instant, given in UTC. `None` when the zone
/// cannot answer for that instant, which fails the step rather than guess.
pub trait Zone: Debug + Send + Sync {
    fn offset_at(&self, utc: OffsetDateTime) -> Option<UtcOffset>;
}

/// A zone following the European Union's summer-time rule, in force since 1996: summer time from
/// 01:00 UTC on the last Sunday of March to 01:00 UTC on the last Sunday of October. Instants
/// before 1996 are refused: Europe/Paris followed other rules then (summer time ended in
/// September until 1995), and only the tz database records them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EuSummerTime {
    pub standard: UtcOffset,
    pub summer: UtcOffset,
}

/// Europe/Paris, the default configured zone: UTC+1, UTC+2 in summer.
pub const PARIS: EuSummerTime = EuSummerTime {
    standard: hours(1),
    summer: hours(2),
};

const fn hours(h: i8) -> UtcOffset {
    match UtcOffset::from_hms(h, 0, 0) {
        Ok(offset) => offset,
        Err(_) => panic!("offset in range"),
    }
}

fn last_sunday_at_one_utc(year: i32, month: Month) -> Option<OffsetDateTime> {
    let last = Date::from_calendar_date(year, month, month.length(year)).ok()?;
    let back = last.weekday().number_days_from_sunday();
    let sunday = last.checked_sub(::time::Duration::days(i64::from(back)))?;
    Some(sunday.with_time(Time::from_hms(1, 0, 0).ok()?).assume_utc())
}

impl Zone for EuSummerTime {
    fn offset_at(&self, utc: OffsetDateTime) -> Option<UtcOffset> {
        if utc.year() < 1996 {
            return None;
        }
        let start = last_sunday_at_one_utc(utc.year(), Month::March)?;
        let end = last_sunday_at_one_utc(utc.year(), Month::October)?;
        Some(if start <= utc && utc < end {
            self.summer
        } else {
            self.standard
        })
    }
}

/// Why an instant has no local time.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ZoneError {
    /// The zone has no rule for the instant.
    NoRule,
    /// The local date leaves years 1 to 9999, the range Python's dates cover.
    OutOfRange,
}

/// The instant in local time. `OffsetDateTime::to_offset` panics past year 9999
/// (`9999-12-31T23:30-01:00` is in year 10000 in UTC), so every conversion is checked.
pub fn to_local(instant: OffsetDateTime, zone: &dyn Zone) -> Result<OffsetDateTime, ZoneError> {
    let utc = instant
        .checked_to_offset(UtcOffset::UTC)
        .ok_or(ZoneError::OutOfRange)?;
    let offset = zone.offset_at(utc).ok_or(ZoneError::NoRule)?;
    instant
        .checked_to_offset(offset)
        .filter(|t| (1..=9999).contains(&t.year()))
        .ok_or(ZoneError::OutOfRange)
}
