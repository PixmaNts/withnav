#!/usr/bin/env python3
"""Runs the acceptance journeys of Bosco on a built binary. See README.md."""

import argparse
import importlib
import os
import shutil
import signal
import sys
import tempfile
import time
import traceback
from pathlib import Path

from harness.report import Report, Stop
from harness.world import World

JOURNEYS = ["first_run", "two_mornings", "backup_restore", "sign_in", "kept_answer", "own_page", "app_trial"]


def executable(path):
    return path.is_file() and os.access(path, os.X_OK)


def run(name, binary):
    report = Report(name)
    folder = Path(tempfile.mkdtemp(prefix=f"withnav-{name.replace('_', '-')}-"))
    world = World(binary, folder)
    started = time.monotonic()
    try:
        importlib.import_module(f"journeys.{name}").run(report, world)
    except Stop:
        pass
    except Exception as error:  # noqa: BLE001 - any surprise is a failed journey, and is said
        (folder / "traceback.txt").write_text(traceback.format_exc())
        report.check("the journey runs to its end", False, f"{type(error).__name__}: {error}")
    finally:
        world.close()
        if report.counts["FAIL"] or sys.exc_info()[0]:
            world.write_evidence()
            print(f"---- {name}: evidence kept in {folder}", flush=True)
        else:
            shutil.rmtree(folder)
    counts = ", ".join(f"{count} {verdict}" for verdict, count in report.counts.items())
    print(f"---- {name}: {counts}, {time.monotonic() - started:.0f} s", flush=True)
    return report.counts


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bosco", required=True, type=Path, help="the bosco binary to test")
    parser.add_argument("journeys", nargs="*", metavar="journey", help=", ".join(JOURNEYS))
    parser.add_argument(
        "--no-skip", action="store_true", help="fail when a check was skipped (before a release)"
    )
    arguments = parser.parse_args()
    unknown = [name for name in arguments.journeys if name not in JOURNEYS]
    if unknown:
        parser.error(f"unknown journey: {', '.join(unknown)} (known: {', '.join(JOURNEYS)})")
    binary = arguments.bosco.resolve()
    for needed in (binary, binary.with_name("bosco-n1-worker")):
        if not executable(needed):
            parser.error(f"missing or not executable: {needed}")

    # A stop asked from outside unwinds like Ctrl-C, so the processes started here are stopped.
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
    results = [run(name, binary) for name in arguments.journeys or JOURNEYS]
    total = {verdict: sum(counts[verdict] for counts in results) for verdict in results[0]}
    print(
        f"==== {total['PASS']} PASS, {total['FAIL']} FAIL, "
        f"{total['KNOWN']} KNOWN, {total['SKIP']} SKIP",
        flush=True,
    )
    return 1 if total["FAIL"] or (arguments.no_skip and total["SKIP"]) else 0


if __name__ == "__main__":
    sys.exit(main())
