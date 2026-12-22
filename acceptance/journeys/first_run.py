"""From a new machine to the paired page, then the main screens over demonstration data."""

import json

from harness.browser import drive
from harness.fakes import Model
from harness.world import BEARER, Assistant, write_config


def run(report, world):
    refused = Assistant(world, "home")
    code, out, err = world.run("--home", refused.home, "serve", "--listen", "127.0.0.1:0")
    said = "error: the host-token credential or ASSISTANT_TOKEN must be set before serving\n"
    report.equal("serve without a token is refused with its reason", (code, out, err), (1, "", said))

    assistant = Assistant(world, "home").start()
    report.equal("with a token serve answers", assistant.get("health"), {"status": "ok"})
    report.equal(
        "a browser that is not paired reads nothing", assistant.status("GET", "tasks"), 401
    )
    link = assistant.pairing_link()
    report.check(
        "pair prints a link to this server", link.startswith(f"{assistant.url}/#pair="), link
    )
    drive(
        report,
        world,
        "firstStart",
        "the link opens the first-start screen in a browser",
        link=link,
    )
    link = assistant.pairing_link()
    exchange = {"code": link.split("#pair=")[1]}
    first = assistant.status("POST", "pair/exchange", exchange)
    second = assistant.status("POST", "pair/exchange", exchange)
    report.equal("a link works once", (first, second), (204, 401))
    report.equal("the paired client is the owner", assistant.get("session")["via"], "cookie")
    log = assistant.log.read_text()
    report.check("the token is never logged", BEARER not in log, log)
    report.equal("serve stops cleanly on SIGTERM", assistant.stop(), 0)

    demo = Assistant(world, "demo")
    code, out, err = demo.run("seed-demo")
    report.require("seed-demo fills a new home", code == 0, err)
    report.equal("it says what it added", json.loads(out)["tasks_created"], 3)
    # Without a chat model the page stays on its first-start screen; no model is ever called here.
    model = world.fake(Model())
    demo.env.update(write_config(demo.home, model))
    demo.start()
    drive(
        report,
        world,
        "mainScreens",
        "the main screens open at 360 and 1280 px in a browser",
        link=demo.pairing_link(),
        url=demo.url,
    )
    report.equal("no model was called", model.prompts + model.errors, [])
