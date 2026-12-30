"""Generates the deterministic N0 differential cases and CPython's results for them.

Run from this directory, under the memory cap used for every CPython run of the project:

    systemd-run --user --scope -p MemoryMax=2G python3 generate.py

Writes `cases.jsonl`: a header line with the CPython and tz database versions and the default
`fields` values, then one case per line: expression, the `fields` it reads, `now`, CPython's
canonical result. The seed is fixed: the same CPython and tz database give the same file byte
for byte.

Case families: rounding ties, division and modulo, Unicode text, absent keys and list indexes,
dates around daylight-saving transitions, and random arithmetic and comparisons.
"""

import json
import random
import re
import struct
import sys
from datetime import datetime, timedelta, timezone
from pathlib import Path

from dates_ref import Dates

SEED = 20261209
rng = random.Random(SEED)


class Obj:
    """JSON object with attribute and key access to data only; an absent key reads as None."""

    __slots__ = ("_d",)

    def __init__(self, d):
        self._d = d

    def __getattr__(self, k):
        return wrap(self._d.get(k))

    def __getitem__(self, k):
        return wrap(self._d.get(k))


def wrap(v):
    if isinstance(v, dict):
        return Obj(v)
    if isinstance(v, list):
        return [wrap(x) for x in v]
    return v


def canon(v):
    if isinstance(v, bool):
        return f"bool:{v}"
    if isinstance(v, int):
        return f"int:{v}" if -(2**63) <= v < 2**63 else "bigint"
    if isinstance(v, float):
        return "float:%d" % struct.unpack("<Q", struct.pack("<d", v))[0]
    if isinstance(v, str):
        return "str:" + json.dumps(v)
    if v is None:
        return "none"
    if hasattr(v, "isoformat") and not hasattr(v, "hour"):
        return "date:" + v.isoformat()
    return "other:" + type(v).__name__


DATES = Dates()


def evaluate(expr, fields, now):
    env = {
        "__builtins__": {},
        "fields": wrap(fields),
        "now": datetime.fromisoformat(now),
        "dates": DATES,
        **{f.__name__: f for f in (len, abs, round, str, int, any, all)},
    }
    try:
        return canon(eval(expr, env))
    except Exception as e:  # noqa: BLE001 - the error kind is the result
        return "error:" + type(e).__name__


INTS = [0, 1, -1, 2, -2, 3, -7, 7, 10, 2**31, 2**53, 2**53 + 1, -(2**53) - 1, 2**62, 2**63 - 1, -(2**63)]
FLOATS = [0.0, -0.0, 0.5, -0.5, 1.5, -1.5, 2.5, -2.5, 3.5, 1.0, -1.0, 0.1, 1 / 3, 7.5, -7.5, 2.675,
          1e16, 9.2e18, -9.2e18, 5e-324, 2.0**53, 2.0**62, 1e-300, 4503599627370495.5]
TEXTS = ["", "a", "abc", "Société", "STRASSE", "straße", "İstanbul", "ΟΔΟΣ", "ὈΔΥΣΣΕΎΣ", "Σ", "aΣ",
         "aΣb", "ŉ", "ﬁ", "ǅ", "ǈ", "ß", "ẞ", "Ⅻ", "ⓐ", "ꭰ", "Ꭰ", "ჾ", "Ა", "e\u0301", "é", "🦀",
         "日本", "\u0130", "\u03a3\u0345", "ɷ", "ɼ", "\ua7ce", "\U00016ea0", "Ǳ", "ǲ", "ǳ", "ﬀ", "ʼn", "ʕΣ", "aΣ\u1acfb", "ΑΣ\u0345", "ʕ",
         "\u1e9e", "ǰ", "Ǆ", "tAb\t", "Ω", "ω", "K", "\u212a"]


def instant(rng):
    """An instant around a Paris daylight-saving change, or anywhere in 1990-2040."""
    if rng.random() < 0.6:
        year = rng.randint(1994, 2040)
        month = rng.choice([3, 10])
        last = datetime(year, month, 31, 1, tzinfo=timezone.utc)
        sunday = last - timedelta(days=(last.weekday() + 1) % 7)
        t = sunday + timedelta(seconds=rng.choice([-3601, -3600, -1, 0, 1, 3599, 3600, 86399]))
    elif rng.random() < 0.85:
        t = datetime(1990, 1, 1, tzinfo=timezone.utc) + timedelta(seconds=rng.randrange(50 * 365 * 86400))
    elif rng.random() < 0.8:
        # The tz database's far-future rule (after 2037) and the end of Python's date range.
        t = datetime(2038, 1, 1, tzinfo=timezone.utc) + timedelta(seconds=rng.randrange(62 * 365 * 86400))
    else:
        t = datetime(9999, 12, 31, 23, tzinfo=timezone.utc) - timedelta(seconds=rng.randrange(3 * 86400))
    minutes = rng.choice([0, 0, 0, 60, 120, -300, 330, 345, -570, 840, -720, 1439, -1439])
    tz = timezone(timedelta(minutes=minutes))
    try:
        return t.astimezone(tz)
    except OverflowError:  # the local time would pass year 9999
        return t


def text_of(t, rng):
    style = rng.random()
    if style < 0.15:
        return t.date().isoformat()
    base = t.strftime("%Y-%m-%dT%H:%M")
    if style < 0.6:
        base += t.strftime(":%S")
        if rng.random() < 0.3:
            base += "." + str(t.microsecond).rjust(6, "0")[: rng.randint(1, 6)]
    off = t.utcoffset()
    if off == timedelta(0) and rng.random() < 0.5:
        return base + "Z"
    m = int(off.total_seconds() // 60)
    return base + ("-" if m < 0 else "+") + f"{abs(m) // 60:02d}:{abs(m) % 60:02d}"


BAD_TEXTS = ["2026-12-15T10:00", "2026-12-15 10:00Z", "2026-02-29", "0000-01-01", "2026-12-15T24:00Z",
             "2026-12-15T10:00:60Z", "2026-12-15T10:00+24:00", "2026-12-15T10:00:00.1234567Z",
             "2026-12-15t10:00z", "2026-1-5", "20261215", "2026-W50-2", "", "9999-12-31T23:30Z",
             "9999-12-31", "0001-01-01", "1995-07-01T12:00Z", "2026-12-15T10:00:00+0100",
             "9999-12-31T23:30:00-01:00", "2026-12-15T10:00-00:00", "2026-12-15T10:00+23:59"]


def fields_input(rng):
    n = rng.randint(0, 3)
    f = {
        "i": rng.choice(INTS[:11]), "j": rng.choice(INTS[:11]),
        "x": rng.choice(FLOATS[:16]), "y": rng.choice(FLOATS[:16]),
        "s": rng.choice(TEXTS), "t": rng.choice(TEXTS),
        "nul": rng.choice([None, "", "x"]),
        "list": [{"v": rng.choice([None, 1, -3, 7]), "name": rng.choice(TEXTS)} for _ in range(n)],
        "tags": [rng.choice(TEXTS) for _ in range(rng.randint(0, 3))],
        "when": text_of(instant(rng), rng), "at": text_of(instant(rng), rng),
    }
    if rng.random() < 0.5:
        f["opt"] = rng.choice([0, 5, -2])
    if rng.random() < 0.1:
        f[rng.choice(["when", "at"])] = rng.choice(BAD_TEXTS)
    return f


# Values of the required fields an expression does not read; the header carries them so the
# engine side merges the same ones.
DEFAULTS = {"i": 0, "j": 0, "x": 0.0, "y": 0.0, "s": "", "t": "", "nul": None, "list": [], "tags": [],
            "when": "2026-12-08", "at": "2026-12-08T18:30:00+01:00"}


def prune(expr, fields):
    used = set(re.findall(r"fields(?:\.|\[')(\w+)", expr))
    return {k: v for k, v in fields.items() if k in used}


def ties(rng):
    x = rng.choice(["fields.x", "fields.y", "fields.x * 2", "fields.x + fields.y", "fields.i / 2"])
    return rng.choice([f"round({x})", f"int({x})", f"round({x}) == {x}", f"abs({x})", "round(fields.i)"])


def division(rng):
    a = rng.choice(["fields.i", "fields.j", "fields.x", "fields.y", "-7", "7", "1"])
    b = rng.choice(["fields.i", "fields.j", "fields.x", "fields.y", "-2", "2", "0"])
    return f"{a} {rng.choice(['/', '//', '%'])} {b}"


def unicode(rng):
    s, t = rng.sample(["fields.s", "fields.t", "fields.s.lower()", "fields.t.upper()"], 2)
    return rng.choice([f"len({s})", f"{s}.upper()", f"{s}.lower()", f"{s} == {t}", f"{s} < {t}",
                       f"{s} in {t}", f"{s}.startswith({t})", f"{s}.endswith({t})",
                       f"{s} in fields.tags", f"len({s}.upper()) - len({s})"])


def missing(rng):
    k = rng.randint(-4, 3)
    return rng.choice([
        "fields.opt is None", "fields.opt is not None and fields.opt > 2", "fields['opt'] is None",
        "fields.nul is None or fields.nul == ''", "fields.nul",
        f"fields.list[{k}].v is None", f"fields.list[{k}].name", f"fields.tags[{k}]",
        f"fields.list[{k}].v is not None and fields.list[{k}].v > 0",
        "any(t.v is not None and t.v > 5 for t in fields.list)",
        "all(t.v is None for t in fields.list)", "len(fields.list)", "fields.list[fields.j].name",
        "fields.opt if fields.opt is not None else -1",
    ])


def dst(rng):
    return rng.choice([
        "dates.hour(fields.at)", "dates.day(fields.at)", "dates.weekday(fields.at)",
        "dates.days_between(fields.when, fields.at)", "dates.days_between(now, fields.at)",
        "dates.day(fields.at) == dates.day(now)", "dates.hour(now)", "dates.day(now)",
        "dates.day(fields.when) < dates.day(fields.at)", "dates.weekday(now) < 5 and dates.hour(fields.at) < 10",
    ])


def operand(rng, d=0):
    r = rng.random()
    if d >= 3 or r < 0.45:
        return rng.choice(["fields.i", "fields.j", "fields.x", "fields.y"])
    if r < 0.6:
        return rng.choice(["0", "1", "2", "3", "7", "-1", "10"])
    if r < 0.7:
        return "-(" + operand(rng, d + 1) + ")"
    if r < 0.8:
        return rng.choice(["abs", "round", "int"]) + "(" + operand(rng, d + 1) + ")"
    return "(" + operand(rng, d + 1) + " " + rng.choice(["+", "-", "*", "/", "//", "%"]) + " " + operand(rng, d + 1) + ")"


def arithmetic(rng):
    e = operand(rng) + " " + rng.choice(["+", "-", "*", "/", "//", "%"]) + " " + operand(rng)
    if rng.random() < 0.4:
        e = "(" + e + ") " + rng.choice(["<", "<=", "==", "!=", ">", ">="]) + " " + operand(rng, 1)
    return e


def arithmetic_input(rng, f):
    f.update(i=rng.choice(INTS), j=rng.choice(INTS), x=rng.choice(FLOATS), y=rng.choice(FLOATS))
    return f


def main():
    families = [(ties, 200), (division, 400), (unicode, 600), (missing, 300), (dst, 800), (arithmetic, 700)]
    header = {
        "python": sys.version.split()[0],
        "tzdata": Path("/usr/share/zoneinfo/tzdata.zi").read_text().split("\n", 1)[0].removeprefix("# version "),
        "seed": SEED,
        "defaults": DEFAULTS,
    }
    with open("cases.jsonl", "w") as out:
        out.write(json.dumps(header) + "\n")
        for family, count in families:
            for _ in range(count):
                fields = fields_input(rng)
                if family is arithmetic:
                    fields = arithmetic_input(rng, fields)
                now = text_of(instant(rng), rng)
                while "T" not in now:
                    now = text_of(instant(rng), rng)
                now = datetime.fromisoformat(now.replace("Z", "+00:00")).isoformat()
                expr = family(rng)
                fields = prune(expr, fields)
                case = {"family": family.__name__, "expr": expr, "fields": fields, "now": now,
                        "cpython": evaluate(expr, {**DEFAULTS, **fields}, now)}
                out.write(json.dumps(case) + "\n")


if __name__ == "__main__":
    main()
