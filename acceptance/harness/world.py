"""One journey's surroundings: its folder, its processes, its fakes, and Bosco, which it drives."""

import http.cookiejar
import json
import os
import re
import signal
import subprocess
import time
import urllib.error
import urllib.request

from .report import wait_for

BEARER = "acceptance-bearer-0123456789abcdef0123456789"


class World:
    def __init__(self, binary, folder):
        self.binary = binary
        self.folder = folder
        self.children = []
        self.fakes = []
        (folder / "tmp").mkdir()
        # Nothing of the caller's environment but PATH: no provider key, proxy or XDG folder.
        self.env = {
            "HOME": str(folder / "user"),
            "PATH": os.environ["PATH"],
            "TMPDIR": str(folder / "tmp"),
        }
        (folder / "user").mkdir()

    def fake(self, fake):
        self.fakes.append(fake)
        return fake

    def unexpected(self):
        """The requests the fakes did not expect."""
        return [error for fake in self.fakes for error in fake.errors]

    def spawn(self, command, env=None, **options):
        """Starts a process in its own group, stopped with everything it started at the end."""
        child = subprocess.Popen(
            [str(part) for part in command],
            env={**self.env, **(env or {})},
            cwd=self.folder,
            start_new_session=True,
            **options,
        )
        self.children.append(child)
        return child

    def run(self, *arguments, env=None):
        """Runs `bosco <arguments>` to its end: `(exit code, stdout, stderr)`."""
        child = self.spawn(
            [self.binary, *arguments],
            env,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
        out, err = child.communicate(timeout=60)
        return self.stop(child), out, err

    def stop(self, child):
        """SIGTERM, then SIGKILL to the whole group; the exit code of a stop that was heard."""
        if child.poll() is None:
            child.send_signal(signal.SIGTERM)
        try:
            child.wait(timeout=20)
        except subprocess.TimeoutExpired:
            pass
        try:
            os.killpg(child.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        code = child.wait()
        self.children.remove(child)
        return code

    def close(self):
        for child in list(self.children):
            self.stop(child)
        for fake in self.fakes:
            fake.close()

    def write_evidence(self):
        """What the fakes received, beside the logs of a failed journey."""
        kept = []
        for fake in self.fakes:
            seen = {k: v for k, v in vars(fake).items() if isinstance(v, (list, str))}
            kept.append({"fake": type(fake).__name__, **seen})
        text = json.dumps(kept, indent=2, ensure_ascii=False, default=str)
        (self.folder / "fakes.json").write_text(text)


def write_json(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value))


class Bosco:
    """`bosco serve` on one home, and the owner's paired browser as an HTTP client."""

    def __init__(self, world, home, env=None):
        self.world = world
        self.home = world.folder / home
        self.env = {"BOSCO_TOKEN": BEARER, **(env or {})}
        self.log = world.folder / f"{home}.log"
        self.child = None
        self.url = None
        self.configured = False
        # No proxy, whatever the caller's settings: every address here is loopback.
        self.opener = urllib.request.build_opener(
            urllib.request.ProxyHandler({}),
            urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()),
        )

    def run(self, *arguments):
        return self.world.run("--home", self.home, *arguments, env=self.env)

    def start(self, *options):
        """`serve` on a free port, with more of its `options`."""
        already = self.log.stat().st_size if self.log.exists() else 0
        with self.log.open("ab") as log:
            self.child = self.world.spawn(
                [self.world.binary, "--home", self.home, "serve", "--listen", "127.0.0.1:0", *options],
                self.env,
                stdin=subprocess.DEVNULL,
                stdout=log,
                stderr=log,
            )

        def address():
            said = self.log.read_bytes()[already:].decode(errors="replace")
            found = re.search(r"listening on (http://127\.0\.0\.1:\d+)", said)
            if not found and self.child.poll() is not None:
                raise AssertionError(f"serve exited with {self.child.returncode}: {said[-800:]}")
            return found and found[1]

        self.url = wait_for("serve listens", address)
        fixture = self.home / "acceptance-model.json"
        if fixture.exists() and not self.configured:
            self.pair()
            state = self.get("admin")
            if not state["catalogue"]["models"]:
                provider = json.loads(fixture.read_text())
                catalogue = {"version": 1, "providers": {"fake": provider}, "models": [
                    {"provider": "fake", "model": "chat", "api": "chat", "supports_tools": True, "context_window": 128000},
                    {"provider": "fake", "model": "decision", "api": "systemone"},
                ]}
                state = self.request("POST", "admin/catalogue", {"revision": state["revision"], "catalogue": catalogue, "confirm_redirect": True})
                assignments = {"version": 1, "default_agent": "bosco", "agents": {"bosco": {"model": "fake/chat"}}, "layers": {"instinct": {"model": "fake/decision"}}}
                self.request("POST", "admin/assignments", {"revision": state["revision"], "assignments": assignments})
            self.configured = True
        return self

    def stop(self):
        child, self.child = self.child, None
        return self.world.stop(child)

    def pairing_link(self):
        code, out, err = self.run("pair", "--url", self.url)
        found = re.search(r"http\S+#pair=[0-9a-f]+", out)
        if code or not found:
            raise AssertionError(f"pair exited with {code}: {out} {err}")
        return found[0]

    def pair(self):
        code = self.pairing_link().split("#pair=")[1]
        self.request("POST", "pair/exchange", {"code": code})
        return self

    def open(self, method, route, body=None, headers=None):
        request = urllib.request.Request(
            f"{self.url}/api/v1/{route}",
            data=None if body is None else json.dumps(body).encode(),
            method=method,
            headers={
                "Origin": self.url,
                "X-Bosco-Request": "1",
                "Content-Type": "application/json",
                **(headers or {}),
            },
        )
        return self.opener.open(request, timeout=30)

    def request(self, method, route, body=None):
        try:
            with self.open(method, route, body) as response:
                raw = response.read()
        except urllib.error.HTTPError as error:
            detail = error.read().decode(errors="replace")
            raise AssertionError(f"{method} {route}: {error.code} {detail}") from None
        return json.loads(raw) if raw else None

    def status(self, method, route, body=None, headers=None):
        """The HTTP status alone, for a request that may be refused."""
        try:
            with self.open(method, route, body, headers) as response:
                return response.status
        except urllib.error.HTTPError as error:
            return error.code

    def get(self, route):
        return self.request("GET", route)

    def items(self, route):
        return self.get(route)["items"]

    def add_personas(self, *personas):
        """Adds built-in personas, as the owner does in Personas: a new home has Bosco
        alone, and serves one added from its next start."""
        for persona in personas:
            self.request("POST", f"personas/{persona}/restore")
        self.stop()
        self.start()

    def grant(self, persona, mcp=None, tool_group=None, **settings):
        """Saves a persona's definition as its page does: `mcp` is `(server, tool)`, `tool_group`
        `(group, tool)`, `settings` any other field of the definition."""
        view = self.get(f"personas/{persona}/definition")
        tools = []
        for group in view["tools"]:
            granted = [t["name"] for t in group["tools"] if t["granted"] and not group["whole"]]
            if tool_group and tool_group[0] == group["id"]:
                granted.append(tool_group[1])
            tools.append({"group": group["id"], "whole": group["whole"], "granted": granted})
        servers = [
            {"server": s["id"], "whole": s["whole"], "tools": list(s["granted"])}
            for s in view["mcp"]["servers"]
            if not mcp or s["id"] != mcp[0]
        ]
        if mcp:
            servers.append({"server": mcp[0], "whole": False, "tools": [mcp[1]]})
        edit = {
            "revision": view["revision"],
            "description": view["description"],
            "role": view["role"],
            "model": view["model"]["configured"],
            "access": view["access"],
            "root": view["root"]["configured"],
            "tools": tools,
            "mcp": servers,
            **settings,
        }
        return self.request("PUT", f"personas/{persona}/definition", edit)

    def wait_for_tool(self, persona, server):
        """An MCP server connects after `serve` listens; its tools are not offered before."""

        def ready(tools):
            return any(t.get("server") == server and t["server_state"] == "ready" for t in tools)

        wait_for(
            f"{server} ready for {persona}",
            lambda: self.get(f"personas/{persona}/tools")["tools"],
            ready,
        )

    def say(self, persona, text, decision="allow_once", before_answer=None):
        """Sends `text` in a new conversation, answers each permission question with `decision`, and
        returns `(the tools it was asked about, {tool: result})` once the turn ended."""
        route = f"personas/{persona}/conversations"
        route += "/" + self.request("POST", route, {})["session_id"]
        self.request("POST", f"{route}/messages", {"content": [{"type": "text", "text": text}]})
        asked, results = [], {}
        deadline = time.monotonic() + 60
        with self.open("GET", f"{route}/events", headers={"Last-Event-ID": "0"}) as stream:
            for line in stream:
                if time.monotonic() > deadline:
                    raise AssertionError(f"the turn of « {text} » did not end within 60 s")
                if not line.startswith(b"data:") or not line[5:].strip():
                    continue
                event = json.loads(line[5:])
                payload = event.get("payload") or {}
                if event["kind"] == "permission.requested":
                    asked.append(payload["tool"])
                    if before_answer:
                        before_answer(payload)
                    answer = {
                        "kind": "permission",
                        "decision": decision,
                        "call_digest": payload["call_digest"],
                        "turn_id": payload["turn_id"],
                    }
                    self.request("POST", f"{route}/questions/{payload['request_id']}", answer)
                elif event["kind"] == "tool.post_call":
                    results[payload["name"]] = payload
                elif event["kind"] == "turn.end" and payload.get("outcome") != "yielded":
                    return asked, results
        raise AssertionError(f"the events of « {text} » stopped before the end of the turn")

    def propose(self, model, definition):
        """Has Bosco propose `definition`; returns the question the owner then sees."""
        from .fakes import Call

        workflow = definition["id"]
        sentence = f"Propose le workflow {workflow}."
        model.replies[sentence] = Call("workflow_propose", {"definition": json.dumps(definition)})
        _, results = self.say("bosco", sentence)
        proposals = self.get("proposals")["proposals"]
        proposal = next((p for p in proposals if p.get("target") == workflow), None)
        if proposal is None:
            raise AssertionError(f"no proposal for {workflow}: {results}, {proposals}")
        return self.get(f"proposals/{proposal['id']}")

    def approve(self, proposal):
        body = {"shown": proposal["shown"], "choice": "approve" if proposal["kind"] == "app" else "accept"}
        return self.request("POST", f"proposals/{proposal['id']}/answer", body)


def write_config(home, model, mcp=None, telegram=None, zone="Europe/Paris"):
    """The files a home needs to talk to the fakes; returns the environment that goes with them."""
    config = home / "config"
    provider = {
        "base_url": f"{model.url}/v1",
        "api_key_env": "ACCEPTANCE_KEY",
        "headers": {},
        "connect_timeout_ms": 2000,
        "request_timeout_ms": 30000,
    }
    write_json(home / "acceptance-model.json", provider)
    chat = {"provider": "fake", "model": "chat", "api": "chat", "supports_tools": True}
    decision = {"provider": "fake", "model": "decision", "api": "systemone"}
    models = {"fake/chat": {**chat, "context_window": 128000}, "fake/decision": decision}
    write_json(config / "models.json", {"providers": {"fake": provider}, "models": models})
    roles = {
        "default_agent": "bosco",
        "agents": {"bosco": {"model": "fake/chat"}},
        "layers": {"instinct": "fake/decision"},
    }
    write_json(config / "config.json", roles)
    write_json(config / "bosco.json", {"timezone": zone})
    env = {"ACCEPTANCE_KEY": model.KEY}
    if mcp:
        servers = {name: {"type": "http", "url": f"{f.url}/mcp"} for name, f in mcp.items()}
        write_json(config / "persona-mcp.json", servers)
    if telegram:
        channel = {
            "owner_user_id": telegram.OWNER,
            "chat_id": telegram.OWNER,
            "web_url": "https://bosco.example",
        }
        write_json(config / "telegram.json", channel)
        env["BOSCO_TELEGRAM_BOT_TOKEN"] = telegram.TOKEN
        env["BOSCO_TELEGRAM_API"] = telegram.url
    return env
