//! The `dates` module of N0: `dates.day`, `dates.days_between`, `dates.weekday` and `dates.hour`,
//! all in the configured time zone, so "due today" means the local calendar day.
//!
//! Every function has a Python reference in `tests/n0/dates_ref.py`; the differential test holds
//! this module to it. Both accept the same strict text forms, because CPython's own
//! `datetime.fromisoformat` accepts dozens of forms the engine has no reason to:
//!
//! - a date, `YYYY-MM-DD`, read as that calendar day whatever the zone;
//! - a date-time with an offset, `YYYY-MM-DDTHH:MM[:SS[.ffffff]]` followed by `Z` or `±HH:MM`.
//!
//! A date-time without an offset is refused. The 2026-12-08 trial's reference read such a value
//! in the host's own zone, so `dates.day("2026-12-15")` gave 2026-12-14 on a host set to
//! Australia/Sydney: a result that depends on the machine cannot be part of a definition.

use super::diagnostics::{Code, Diagnostic, Span};
use super::syntax::Function;
use super::value::Value;
use std::fmt::Debug;
use time::{Date, Month, OffsetDateTime, PrimitiveDateTime, Time, UtcOffset, Weekday};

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
    let sunday = last.checked_sub(time::Duration::days(i64::from(back)))?;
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

/// A parsed date argument: a calendar day, or an instant.
enum Moment {
    Day(Date),
    Instant(OffsetDateTime),
}

fn invalid(span: Span, what: &str) -> Diagnostic {
    let message = format!(
        "dates: {what}; expected YYYY-MM-DD or YYYY-MM-DDTHH:MM[:SS[.ffffff]] with Z or ±HH:MM"
    );
    Diagnostic::new(Code::ValueError, message, span)
}

/// Fixed-width ASCII digits at `text[at..at + width]`.
fn digits(text: &[u8], at: usize, width: usize) -> Option<u32> {
    let field = text.get(at..at + width)?;
    field
        .iter()
        .all(u8::is_ascii_digit)
        .then(|| field.iter().fold(0, |n, d| n * 10 + u32::from(d - b'0')))
}

fn parse(text: &str, span: Span) -> Result<Moment, Diagnostic> {
    let b = text.as_bytes();
    let malformed = || invalid(span, "not a date or a date-time");
    let (Some(year), Some(month), Some(day)) = (digits(b, 0, 4), digits(b, 5, 2), digits(b, 8, 2))
    else {
        return Err(malformed());
    };
    if b.get(4) != Some(&b'-') || b.get(7) != Some(&b'-') {
        return Err(malformed());
    }
    // Python's dates run from year 1 to 9999.
    let month = u8::try_from(month)
        .ok()
        .and_then(|m| Month::try_from(m).ok());
    let date = match (year, month) {
        (1..=9999, Some(month)) => Date::from_calendar_date(year as i32, month, day as u8).ok(),
        _ => None,
    }
    .ok_or_else(|| invalid(span, "no such calendar day"))?;
    if b.len() == 10 {
        return Ok(Moment::Day(date));
    }
    if b.get(10) != Some(&b'T') || b.get(13) != Some(&b':') {
        return Err(malformed());
    }
    let (Some(hour), Some(minute)) = (digits(b, 11, 2), digits(b, 14, 2)) else {
        return Err(malformed());
    };
    let mut at = 16;
    let (mut second, mut micro) = (0, 0);
    if b.get(at) == Some(&b':') {
        second = digits(b, at + 1, 2).ok_or_else(malformed)?;
        at += 3;
        if b.get(at) == Some(&b'.') {
            let width = b[at + 1..]
                .iter()
                .take_while(|c| c.is_ascii_digit())
                .count();
            if !(1..=6).contains(&width) {
                return Err(malformed());
            }
            micro = digits(b, at + 1, width).ok_or_else(malformed)? * 10u32.pow(6 - width as u32);
            at += 1 + width;
        }
    }
    let offset = match &b[at..] {
        [] => return Err(invalid(span, "a date-time needs an offset (Z or ±HH:MM)")),
        [b'Z'] => UtcOffset::UTC,
        [sign @ (b'+' | b'-'), _, _, b':', _, _] => {
            let (Some(h), Some(m)) = (digits(b, at + 1, 2), digits(b, at + 4, 2)) else {
                return Err(malformed());
            };
            if h > 23 || m > 59 {
                return Err(invalid(span, "offset out of range"));
            }
            let (h, m) = (h as i8, m as i8);
            let (h, m) = if *sign == b'-' { (-h, -m) } else { (h, m) };
            UtcOffset::from_hms(h, m, 0).map_err(|_| malformed())?
        }
        _ => return Err(malformed()),
    };
    let time = u8::try_from(hour)
        .ok()
        .zip(u8::try_from(minute).ok())
        .zip(u8::try_from(second).ok())
        .and_then(|((h, m), s)| Time::from_hms_micro(h, m, s, micro).ok())
        .ok_or_else(|| invalid(span, "no such time of day"))?;
    Ok(Moment::Instant(
        PrimitiveDateTime::new(date, time).assume_offset(offset),
    ))
}

/// The instant in local time. Fails when the zone cannot answer or the local date leaves
/// Python's range (CPython raises `OverflowError` for `9999-12-31T23:30Z` in Paris).
fn local(
    instant: OffsetDateTime,
    zone: &dyn Zone,
    span: Span,
) -> Result<OffsetDateTime, Diagnostic> {
    let overflow = || Diagnostic::new(Code::Overflow, "dates: local date out of range", span);
    // `to_offset` panics past year 9999 (`9999-12-31T23:30-01:00` is in year 10000 in UTC).
    let utc = instant
        .checked_to_offset(UtcOffset::UTC)
        .ok_or_else(overflow)?;
    let offset = zone.offset_at(utc).ok_or_else(|| {
        let message = "dates: the configured time zone has no rule for this instant";
        Diagnostic::new(Code::Unsupported, message, span)
    })?;
    instant
        .checked_to_offset(offset)
        .filter(|t| (1..=9999).contains(&t.year()))
        .ok_or_else(overflow)
}

fn moment(value: &Value, span: Span) -> Result<Moment, Diagnostic> {
    match value {
        Value::Date(d) => Ok(Moment::Day(*d)),
        Value::DateTime(t) => Ok(Moment::Instant(*t)),
        Value::Str(s) => parse(s, span),
        Value::None => Err(Diagnostic::new(
            Code::ValueError,
            "this value is None",
            span,
        )),
        _ => {
            let message = "dates: argument was not checked against these values";
            Err(Diagnostic::new(Code::Unchecked, message, span))
        }
    }
}

fn day(value: &Value, zone: &dyn Zone, span: Span) -> Result<Date, Diagnostic> {
    match moment(value, span)? {
        Moment::Day(d) => Ok(d),
        Moment::Instant(t) => Ok(local(t, zone, span)?.date()),
    }
}

/// Run one `dates.*` function on evaluated arguments.
pub fn call(
    function: Function,
    args: &[Value],
    zone: &dyn Zone,
    span: Span,
) -> Result<Value, Diagnostic> {
    let arg = |i: usize| args.get(i).unwrap_or(&Value::None);
    Ok(match function {
        Function::DatesDay => Value::Date(day(arg(0), zone, span)?),
        Function::DatesWeekday => {
            let weekday: Weekday = day(arg(0), zone, span)?.weekday();
            Value::Int(i64::from(weekday.number_days_from_monday()))
        }
        Function::DatesDaysBetween => {
            let (a, b) = (day(arg(0), zone, span)?, day(arg(1), zone, span)?);
            Value::Int((b - a).whole_days())
        }
        Function::DatesHour => match moment(arg(0), span)? {
            Moment::Instant(t) => Value::Int(i64::from(local(t, zone, span)?.hour())),
            Moment::Day(_) => return Err(invalid(span, "a date has no hour")),
        },
        _ => {
            let message = "not a dates function";
            return Err(Diagnostic::new(Code::Unchecked, message, span));
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(function: Function, args: &[&str]) -> Result<Value, Diagnostic> {
        let args: Vec<Value> = args.iter().map(|s| Value::Str((*s).into())).collect();
        call(function, &args, &PARIS, Span::new(0, 0))
    }

    #[test]
    fn n0_dates_follow_paris_summer_time() {
        use Function::{DatesDay, DatesDaysBetween, DatesHour, DatesWeekday};
        for (text, hour) in [
            ("2026-03-29T00:59:59Z", 1),
            ("2026-03-29T01:00:00Z", 3),
            ("2026-10-25T00:59:59.999999Z", 2),
            ("2026-10-25T01:00Z", 2),
            ("2026-10-25T02:00Z", 3),
            ("2026-12-08T18:30:00+01:00", 18),
            ("2026-12-08T23:30-05:00", 5),
            ("1996-03-31T01:00Z", 3),
        ] {
            assert_eq!(run(DatesHour, &[text]).unwrap(), Value::Int(hour), "{text}");
        }
        let day = |y, m, d| Value::Date(Date::from_calendar_date(y, m, d).unwrap());
        assert_eq!(
            run(DatesDay, &["2026-12-15"]).unwrap(),
            day(2026, Month::December, 15)
        );
        assert_eq!(
            run(DatesDay, &["2026-12-31T23:30Z"]).unwrap(),
            day(2027, Month::January, 1)
        );
        assert_eq!(run(DatesWeekday, &["2026-12-14"]).unwrap(), Value::Int(0));
        let between = run(DatesDaysBetween, &["2026-12-08T18:30+01:00", "2026-12-15"]);
        assert_eq!(between.unwrap(), Value::Int(7));
        let back = run(DatesDaysBetween, &["2028-03-01", "2028-02-28"]);
        assert_eq!(back.unwrap(), Value::Int(-2));
        for (text, code) in [
            ("2026-12-15T10:00", Code::ValueError),
            ("2026-12-15 10:00Z", Code::ValueError),
            ("2026-02-29", Code::ValueError),
            ("0000-01-01", Code::ValueError),
            ("2026-12-15T24:00Z", Code::ValueError),
            ("2026-12-15T10:00:60Z", Code::ValueError),
            ("2026-12-15T10:00+24:00", Code::ValueError),
            ("2026-12-15T10:00:00.1234567Z", Code::ValueError),
            ("2026-12-15t10:00z", Code::ValueError),
            ("１９９９-01-01", Code::ValueError),
            ("1995-07-01T12:00Z", Code::Unsupported),
            ("9999-12-31T23:30Z", Code::Overflow),
            ("9999-12-31T23:30:00-01:00", Code::Overflow),
        ] {
            assert_eq!(run(DatesHour, &[text]).unwrap_err().code, code, "{text}");
        }
        assert_eq!(
            run(DatesHour, &["2026-12-15"]).unwrap_err().code,
            Code::ValueError
        );
    }
}
