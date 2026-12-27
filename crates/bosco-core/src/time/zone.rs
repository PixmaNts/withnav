//! Time zones: the offset from UTC in force at an instant, and conversions between instants and
//! local wall time. Shared by N0's `dates` functions and schedules,
//! so "local time" means the same thing everywhere.
//!
//! Named zones use the database bundled in the binary, independent of the host's zoneinfo.

use ::time::{Date, Duration, Month, OffsetDateTime, PrimitiveDateTime, Time, UtcOffset};
use std::fmt::Debug;
use std::sync::{Arc, LazyLock, OnceLock, PoisonError, RwLock};

use jiff::tz::{TimeZone, TimeZoneDatabase};

/// A time zone: the offset from UTC in force at an instant, given in UTC. `None` when the zone
/// cannot answer for that instant, which fails the step rather than guess.
pub trait Zone: Debug + Send + Sync {
    fn offset_at(&self, utc: OffsetDateTime) -> Option<UtcOffset>;
}

impl Zone for TimeZone {
    fn offset_at(&self, utc: OffsetDateTime) -> Option<UtcOffset> {
        let timestamp = jiff::Timestamp::from_second(utc.unix_timestamp()).ok()?;
        UtcOffset::from_whole_seconds(self.to_offset(timestamp).seconds()).ok()
    }
}

static DATABASE: LazyLock<TimeZoneDatabase> = LazyLock::new(TimeZoneDatabase::bundled);
static ZONES: LazyLock<std::collections::BTreeMap<String, OnceLock<Option<TimeZone>>>> =
    LazyLock::new(|| {
        DATABASE
            .available()
            .map(|name| name.as_str().to_owned())
            .filter(|name| {
                *name == "UTC"
                    || matches!(
                        name.split_once('/').map(|(region, _)| region),
                        Some(
                            "Africa"
                                | "America"
                                | "Antarctica"
                                | "Arctic"
                                | "Asia"
                                | "Atlantic"
                                | "Australia"
                                | "Europe"
                                | "Indian"
                                | "Pacific"
                                | "Etc"
                        )
                    ) && *name != "Etc/Unknown"
            })
            .map(|name| (name, OnceLock::new()))
            .chain(std::iter::once(("UTC".into(), OnceLock::new())))
            .collect()
    });

/// A case-sensitive named zone from the bundled database.
#[must_use]
pub fn named_zone(name: &str) -> Option<(&'static str, &'static dyn Zone)> {
    let (name, entry) = ZONES.get_key_value(name)?;
    let zone = entry.get_or_init(|| DATABASE.get(name).ok()).as_ref()?;
    Some((name, zone))
}

/// Every name [`named_zone`] accepts, sorted. A link the tz database keeps inside one of the
/// accepted regions (`Asia/Calcutta`) is a name of its own, kept as written.
pub fn names() -> impl Iterator<Item = &'static str> {
    ZONES.keys().map(String::as_str)
}

/// The zone an owner who chose none is in.
pub const DEFAULT_ZONE: &str = "Europe/Paris";

/// The owner's zone: one value every clone reads, so a change applies without a restart. It
/// governs what the host computes for the owner ("today", the dates it writes);
/// an approved schedule keeps the zone written in it.
#[derive(Clone, Debug)]
pub struct OwnerZone(Arc<RwLock<(&'static str, &'static dyn Zone)>>);

impl Default for OwnerZone {
    fn default() -> Self {
        let paris = named_zone(DEFAULT_ZONE).unwrap_or((DEFAULT_ZONE, &PARIS));
        Self(Arc::new(RwLock::new(paris)))
    }
}

impl OwnerZone {
    /// The zone in force, to keep for a whole computation.
    #[must_use]
    pub fn get(&self) -> (&'static str, &'static dyn Zone) {
        *self.0.read().unwrap_or_else(PoisonError::into_inner)
    }

    #[must_use]
    pub fn name(&self) -> &'static str {
        self.get().0
    }

    /// Changes the zone; `false`, and nothing changed, for a name [`named_zone`] refuses.
    pub fn set(&self, name: &str) -> bool {
        let Some(zone) = named_zone(name) else {
            return false;
        };
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = zone;
        true
    }
}

impl Zone for OwnerZone {
    fn offset_at(&self, utc: OffsetDateTime) -> Option<UtcOffset> {
        self.get().1.offset_at(utc)
    }
}

/// A zone following the European Union's summer-time rule, in force since 1996: summer time from
/// 01:00 UTC on the last Sunday of March to 01:00 UTC on the last Sunday of October. Instants
/// before 1996 are refused: Europe/Paris followed other rules then (summer time ended in
/// September until 1995), and only the tz database records them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct EuSummerTime {
    pub standard: UtcOffset,
    pub summer: UtcOffset,
}

/// Europe/Paris, the default configured zone: UTC+1, UTC+2 in summer.
pub(crate) const PARIS: EuSummerTime = EuSummerTime {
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
    let sunday = last.checked_sub(Duration::days(i64::from(back)))?;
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

/// The instants at which a local wall time occurs on its day.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Resolved {
    One(OffsetDateTime),
    /// The wall time occurs twice when clocks go back (02:30 on the last Sunday of October in
    /// Paris); earlier instant first.
    Twice(OffsetDateTime, OffsetDateTime),
    /// The wall time does not exist when clocks go forward (02:30 on the last Sunday of March in
    /// Paris). `next` is the instant the clocks change, 03:00 local: the product specification
    /// runs a 02:30 schedule at 03:00 on that day.
    Skipped {
        next: OffsetDateTime,
    },
}

/// The instants of a local wall time. Assumes the zone changes offset at most once within a day
/// of it, which holds for every zone in the tz database.
pub fn resolve(local: PrimitiveDateTime, zone: &dyn Zone) -> Result<Resolved, ZoneError> {
    let day = Duration::days(1);
    let naive = local.assume_utc();
    let around = |t: Option<OffsetDateTime>| t.ok_or(ZoneError::OutOfRange);
    let before = zone
        .offset_at(around(naive.checked_sub(day))?)
        .ok_or(ZoneError::NoRule)?;
    let after = zone
        .offset_at(around(naive.checked_add(day))?)
        .ok_or(ZoneError::NoRule)?;
    let instant = |offset: UtcOffset| {
        local
            .assume_offset(offset)
            .checked_to_offset(UtcOffset::UTC)
            .ok_or(ZoneError::OutOfRange)
    };
    let mut valid = [None, None];
    for (slot, offset) in valid.iter_mut().zip([before, after]) {
        let t = instant(offset)?;
        if zone.offset_at(t).ok_or(ZoneError::NoRule)? == offset {
            *slot = Some(t);
        }
    }
    if before == after {
        valid[1] = None;
    }
    let mut valid: Vec<OffsetDateTime> = valid.into_iter().flatten().collect();
    valid.sort();
    Ok(match valid[..] {
        [t] => Resolved::One(t),
        [a, b] => Resolved::Twice(a, b),
        // One offset around the wall time that does not hold at it: the zone changes offset
        // more than once within a day, which this search cannot handle.
        _ if before == after => return Err(ZoneError::NoRule),
        _ => {
            // In the gap, the wall time read with the new offset falls before the change and read
            // with the old one after it: search between them, to the second.
            let at = |seconds: i64| {
                OffsetDateTime::from_unix_timestamp(seconds).map_err(|_| ZoneError::OutOfRange)
            };
            let mut low = instant(after)?.unix_timestamp();
            let mut high = instant(before)?.unix_timestamp();
            while high - low > 1 {
                let middle = low + (high - low) / 2;
                if zone.offset_at(at(middle)?).ok_or(ZoneError::NoRule)? == before {
                    low = middle;
                } else {
                    high = middle;
                }
            }
            Resolved::Skipped { next: at(high)? }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::time::{OffsetDateTime, UtcOffset};

    // Every handle of the owner's zone follows a change; a name no lookup accepts changes nothing.
    #[test]
    fn the_owner_zone_is_shared_and_changes_only_to_a_known_name() {
        let owner = OwnerZone::default();
        let other = owner.clone();
        assert_eq!(owner.name(), "Europe/Paris");
        assert!(owner.set("Asia/Tokyo"));
        assert_eq!(other.name(), "Asia/Tokyo");
        let noon = OffsetDateTime::from_unix_timestamp(1_800_000_000).unwrap();
        assert_eq!(other.offset_at(noon), UtcOffset::from_hms(9, 0, 0).ok());
        assert!(!owner.set("US/Eastern"));
        assert_eq!(other.name(), "Asia/Tokyo");
        assert!(names().any(|name| name == "Asia/Calcutta"));
        assert!(!names().any(|name| name == "US/Eastern"));
    }
}
