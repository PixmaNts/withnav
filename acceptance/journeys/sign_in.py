"""The ways in: a link, a password, an identity provider, behind an HTTPS proxy, after a restore, and with none at all."""

import http.cookiejar
import json
import ssl
import urllib.request

from harness import provider, proxy
from harness.browser import drive, missing
from harness.fakes import Call, Model
from harness.world import Bosco, write_config

EMAIL = "owner@example.com"
FIRST = "a first long sentence"
SECOND = "another long sentence"
NO_AUTHENTICATION = "--dangerously-disable-authentication"


def home(world, name, model):
    """A home whose page opens on its main screens: with no model it stays on the first start."""
    bosco = Bosco(world, name)
    bosco.env.update(write_config(bosco.home, model))
    return bosco


def ways(bosco):
    return [way["kind"] for way in bosco.get("sign-in")["ways"]]


def run(report, world):
    reason = missing()[1]
    if reason:
        report.skip("signing in, behind a proxy, after a restore and with no authentication", reason)
        return
    model = world.fake(Model())
    # What one browser holds, handed to later ones: a browser that stays connected.
    connected = world.folder / "connected-browser.json"

    source = home(world, "home", model)
    # The provider's client secret is kept in the vault, which needs its key.
    code, _, err = source.run("vault", "init")
    report.require("the secrets vault is created", code == 0, err)
    source.start()
    report.equal("the password is off at first: the one way in is a link", ways(source), ["link"])
    drive(
        report,
        world,
        "password",
        "the password is turned on, used and replaced in a browser",
        url=source.url,
        link=source.pairing_link(),
        replacing=source.pairing_link(),
        email=EMAIL,
        first=FIRST,
        second=SECOND,
        state=str(connected),
    )
    report.require("a browser stayed connected", connected.is_file(), "the browser saved nothing")

    # What a browser signed in at the provider holds.
    linked = world.folder / "provider-browser.json"
    identity = at_a_provider(report, world, source, linked)

    behind_a_proxy(report, world, model)

    backup = world.folder / "backup"
    code, _, err = source.run("backup", backup)
    report.require("a backup is taken with a browser connected", code == 0, err)
    copy = Bosco(world, "restored", source.env)
    code, _, err = world.run("restore", backup, "--home", copy.home)
    report.require("restore fills a new home", code == 0, err)
    copy.start()
    if identity:
        identity.start()
        # A copy at another address is one more callback address to register.
        identity.callbacks.append(callback(copy.url))
    drive(
        report,
        world,
        "restored",
        "after a restore the connected browser must sign in again",
        url=source.url,
        restored=copy.url,
        email=EMAIL,
        second=SECOND,
        state=str(connected),
        linked=str(linked) if identity else None,
        owner=provider.OWNER,
    )
    copy.stop()

    without_authentication(report, world, source, connected)
    report.equal("the fakes got only expected requests", world.unexpected(), [])


def callback(url):
    return f"{url}/api/v1/sign-in/oidc/callback"


def at_a_provider(report, world, bosco, linked):
    """Sets a provider up and signs in there, then stops it; returns it, to be started again."""
    # The same `openssl` as the proxy's certificate signs the provider's tokens.
    reason = proxy.missing()
    if reason:
        report.skip("signing in at an identity provider", reason)
        return None
    identity = world.fake(provider.Provider(world.folder))
    identity.callbacks.append(callback(bosco.url))
    drive(
        report,
        world,
        "identityProvider",
        "a provider is set up, an identity linked and used in a browser",
        url=bosco.url,
        link=bosco.pairing_link(),
        issuer=identity.url,
        clientId=provider.CLIENT,
        secret=provider.SECRET,
        callback=callback(bosco.url),
        owner=provider.OWNER,
        other=provider.OTHER,
        state=str(linked),
    )
    report.require("a browser signed in at the provider", linked.is_file(), "it saved nothing")
    identity.stop()
    drive(
        report,
        world,
        "providerStopped",
        "with the provider stopped the other ways still work",
        url=bosco.url,
        link=bosco.pairing_link(),
        issuer=identity.url,
        email=EMAIL,
        second=SECOND,
    )
    # Started again, Bosco knows nothing of the provider any more.
    bosco.stop()
    bosco.start()
    drive(
        report,
        world,
        "providerStillStopped",
        "Bosco starts without its provider",
        url=bosco.url,
    )
    return identity


def behind_a_proxy(report, world, model):
    reason = proxy.missing()
    if reason:
        report.skip("Bosco works behind an HTTPS proxy", reason)
        return
    front = world.fake(proxy.Proxy(world.folder))
    bosco = home(world, "proxied", model)
    bosco.start()
    bosco.stop()
    bosco.start("--public-origin", front.url, "--trusted-proxy", "127.0.0.1")
    direct = bosco.url
    front.upstream = int(direct.rsplit(":", 1)[1])

    # The same HTTP client as elsewhere, at the public address and trusting the proxy's certificate.
    bosco.url = front.url
    bosco.opener = urllib.request.build_opener(
        urllib.request.ProxyHandler({}),
        urllib.request.HTTPSHandler(
            context=ssl.create_default_context(cafile=str(front.certificate))
        ),
        urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()),
    )
    drive(
        report,
        world,
        "behindProxy",
        "a browser pairs, changes a setting and signs in through the proxy",
        url=front.url,
        direct=direct,
        link=bosco.pairing_link(),
        email=EMAIL,
        first=FIRST,
        browserAddress=proxy.BROWSER_ADDRESS,
        insecure=True,
    )

    bosco.pair()
    sentence = "Relis le tableau trois fois."
    # The third identical read in a row is confirmed by the owner, whatever the rules allow.
    read = {"state": "todo"}
    third = Call("tasks_read", read)
    model.replies[sentence] = Call("tasks_read", read, then=Call("tasks_read", read, then=third))
    # `say` answers the question while the stream is open: an answer held until its end would never
    # show the question, and the turn would not end.
    asked, results = bosco.say("bosco", sentence)
    report.check(
        "through the proxy a conversation shows its question while the turn waits, then finishes",
        asked == ["tasks_read"] and "tasks_read" in results,
        f"asked {asked}, results {results}",
    )
    route = "personas/bosco/conversations"
    conversation = bosco.request("POST", route, {})["session_id"]
    with bosco.open("GET", f"{route}/{conversation}/events") as stream:
        told = (stream.headers["X-Accel-Buffering"], stream.headers["Content-Type"])
    report.equal("the stream tells a proxy not to hold it back", told, ("no", "text/event-stream"))
    bosco.stop()


def without_authentication(report, world, bosco, connected):
    bosco.stop()
    already = bosco.log.stat().st_size
    bosco.start(NO_AUTHENTICATION)

    def terminal():
        return bosco.log.read_bytes()[already:].decode(errors="replace")

    said = terminal()
    report.check(
        "started with the flag, the terminal warns that whoever reaches the address is in control",
        "WARNING: AUTHENTICATION IS OFF" in said
        and f"Whoever can reach {bosco.url} controls Bosco" in said,
        said,
    )
    report.equal(
        "health says authentication is off", bosco.get("health/detail")["authentication"], "off"
    )
    drive(report, world, "open", "the page opens without a link, under a notice", url=bosco.url)

    def under(host):
        return bosco.status("GET", "tasks", headers={"Host": host} if host else None)

    report.equal(
        "a request under another Host name is refused, under its own it is served",
        (under("other.example"), under(None)),
        (403, 200),
    )

    bosco.stop()
    already = bosco.log.stat().st_size
    bosco.start()
    report.check(
        "started again without the flag, no warning is printed",
        "AUTHENTICATION IS OFF" not in terminal(),
        terminal(),
    )
    drive(
        report,
        world,
        "stillConnected",
        "the browser connected before is still connected",
        url=bosco.url,
        state=str(connected),
    )
