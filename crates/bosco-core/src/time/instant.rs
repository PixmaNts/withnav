//! Bosco stores an instant as whole milliseconds since 1970. These are the conversions from and to
//! that number. An instant that cannot be represented is `None`: each caller says what it means.
//!
//! Two neighbours round differently. A workflow's clock trigger and its `schedule` step are
//! rounded up ([`to_ms_up`]), so they are never reached early, and so is the machine date the
//! owner confirms before a purge (the trigger and that date are read by `input::instant_ms`). The
//! others drop the rest ([`to_ms`]), reminders, scheduled tasks and task deadlines read from text included:
//! those can be due less than a millisecond early.

use std::time::{Duration, SystemTime, UNIX_EPOCH};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// The instant `ms` milliseconds after 1970, in UTC.
pub fn from_ms(ms: i64) -> Option<OffsetDateTime> {
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000).ok()
}

/// [`from_ms`] as RFC 3339 writes it, in UTC.
pub fn text(ms: i64) -> Option<String> {
    from_ms(ms)?.format(&Rfc3339).ok()
}

/// `at` in milliseconds since 1970, what is left of a millisecond dropped (toward 1970).
pub fn to_ms(at: OffsetDateTime) -> Option<i64> {
    i64::try_from(at.unix_timestamp_nanos() / 1_000_000).ok()
}

/// `at` in milliseconds since 1970, what is left of a millisecond counted as a whole one.
pub fn to_ms_up(at: OffsetDateTime) -> Option<i64> {
    let nanos = at.unix_timestamp_nanos();
    let ms = nanos.div_euclid(1_000_000) + i128::from(nanos.rem_euclid(1_000_000) != 0);
    i64::try_from(ms).ok()
}

/// A clock reading in milliseconds since 1970; `None` before 1970 too.
pub fn since_epoch_ms(at: SystemTime) -> Option<i64> {
    i64::try_from(at.duration_since(UNIX_EPOCH).ok()?.as_millis()).ok()
}

/// [`text`], empty for an instant that cannot be written: for a field a body must hold.
pub fn text_or_empty(ms: i64) -> String {
    text(ms).unwrap_or_default()
}

/// The clock reading `ms` milliseconds after 1970, to wait until; `None` before 1970 too.
pub fn to_system_time(ms: i64) -> Option<SystemTime> {
    UNIX_EPOCH.checked_add(Duration::from_millis(u64::try_from(ms).ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, UNIX_EPOCH};
    use time::OffsetDateTime;

    // Given instants on a millisecond, between two, before 1970 and out of range
    // When they are converted
    // Then each rounds as its function says and the impossible ones are None
    #[test]
    fn each_conversion_rounds_and_refuses_as_it_says() {
        let at = |nanos| OffsetDateTime::from_unix_timestamp_nanos(nanos).unwrap();
        assert_eq!(text(1_500).unwrap(), "1970-01-01T00:00:01.5Z");
        assert_eq!(from_ms(-1).map(to_ms), Some(Some(-1)));
        assert_eq!(
            [1_000_000, 1_500_000, -1_500_000].map(|n| (to_ms(at(n)), to_ms_up(at(n)))),
            [(Some(1), Some(1)), (Some(1), Some(2)), (Some(-1), Some(-1))]
        );
        assert_eq!((from_ms(i64::MAX), text(i64::MIN)), (None, None));
        assert_eq!(
            since_epoch_ms(UNIX_EPOCH + Duration::from_micros(1_999)),
            Some(1)
        );
        assert_eq!(since_epoch_ms(UNIX_EPOCH - Duration::from_secs(1)), None);
        assert_eq!(
            to_system_time(1_500),
            Some(UNIX_EPOCH + Duration::from_millis(1_500))
        );
        assert_eq!(to_system_time(-1), None);
        assert_eq!(
            (text_or_empty(0).len(), text_or_empty(i64::MAX).len()),
            (20, 0)
        );
    }
}
