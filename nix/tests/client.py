"""A browser on Bosco's page for the shell of a virtual machine, and the model Bosco talks to there.

Built on the acceptance harness, whose client and fakes know the routes and the provider's protocol.
"""

import http.cookiejar
import http.server
import json
import os
import pathlib
import sys
import time
import urllib.request
from types import SimpleNamespace

from harness.fakes import Call, Model
from harness.world import Assistant, write_config

MODEL_PORT = 8900
COOKIES = pathlib.Path.home() / ".bosco-cookies"
SHELL = "Lance cette commande : "
COUNT = "Compte jusqu’à cinq."


class Provider(Model):
    """Calls the shell with the command it is asked to run, and counts slowly."""

    def _chat(self, body):
        said = [m["content"] for m in body["messages"] if m["role"] == "user"][-1]
        if not isinstance(said, str):
            said = " ".join(part.get("text", "") for part in said)
        if COUNT in said:
            return 200, "text/event-stream", self.count()
        if SHELL in said:
            command = json.loads(said.split(SHELL)[1])
            self.replies = {SHELL: Call("bash", {"command": command})}
        return super()._chat(body)

    @staticmethod
    def count():
        for number in range(1, 6):
            delta = {"index": 0, "finish_reason": None, "delta": {"content": f"{number} "}}
            yield f"data: {json.dumps({'choices': [delta]})}\n\n".encode()
            time.sleep(0.7)
        end = {"choices": [{"index": 0, "finish_reason": "stop", "delta": {}}]}
        yield f"data: {json.dumps(end)}\n\ndata: [DONE]\n\n".encode()


def serve_model():
    provider = Provider()

    class Handler(http.server.BaseHTTPRequestHandler):
        def do_POST(self):
            body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            status, kind, answer = provider.answer(self.path, self.headers, body)
            self.send_response(status)
            self.send_header("Content-Type", kind)
            self.end_headers()
            for piece in [answer] if isinstance(answer, bytes) else answer:
                self.wfile.write(piece)
                self.wfile.flush()

        def do_GET(self):
            self.send_response(200)
            self.end_headers()
            self.wfile.write(b"reached")

    # The port must be the same after a reboot, which the harness's own fakes do not need.
    http.server.ThreadingHTTPServer(("127.0.0.1", MODEL_PORT), Handler).serve_forever()


class Browser(Assistant):
    """The harness's client, with cookies that outlive the command."""

    def __init__(self, url):
        self.url = url
        self.jar = http.cookiejar.LWPCookieJar(COOKIES)
        if COOKIES.exists():
            self.jar.load(ignore_discard=True)
        self.opener = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(self.jar))

    def pair_with(self, link):
        self.request("POST", "pair/exchange", {"code": link.split("#pair=")[1]})
        self.jar.save(ignore_discard=True)

    def shell(self, command):
        """The result of `command` in the Coordinator's shell, allowed once."""
        groups = self.get("personas/coordinator/definition")["tools"]
        shell = next(group for group in groups if group["id"] == "shell")
        if not any(tool["granted"] for tool in shell["tools"]):
            self.grant("coordinator", tool_group=("shell", "bash"))
        asked, results = self.say("coordinator", SHELL + json.dumps(command))
        return {"asked": asked, "result": results.get("bash")}

    def count(self):
        """When each piece of a slow answer arrived, in seconds after the first."""
        route = "personas/coordinator/conversations"
        route += "/" + self.request("POST", route, {})["session_id"]
        body = {"content": [{"type": "text", "text": COUNT}]}
        arrived = []
        # Pieces of text are never sent again: the stream is open before the question is asked.
        with self.open("GET", f"{route}/events", headers={"Last-Event-ID": "0"}) as stream:
            self.request("POST", f"{route}/messages", body)
            for line in stream:
                if not line.startswith(b"data:") or not line[5:].strip():
                    continue
                event = json.loads(line[5:])
                if event["kind"] == "llm.delta":
                    arrived.append(time.monotonic())
                elif event["kind"] == "turn.end":
                    if not arrived:
                        raise AssertionError(f"no text before {event}")
                    break
        return [round(at - arrived[0], 2) for at in arrived]


def main(command, *arguments):
    if command == "model":
        return serve_model()
    if command == "configure":
        # The files the owner's page would write for this provider.
        os.umask(0o077)
        model = SimpleNamespace(url=f"http://127.0.0.1:{MODEL_PORT}", KEY=Model.KEY)
        return write_config(pathlib.Path(arguments[0]), model)
    browser = Browser(arguments[0])
    if command == "pair":
        return browser.pair_with(arguments[1])
    if command == "shell":
        return browser.shell(arguments[1])
    if command == "count":
        return browser.count()
    body = json.loads(arguments[2]) if len(arguments) > 2 else None
    return browser.request(command, arguments[1], body)


if __name__ == "__main__":
    print(json.dumps(main(*sys.argv[1:]), ensure_ascii=False))
