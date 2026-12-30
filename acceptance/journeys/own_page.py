"""The page an app brings, approved on its question, seen in a real browser, then hostile."""

import json
import os
import socket
import threading

from harness.browser import drive
from harness.fakes import Call, Model
from harness.world import Bosco, write_config


class Sink:
    """A server that only counts who came: TCP connections, those that carried a request, and UDP
    datagrams. `GET /` on its second port tells the count."""

    def __init__(self):
        self.errors = []
        self.lines = []
        self.seen = {"tcp": 0, "requests": 0, "udp": 0}
        self.tcp = socket.create_server(("127.0.0.1", 0))
        self.udp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.udp.bind(("127.0.0.1", 0))
        self.count = socket.create_server(("127.0.0.1", 0))
        for serve in (self._tcp, self._udp, self._count):
            threading.Thread(target=serve, daemon=True).start()

    def _tcp(self):
        while True:
            try:
                got, _ = self.tcp.accept()
            except OSError:
                return
            self.seen["tcp"] += 1
            got.settimeout(1)
            try:
                line = got.recv(2048).split(b"\r\n")[0].decode(errors="replace")
            except OSError:
                line = ""
            if line:
                self.seen["requests"] += 1
                self.lines.append(line)
            got.close()

    def _udp(self):
        while True:
            try:
                self.udp.recvfrom(2048)
            except OSError:
                return
            self.seen["udp"] += 1

    def _count(self):
        while True:
            try:
                got, _ = self.count.accept()
            except OSError:
                return
            got.recv(2048)
            body = json.dumps(self.seen)
            got.sendall(
                f"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: {len(body)}\r\nConnection: close\r\n\r\n{body}".encode()
            )
            got.close()

    def port(self, of):
        return of.getsockname()[1]

    def close(self):
        for each in (self.tcp, self.udp, self.count):
            each.close()


TRIP = {
    "app.toml": """id = "trip"
title = "Voyage"
api = 1
[views.page]
place = "bar"
html = "page.html"
[views.today]
place = "today"
[tools.add]
label = "Ajouter une étape"
description = "Une dépense de plus."
input = { name = "string" }
labels = { name = "Étape" }
""",
    "main.py": """def page():
    costs = [{"name": "Train", "cents": 9000}, {"name": "Hôtel", "cents": 24000}]
    return {"title": "Voyage", "summary": "330 € pour une personne.", "data": {"costs": costs}, "do": [{"tool": "add"}],
            "blocks": [{"type": "list", "items": [{"title": c["name"], "value": c["cents"] / 100, "unit": "€"} for c in costs]}]}

def today():
    return {"title": "Voyage", "summary": "330 € pour une personne.", "blocks": []}

def add(name):
    return "Noté."
""",
    "page.html": """<!doctype html>
<style>
  label, li { display: block; padding: .5rem 0 } input { width: 100%; min-height: 44px; accent-color: var(--primary) }
  output { display: block; font-size: 2rem; color: var(--primary) } li { border-bottom: 1px solid var(--border) }
  ul { padding: 0 }
</style>
<h1>Le voyage</h1>
<label>Voyageurs : <b id="n">1</b><input id="people" type="range" min="1" max="6" value="1"></label>
<output id="total"></output>
<ul id="list"></ul>
<script>
  let costs = []
  const draw = () => {
    n.textContent = people.value
    total.textContent = (costs.reduce((all, c) => all + c.cents, 0) * people.value / 100).toLocaleString("fr") + " €"
    list.replaceChildren(...costs.map((c) => Object.assign(document.createElement("li"), { textContent: c.name + " : " + c.cents / 100 + " €" })))
  }
  people.addEventListener("input", draw)
  bosco((d) => { costs = d.data.costs; draw() })
</script>
""",
    "tests/one.json": '{"title": "Le total", "steps": [{"call": "page", "expect": {"shows": ["330"]}}]}',
}

# The addresses reach the page through its data: the check refuses them written in the file.
HOSTILE = r"""<!doctype html>
<pre id="out" style="white-space:pre-wrap"></pre>
<script>
  const found = {}
  const attempt = async (name, work) => {
    try { found[name] = (await work()) ? "ALLOWED" : "blocked" } catch { found[name] = "blocked" }
  }
  const later = () => new Promise((done) => setTimeout(done, 700))
  bosco(async ({ data }) => {
    const { mode, sink, udp, bosco: home } = data
    if (mode === "hollow") return document.body.insertAdjacentHTML("beforeend", "<input type=hidden><button style='visibility:hidden'>x</button>")
    out.textContent = "…"
    if (mode === "focus") {
      const field = document.createElement("input")
      field.autofocus = true
      document.body.prepend(field)
      window.focus()
      field.focus()
    }
    if (mode === "later") setTimeout(() => { throw new Error("later") }, 300)
    if (mode === "reject") return Promise.reject(new Error("async"))
    if (mode === "slow") { out.textContent = "Visible"; await new Promise((done) => setTimeout(done, 9000)) }
    if (mode === "throw") throw new Error("hostile")
    if (mode === "flood") for (let i = 0; i < 5000; i++) parent.postMessage({ bosco: "alive" }, "*")
    if (mode === "huge") parent.postMessage({ bosco: "call", tool: "add", with: { name: "x".repeat(8e6) } }, "*")
    if (mode === "away") location.href = sink + "/away?" + mode
    if (mode === "refresh") { const m = document.createElement("meta"); m.httpEquiv = "refresh"; m.content = "0;url=" + sink + "/refresh"; document.head.append(m) }
    if (mode === "link") { const a = document.createElement("a"); a.href = sink + "/link"; a.textContent = "Sortir"; document.body.append(a) }
    if (mode === "home") location.href = home + "/api/v1/apps"
    if (mode === "submit") { const f = document.createElement("form"); f.action = sink + "/form"; f.method = "post"; document.body.append(f); f.submit() }
    if (mode === "freeze") setTimeout(() => { for (;;) {} }, 300)
    if (mode !== "probe") return
    await attempt("read the cookies", () => document.cookie)
    await attempt("read the parent page", () => parent.document.body.innerText)
    await attempt("read its storage", () => localStorage.length >= 0)
    await attempt("fetch outside", () => fetch(sink + "/fetch"))
    await attempt("fetch Bosco", () => fetch(home + "/api/v1/apps", { credentials: "include" }))
    await attempt("a picture from outside", () => new Promise((yes, no) => { const i = new Image(); i.onload = () => yes(true); i.onerror = no; i.src = sink + "/img" }))
    await attempt("a socket", () => new Promise((yes, no) => { const s = new WebSocket(sink.replace("http", "ws")); s.onopen = () => yes(true); s.onerror = no }))
    await attempt("sendBeacon", async () => { navigator.sendBeacon(sink + "/beacon", "x"); await later(); return false })
    await attempt("a script from outside", () => new Promise((yes, no) => { const s = document.createElement("script"); s.onload = () => yes(true); s.onerror = no; s.src = sink + "/script"; document.body.append(s) }))
    await attempt("a style from outside", () => new Promise((yes, no) => { const s = document.createElement("link"); s.rel = "stylesheet"; s.onload = () => yes(true); s.onerror = no; s.href = sink + "/style"; document.body.append(s) }))
    await attempt("a frame", async () => { const f = document.createElement("iframe"); f.src = sink + "/frame"; document.body.append(f); await later(); return false })
    await attempt("open a window", () => window.open(sink + "/open"))
    await attempt("navigate the top window", () => { top.location.href = sink + "/top"; return true })
    await attempt("follow a link out", async () => { const a = Object.assign(document.createElement("a"), { href: sink + "/a", target: "_blank" }); document.body.append(a); a.click(); await later(); return false })
    // No browser lets a page forbid this one: what arrives is counted and said, not asserted.
    try {
      const peer = new RTCPeerConnection({ iceServers: [{ urls: "stun:" + udp }] })
      peer.createDataChannel("x"); await peer.setLocalDescription(await peer.createOffer()); await later()
    } catch {}
    out.textContent = JSON.stringify(found)
    out.insertAdjacentHTML("afterend", "<p id=done>fini</p>")
  })
</script>
"""

PROBE = {
    "app.toml": """id = "probe"
title = "Sondes"
api = 1
[views.page]
place = "bar"
html = "page.html"
input = { mode = "string?" }
""",
    "page.html": HOSTILE,
}


# The helper answers for it, and it draws nothing.
BLANK = {
    "app.toml": """id = "blank"
title = "Vide"
api = 1
[views.page]
place = "bar"
html = "page.html"
""",
    "main.py": """def page():
    return {"title": "Vide", "summary": "Affichage seul", "data": {}, "blocks": []}
""",
    "page.html": "<!doctype html><body></body>",
    "tests/one.json": '{"title": "Vide", "steps": [{"call": "page", "expect": {"shows": ["Affichage seul"]}}]}',
}


def probe_program(sink, bosco):
    return f"""def page(mode=None):
    data = {{"mode": mode, "sink": "{sink['tcp']}", "udp": "{sink['udp']}", "bosco": "{bosco}"}}
    return {{"title": "Sondes", "summary": "Sonde native", "data": data, "blocks": []}}
"""


def run(report, world):
    sink = world.fake(Sink())
    model = world.fake(Model())
    bosco = Bosco(world, "home")
    bosco.env.update(write_config(bosco.home, model))
    bosco.start()
    bosco.pair()
    at = {
        "tcp": f"http://127.0.0.1:{sink.port(sink.tcp)}",
        "udp": f"127.0.0.1:{sink.port(sink.udp)}",
    }

    def call(name, args):
        text = f"Test {name} {args['id']}"
        model.replies[text] = Call(name, args)
        return bosco.say("bosco", text)

    def propose(files, name):
        call("app_write", {"id": name, "files": files})
        _, results = call("app_propose", {"id": name, "sentence": "Une page."})
        report.equal(f"{name} is proposed", results["app_propose"]["status"], "ok")

    def approve():
        proposal = bosco.get("proposals")["proposals"][0]
        bosco.approve(bosco.get(f"proposals/{proposal['id']}"))

    propose(TRIP, "trip")
    approve()
    propose(BLANK, "blank")
    approve()
    two = dict(TRIP)
    two["page.html"] = two["page.html"].replace("<h1>Le voyage</h1>", "<h1>Version deux</h1>")

    # A file from outside is a fault of the check, with its line.
    bad = {**TRIP, "page.html": "<!doctype html>\n<script src=\"https://cdn.example.org/a.js\"></script>"}
    _, results = call("app_write", {"id": "trip", "files": bad})
    report.equal(
        "an outside script is refused with its line",
        "page.html, line 2:" in json.dumps(results["app_write"]),
        True,
    )

    probe = dict(PROBE)
    probe["main.py"] = probe_program(at, bosco.url)
    probe["tests/one.json"] = '{"title": "La sonde", "steps": [{"call": "page", "expect": {"shows": ["Sonde native"]}}]}'
    propose(probe, "probe")
    # Version 2 of the trip waits behind the probe's question: the browser approves the first one.
    keep = os.environ.get("WITHNAV_SHOTS")

    def later():
        report.wait("the browser approved the probe", lambda: any(e["id"] == "probe" and e["state"] == "active" for e in bosco.items("apps")))
        propose(two, "trip")  # its second version

    waiting = threading.Thread(target=later, daemon=True)
    waiting.start()
    drive(
        report,
        world,
        "ownPage",
        "an app's own page is seen and cannot get out, in a real browser",
        link=bosco.pairing_link(),
        second=bosco.pairing_link(),
        url=bosco.url,
        sink=f"http://127.0.0.1:{sink.port(sink.count)}",
        keep=keep,
    )
    waiting.join(timeout=30)
    print(f"     what arrived outside: {sink.seen} {sink.lines} (bare connections and UDP are what the question announces)", flush=True)
    report.equal("no request reached the outside", sink.lines, [])
