"""From a new machine to the paired page, then the main screens over a few tasks."""

from harness.browser import drive
from harness.fakes import Model
from harness.world import BEARER, Bosco, write_config


def run(report, world):
    refused = Bosco(world, "home")
    code, out, err = world.run("--home", refused.home, "serve", "--listen", "127.0.0.1:0")
    said = "error: the host-token credential or BOSCO_TOKEN must be set before serving\n"
    report.equal("serve without a token is refused with its reason", (code, out, err), (1, "", said))

    bosco = Bosco(world, "home").start()
    report.equal("with a token serve answers", bosco.get("health"), {"status": "ok"})
    report.equal(
        "a browser that is not paired reads nothing", bosco.status("GET", "tasks"), 401
    )
    link = bosco.pairing_link()
    report.check(
        "pair prints a link to this server", link.startswith(f"{bosco.url}/#pair="), link
    )
    drive(
        report,
        world,
        "firstStart",
        "the link opens the first-start screen in a browser",
        link=link,
    )
    link = bosco.pairing_link()
    exchange = {"code": link.split("#pair=")[1]}
    first = bosco.status("POST", "pair/exchange", exchange)
    second = bosco.status("POST", "pair/exchange", exchange)
    report.equal("a link works once", (first, second), (204, 401))
    report.equal("the paired client is the owner", bosco.get("session")["via"], "cookie")
    log = bosco.log.read_text()
    report.check("the token is never logged", BEARER not in log, log)
    report.equal("serve stops cleanly on SIGTERM", bosco.stop(), 0)

    filled = Bosco(world, "filled")
    # Without a chat model the page stays on its first-start screen; no model is ever called here.
    model = world.fake(Model())
    filled.env.update(write_config(filled.home, model))
    filled.start().pair()
    for title in ("Payer la facture EDF", "Renouveler l’assurance", "Suivre le colis"):
        filled.request("POST", "tasks", {"title": title, "category": "essai"})
    drive(
        report,
        world,
        "mainScreens",
        "the main screens open at 360 and 1280 px in a browser",
        link=filled.pairing_link(),
        url=filled.url,
    )
    report.equal("no model was called", model.prompts + model.errors, [])
