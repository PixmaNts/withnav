//! Quiet hours and card deadlines.
//!
//! Quiet hours (default 22:00–08:00) are read on the local wall clock of the configured zone:
//! the start is included, the end excluded, and the window may cross midnight. They never hold a
//! message; they only decide whether it goes out silently, and when a card expires.
//!
//! A card's deadline is fixed when it is created: one hour later, except a non-urgent card
//! created during quiet hours, which expires one hour after quiet hours end (created at 23:00,
//! expires at 09:00). Expiry counts as a refusal, so a deadline that fell during the night would
//! refuse every request the owner was asleep for.

use super::zone::{self, Resolved, Zone, ZoneError};
use ::time::{Duration, OffsetDateTime, PrimitiveDateTime, Time};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct QuietHours {
    start: Time,
    end: Time,
}

/// The default, 22:00 to 08:00.
pub const DEFAULT: QuietHours = QuietHours {
    start: hour(22),
    end: hour(8),
};

const fn hour(h: u8) -> Time {
    match Time::from_hms(h, 0, 0) {
        Ok(t) => t,
        Err(_) => panic!("hour in range"),
    }
}

impl QuietHours {
    /// `None` when start equals end: such a window would be either empty or the whole day, and
    /// settings refuse it.
    pub fn new(start: Time, end: Time) -> Option<Self> {
        (start != end).then_some(Self { start, end })
    }

    /// Parses two `HH:MM` local wall-clock times, `start` included and `end` excluded. `None`
    /// when either is not `HH:MM` or they are equal.
    pub fn parse(start: &str, end: &str) -> Option<Self> {
        let parse = |text: &str| -> Option<Time> {
            let bytes = text.as_bytes();
            if bytes.len() != 5 || bytes[2] != b':' {
                return None;
            }
            if !bytes
                .iter()
                .enumerate()
                .all(|(at, byte)| at == 2 || byte.is_ascii_digit())
            {
                return None;
            }
            let hour = (bytes[0] - b'0') * 10 + (bytes[1] - b'0');
            let minute = (bytes[3] - b'0') * 10 + (bytes[4] - b'0');
            Time::from_hms(hour, minute, 0).ok()
        };
        Self::new(parse(start)?, parse(end)?)
    }

    fn contains(&self, wall: Time) -> bool {
        if self.start < self.end {
            self.start <= wall && wall < self.end
        } else {
            wall >= self.start || wall < self.end
        }
    }

    /// Whether the instant falls in quiet hours, on the local wall clock.
    pub fn is_quiet(&self, instant: OffsetDateTime, zone: &dyn Zone) -> Result<bool, ZoneError> {
        Ok(self.contains(zone::to_local(instant, zone)?.time()))
    }

    /// When the quiet hours holding `instant` end: `instant` itself when it is not quiet,
    /// otherwise the next time the wall clock reads the end. When the clocks skip the end (an end
    /// of 02:30 on the night clocks go forward), the window ends when they change; when the end
    /// occurs twice, at its first occurrence after `instant`. On a night clocks go back, the wall
    /// clock can leave the window briefly before that (a 02:30–08:00 window is left at 03:00
    /// summer time, re-entered at 02:30 winter time); the end is still 08:00, so a card created
    /// then does not expire in the middle of the night.
    pub fn end_after(
        &self,
        instant: OffsetDateTime,
        zone: &dyn Zone,
    ) -> Result<OffsetDateTime, ZoneError> {
        if !self.is_quiet(instant, zone)? {
            return Ok(instant);
        }
        let today = zone::to_local(instant, zone)?.date();
        let mut ends = Vec::new();
        // A window is shorter than a day, so it ends today or tomorrow by the wall clock.
        for day in [Some(today), today.next_day()].into_iter().flatten() {
            match zone::resolve(PrimitiveDateTime::new(day, self.end), zone)? {
                Resolved::One(t) => ends.push(t),
                Resolved::Twice(a, b) => ends.extend([a, b]),
                Resolved::Skipped { next } => ends.push(next),
            }
        }
        ends.into_iter()
            .filter(|t| *t > instant)
            .min()
            .ok_or(ZoneError::OutOfRange)
    }
}

/// The absolute deadline of a card created at `created`.
pub fn card_deadline(
    created: OffsetDateTime,
    urgent: bool,
    quiet: &QuietHours,
    zone: &dyn Zone,
) -> Result<OffsetDateTime, ZoneError> {
    let from = if urgent {
        created
    } else {
        quiet.end_after(created, zone)?
    };
    from.checked_add(Duration::HOUR)
        .and_then(|t| t.checked_to_offset(::time::UtcOffset::UTC))
        .ok_or(ZoneError::OutOfRange)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::zone::PARIS;
    use ::time::format_description::well_known::Rfc3339;

    fn at(text: &str) -> OffsetDateTime {
        OffsetDateTime::parse(text, &Rfc3339).unwrap()
    }

    fn wall(text: &str) -> Time {
        let (h, m) = text.split_once(':').unwrap();
        Time::from_hms(h.parse().unwrap(), m.parse().unwrap(), 0).unwrap()
    }

    /// The instants are fixed: the rules read no clock, so the test is the clock.
    #[test]
    fn time_rules_dst_quiet_deadline() {
        let deadline = |created, urgent| card_deadline(created, urgent, &DEFAULT, &PARIS).unwrap();
        // The product examples, on a winter night (UTC+1).
        assert_eq!(
            deadline(at("2026-12-08T23:00:00+01:00"), false),
            at("2026-12-09T09:00:00+01:00")
        );
        assert_eq!(
            deadline(at("2026-12-09T07:30:00+01:00"), false),
            at("2026-12-09T09:00:00+01:00")
        );
        assert_eq!(
            deadline(at("2026-12-08T21:45:00+01:00"), false),
            at("2026-12-08T22:45:00+01:00")
        );
        assert_eq!(
            deadline(at("2026-12-08T23:00:00+01:00"), true),
            at("2026-12-09T00:00:00+01:00")
        );
        // Start included, end excluded.
        assert_eq!(
            deadline(at("2026-12-08T22:00:00+01:00"), false),
            at("2026-12-09T09:00:00+01:00")
        );
        assert_eq!(
            deadline(at("2026-12-09T08:00:00+01:00"), false),
            at("2026-12-09T09:00:00+01:00")
        );
        // Clocks go forward on 2027-03-28 and back on 2026-10-25: quiet hours still end at 08:00
        // on the wall clock, after 8 or 10 real hours.
        assert_eq!(
            deadline(at("2027-03-27T23:00:00+01:00"), false),
            at("2027-03-28T09:00:00+02:00")
        );
        assert_eq!(
            deadline(at("2026-10-24T23:00:00+02:00"), false),
            at("2026-10-25T09:00:00+01:00")
        );
        assert_eq!(
            deadline(at("2027-03-27T23:30:00+01:00"), true),
            at("2027-03-28T00:30:00+01:00")
        );

        // An end the clocks skip: quiet hours end when the clocks change, 03:00 local.
        let late = QuietHours::new(wall("22:00"), wall("02:30")).unwrap();
        let ends = |created| late.end_after(created, &PARIS).unwrap();
        assert_eq!(
            ends(at("2027-03-28T01:30:00+01:00")),
            at("2027-03-28T03:00:00+02:00")
        );
        // An end that occurs twice: its next occurrence on the wall clock.
        assert_eq!(
            ends(at("2026-10-25T01:00:00+02:00")),
            at("2026-10-25T02:30:00+02:00")
        );
        assert_eq!(
            ends(at("2026-10-25T02:15:00+01:00")),
            at("2026-10-25T02:30:00+01:00")
        );
        assert!(
            !late
                .is_quiet(at("2026-10-25T02:45:00+02:00"), &PARIS)
                .unwrap()
        );
        assert!(
            late.is_quiet(at("2026-10-25T02:15:00+01:00"), &PARIS)
                .unwrap()
        );

        // Resolving wall times across both changes.
        let resolve = |day: &str, local: &str| {
            let date = at(&format!("{day}T12:00:00Z")).date();
            zone::resolve(date.with_time(wall(local)), &PARIS).unwrap()
        };
        let (spring, autumn) = ("2027-03-28", "2026-10-25");
        assert_eq!(
            resolve(spring, "02:30"),
            Resolved::Skipped {
                next: at("2027-03-28T01:00:00Z")
            }
        );
        assert_eq!(
            resolve(spring, "02:00"),
            Resolved::Skipped {
                next: at("2027-03-28T01:00:00Z")
            }
        );
        assert_eq!(
            resolve(spring, "03:00"),
            Resolved::One(at("2027-03-28T01:00:00Z"))
        );
        assert_eq!(
            resolve(autumn, "02:30"),
            Resolved::Twice(at("2026-10-25T00:30:00Z"), at("2026-10-25T01:30:00Z"))
        );
        assert_eq!(
            resolve(autumn, "03:00"),
            Resolved::One(at("2026-10-25T02:00:00Z"))
        );

        // A window that does not cross midnight, and a card created in the repeated hour.
        let lunch = QuietHours::new(wall("13:00"), wall("14:00")).unwrap();
        let card = |created: &str, window: &QuietHours| {
            card_deadline(at(created), false, window, &PARIS).unwrap()
        };
        assert_eq!(
            card("2026-12-09T13:00:00+01:00", &lunch),
            at("2026-12-09T15:00:00+01:00")
        );
        assert_eq!(
            card("2026-12-09T14:00:00+01:00", &lunch),
            at("2026-12-09T15:00:00+01:00")
        );
        let early = QuietHours::new(wall("01:00"), wall("05:00")).unwrap();
        assert_eq!(
            card("2027-03-28T01:30:00+01:00", &early),
            at("2027-03-28T06:00:00+02:00")
        );
        assert_eq!(
            card("2026-10-25T02:30:00+02:00", &early),
            at("2026-10-25T06:00:00+01:00")
        );
        assert_eq!(
            card("2026-10-25T02:30:00+01:00", &DEFAULT),
            at("2026-10-25T09:00:00+01:00")
        );
        // Leaving the window during the repeated hour does not end it early.
        let night = QuietHours::new(wall("02:30"), wall("08:00")).unwrap();
        assert!(
            !night
                .is_quiet(at("2026-10-25T02:00:00+01:00"), &PARIS)
                .unwrap()
        );
        assert_eq!(
            card("2026-10-25T02:45:00+02:00", &night),
            at("2026-10-25T09:00:00+01:00")
        );

        assert_eq!(QuietHours::new(wall("08:00"), wall("08:00")), None);
        let before_rules = card_deadline(at("1995-06-01T23:00:00+02:00"), false, &DEFAULT, &PARIS);
        assert_eq!(before_rules, Err(ZoneError::NoRule));
    }
}
