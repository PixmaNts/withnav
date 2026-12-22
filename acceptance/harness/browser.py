"""Runs a scenario of `browser/page.cjs` in the Chromium already installed, or says why not."""

import json
import os
import shutil
import subprocess
from pathlib import Path

HERE = Path(__file__).resolve().parent.parent
NAMES = ["chromium", "chromium-browser", "google-chrome", "google-chrome-stable", "chrome"]


def missing():
    """The browser to use and None, or None and what to install."""
    found = filter(None, map(shutil.which, NAMES))
    browser = os.environ.get("WITHNAV_TEST_BROWSER") or next(found, None)
    if not browser:
        return None, "no Chromium or Chrome on PATH; set WITHNAV_TEST_BROWSER"
    if not shutil.which("node"):
        return None, "no node on PATH"
    if not (HERE / "node_modules" / "playwright-core").is_dir():
        return None, f"playwright-core is not installed; run `npm ci` in {HERE}"
    return browser, None


def drive(report, world, scenario, proves, **inputs):
    """One line per check of `scenario`; one SKIP naming what it `proves` when it cannot run."""
    browser, reason = missing()
    if reason:
        report.skip(proves, reason)
        return
    shots = world.folder / "screenshots"
    shots.mkdir(exist_ok=True)
    asked = {"browser": browser, "scenario": scenario, "shots": str(shots), **inputs}
    child = world.spawn(
        ["node", HERE / "browser" / "page.cjs", json.dumps(asked)],
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    try:
        out, err = child.communicate(timeout=180)
    except subprocess.TimeoutExpired:
        world.stop(child)
        out, err = child.communicate()
        err = f"stopped after 180 s; {err}"
    else:
        world.stop(child)
    done = False
    for line in out.splitlines():
        said = json.loads(line)
        if said.get("done"):
            done = True
        else:
            report.check(said["name"], said["ok"], said["detail"])
    if not done:
        detail = err or f"exit {child.returncode}"
        report.check(f"the browser runs {scenario} to its end", False, detail)
