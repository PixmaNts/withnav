"""Python reference of the N0 `dates` module, also available to N1 code.

Same contract as `crates/assistant-core/src/n0/dates.rs`, written independently on top of the tz
database (`zoneinfo`) so the differential test checks the engine's time-zone rule against it:

- text is either `YYYY-MM-DD` (that calendar day, whatever the zone) or
  `YYYY-MM-DDTHH:MM[:SS[.ffffff]]` followed by `Z` or `+HH:MM` / `-HH:MM`;
- a date-time without an offset raises ValueError: read in the host's zone, its day would depend
  on the machine;
- `day` gives the local calendar day, `weekday` its weekday (Monday is 0), `days_between(a, b)`
  the signed number of local calendar days from a to b, `hour` the local hour of an instant.
"""

import re
from datetime import date, datetime, timedelta, timezone
from zoneinfo import ZoneInfo

_DAY = re.compile(r"(\d{4})-(\d{2})-(\d{2})", re.ASCII)
_INSTANT = re.compile(
    r"(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2})(?::(\d{2})(?:\.(\d{1,6}))?)?(Z|[+-]\d{2}:\d{2})?",
    re.ASCII,
)


class Dates:
    def __init__(self, zone="Europe/Paris"):
        self._zone = ZoneInfo(zone)

    def _moment(self, x):
        """A date, or an aware datetime."""
        if isinstance(x, datetime):
            if x.tzinfo is None:
                raise ValueError("a date-time needs an offset")
            return x
        if isinstance(x, date):
            return x
        if not isinstance(x, str):
            raise TypeError("dates functions take a date, a datetime or a string")
        m = _DAY.fullmatch(x)
        if m:
            return date(*map(int, m.groups()))
        m = _INSTANT.fullmatch(x)
        if not m:
            raise ValueError("not a date or a date-time")
        y, mo, d, h, mi, s, frac, off = m.groups()
        if off is None:
            raise ValueError("a date-time needs an offset")
        if off == "Z":
            tz = timezone.utc
        else:
            oh, om = int(off[1:3]), int(off[4:6])
            if oh > 23 or om > 59:
                raise ValueError("offset out of range")
            delta = timedelta(hours=oh, minutes=om)
            tz = timezone(-delta if off[0] == "-" else delta)
        micro = int(frac.ljust(6, "0")) if frac else 0
        return datetime(int(y), int(mo), int(d), int(h), int(mi), int(s or 0), micro, tzinfo=tz)

    def _local(self, instant):
        return instant.astimezone(self._zone)

    def day(self, x):
        m = self._moment(x)
        return self._local(m).date() if isinstance(m, datetime) else m

    def weekday(self, x):
        return self.day(x).weekday()

    def days_between(self, a, b):
        a = self.day(a)
        b = self.day(b)
        return (b - a).days

    def hour(self, x):
        m = self._moment(x)
        if not isinstance(m, datetime):
            raise ValueError("a date has no hour")
        return self._local(m).hour
