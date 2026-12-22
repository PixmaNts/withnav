"""What a journey says: one line per check, and a wait on a condition instead of a sleep."""

import time


class Stop(Exception):
    """The journey cannot go on; the reason is already printed."""


class Report:
    def __init__(self, journey):
        self.journey = journey
        self.counts = {"PASS": 0, "FAIL": 0, "KNOWN": 0, "SKIP": 0}

    def _say(self, verdict, name, detail=""):
        self.counts[verdict] += 1
        detail = " ".join(str(detail).split())
        if len(detail) > 1500:
            detail = detail[:1500] + "…"
        print(f"{verdict} {self.journey}: {name}" + (f" ({detail})" if detail else ""), flush=True)

    def check(self, name, ok, detail=""):
        """Prints PASS, or FAIL with `detail`, and lets the journey go on."""
        self._say("PASS" if ok else "FAIL", name, "" if ok else detail)
        return bool(ok)

    def equal(self, name, got, expected):
        return self.check(name, got == expected, f"expected {expected!r}, got {got!r}")

    def require(self, name, ok, detail=""):
        """Like `check`, but what follows makes no sense without it."""
        if not self.check(name, ok, detail):
            raise Stop

    def known_failure(self, name, defect, read, until=bool, seconds=10):
        """A check the product fails today: KNOWN with the `defect`, which does not fail the run.
        Once it always passes, use `wait` instead."""
        try:
            wait_for(name, read, until, seconds)
        except TimeoutError:
            self._say("KNOWN", name, defect)
        else:
            self._say("PASS", f"{name} [was a known failure; if it always passes, use `wait`]")

    def skip(self, name, reason):
        self._say("SKIP", name, reason)

    def wait(self, name, read, until=bool, seconds=30):
        """Reads again until `until(value)` holds: PASS and the value, or FAIL and the end."""
        try:
            value = wait_for(name, read, until, seconds)
        except TimeoutError as error:
            self._say("FAIL", name, error)
            raise Stop from None
        self._say("PASS", name)
        return value


def wait_for(what, read, until=bool, seconds=30):
    deadline = time.monotonic() + seconds
    while True:
        value = read()
        if until(value):
            return value
        if time.monotonic() > deadline:
            raise TimeoutError(f"{what}: not within {seconds} s, last seen {value!r}")
        time.sleep(0.1)
