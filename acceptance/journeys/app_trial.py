"""An app trial asks before reaching a new site, and shows what it could read."""

import http.server
import json
import threading

from harness.fakes import Call, Model
from harness.world import Bosco, write_config


class Site:
    def __init__(self):
        self.errors = []
        self.requests = []
        site = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass

            def do_GET(self):
                site.requests.append(self.path)
                body = b"Bonjour du site"
                self.send_response(200)
                self.send_header("Content-Type", "text/plain")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.url = f"http://127.0.0.1:{self.server.server_port}"
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def close(self):
        self.server.shutdown()
        self.server.server_close()


def run(report, world):
    site = world.fake(Site())
    model = world.fake(Model())
    bosco = Bosco(world, "home")
    bosco.env.update(write_config(bosco.home, model))
    bosco.start()
    bosco.pair()

    def call(name, args, **options):
        text = f"Test {name} {args['id']}"
        model.replies[text] = Call(name, args)
        return bosco.say("bosco", text, **options)

    for app, decision in (("sans-site", "deny"), ("avec-site", "allow_once")):
        manifest = f'id = "{app}"\ntitle = "Site"\napi = 1\n[reach]\nfetch = ["{site.url}"]\n[views.page]\nplace = "bar"\n'
        program = f'''def page():
    try:
        text = fetch("{site.url}/")
    except OSError as error:
        text = str(error)
    return {{"title": "Site", "summary": text, "blocks": []}}
'''
        test = json.dumps({"title": "Page", "steps": [{"call": "page", "fetch": {"*": "Bonjour du site"}, "expect": {"shows": "Bonjour du site"}}]})
        call("app_write", {"id": app, "files": {"app.toml": manifest, "main.py": program, "tests/page.json": test}})
        question = f"Les essais de l’app « {app} » peuvent-ils joindre {site.url} avec vos données ?"

        def before(payload):
            report.equal(f"{app}: question names the site", question in json.dumps(payload, ensure_ascii=False), True)
            report.equal(f"{app}: nothing reached the site before the answer", site.requests, [])

        asked, _ = call("app_allow", {"id": app, "origin": site.url, "question": question}, decision=decision, before_answer=before)
        report.equal(f"{app}: permission was requested", asked, ["app_allow"])
        call("app_try", {"id": app, "call": "page"})
        call("app_propose", {"id": app, "sentence": "Lit un site."})
        proposals = bosco.get("proposals")["proposals"]
        proposal = next(p for p in proposals if p.get("target") == app)
        evidence = bosco.get(f"proposals/{proposal['id']}")["app"]["evidence"]
        pages = [show["display"]["summary"] for show in evidence["shows"] if show["view"] == "page" and show["from"] == "real"]
        if decision == "deny":
            report.equal("the refused trial did not reach the site", site.requests, [])
            report.equal("the proposal says the site was not reached", site.url.removeprefix("http://") in evidence.get("withheld", []), True)
            report.equal("the proposal shows the page without the site", len(pages) == 1 and "pas encore approuvé" in pages[0], True)
        else:
            report.equal("the allowed trial reached the site", bool(site.requests), True)
            report.equal("the proposal shows the site's answer", pages, ["Bonjour du site"])
