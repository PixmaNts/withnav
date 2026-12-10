#!/usr/bin/env python3
"""Exercise the prototype over HTTP with a scripted loopback chat model."""
import json
from pathlib import Path
import os
import socket
import stat
import subprocess
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.error import HTTPError
from urllib.request import Request, urlopen

ROOT = Path(__file__).resolve().parents[3]
# The server built by `cargo build -p assistant-poc`, under CARGO_TARGET_DIR when set (absolute, or
# relative to the repository root, where the build is expected to run), else ROOT/target.
BINARY = ROOT / (os.environ.get("CARGO_TARGET_DIR") or "target") / "debug/assistant-poc"
KEY = "smoke-test-only-key"
# Every server keeps its state here, never in the user's ~/.local/share.
STATE_DIR = tempfile.TemporaryDirectory(prefix="assistant-poc-smoke-")
VALID = {
    "id": "invoice-over-100", "name": "Factures", "kind": "invoice",
    "schema": {"type": "object", "required": ["amount", "vendor"], "properties": {
        "amount": {"type": "integer"}, "vendor": {"type": "string"}}},
    "steps": [
        {"id": "notify", "when": "fields.amount > 100", "tool": "notify",
         "args": {"owner": "owner", "text": "Facture reçue"}},
        {"id": "task", "when": "fields.amount > 100", "tool": "create_task",
         "args": {"title": "Payer la facture", "amount": {"n0": "fields.amount"},
                  "vendor": {"n0": "fields.vendor"}}},
    ],
}
INVALID = json.loads(json.dumps(VALID))
INVALID["steps"][0]["when"] = "fields.missing > 100"


def free_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


class FakeModel(BaseHTTPRequestHandler):
    requests = []
    responses = []

    def log_message(self, *_):
        pass

    def do_POST(self):
        assert self.headers.get("Authorization") == f"Bearer {KEY}"
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        FakeModel.requests.append(request)
        workflow = FakeModel.responses.pop(0)
        content = workflow if isinstance(workflow, str) else json.dumps({
            "explanation": "Je prépare des actions simulées.", "workflow": workflow})
        body = json.dumps({"choices": [{"message": {"content": content}}]}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def request(port, path, body=None, expected=200):
    data = None if body is None else json.dumps(body).encode()
    req = Request(f"http://127.0.0.1:{port}{path}", data=data,
                  headers={"Content-Type": "application/json"} if data else {})
    try:
        with urlopen(req, timeout=4) as response:
            status, text = response.status, response.read().decode()
    except HTTPError as error:
        status, text = error.code, error.read().decode()
    assert status == expected, (path, status, text)
    assert KEY not in text
    return json.loads(text)


def start(port, model_port=None, state=None):
    """Start a server; without `state`, on a fresh state file."""
    if state is None:
        state = tempfile.mktemp(dir=STATE_DIR.name, suffix=".sqlite3")
    env = {"ASSISTANT_POC_PORT": str(port), "ASSISTANT_POC_STATE_DB": state}
    if model_port:
        env.update(ASSISTANT_POC_MODEL_URL=f"http://127.0.0.1:{model_port}/v1/chat/completions",
                   ASSISTANT_POC_API_KEY=KEY, ASSISTANT_POC_MODEL="fake")
    proc = subprocess.Popen([str(BINARY)], cwd=ROOT,
                            env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    for _ in range(400):
        try:
            request(port, "/api/state")
            return proc
        except OSError:
            if proc.poll() is not None:
                raise RuntimeError("prototype failed to start")
            time.sleep(0.05)
    proc.terminate()
    raise RuntimeError("prototype did not start")


def stop(proc):
    proc.terminate()
    stdout, stderr = proc.communicate(timeout=5)
    assert KEY.encode() not in stdout + stderr


def main():
    model = ThreadingHTTPServer(("127.0.0.1", 0), FakeModel)
    threading.Thread(target=model.serve_forever, daemon=True).start()
    port = free_port()
    proc = start(port)
    try:
        with urlopen(f"http://127.0.0.1:{port}/", timeout=4) as response:
            page = response.read().decode()
            assert response.headers.get_content_type() == "text/html"
        assert page == (ROOT / "crates/assistant-poc/web/dist-single/index.html").read_text()
        assert "/api/state" in page
        with urlopen(f"http://127.0.0.1:{port}/legacy", timeout=4) as response:
            assert response.read().decode() == (ROOT / "crates/assistant-poc/src/page.html").read_text()
        assert not request(port, "/api/state")["model_configured"]
        request(port, "/api/propose", {"message": "Bonjour"}, 503)
    finally:
        stop(proc)

    port = free_port()
    state = os.path.join(STATE_DIR.name, "restart.sqlite3")
    proc = start(port, model.server_port, state)
    try:
        assert request(port, "/api/state")["workflows"] == []
        FakeModel.responses = [json.dumps({"explanation": KEY, "workflow": VALID})]
        request(port, "/api/propose", {"message": "Test de secret"}, 502)
        request(port, "/api/propose", {"message": KEY}, 400)
        request(port, "/api/run", {"kind": "invoice", "payload": {"vendor": KEY}}, 400)
        FakeModel.responses = [INVALID, VALID]
        proposal = request(port, "/api/propose", {"message": "Préviens-moi pour une facture de plus de 100 €"})
        assert not proposal["errors"] and proposal["workflow"] == VALID
        assert "missing" in FakeModel.requests[-1]["messages"][-1]["content"]
        before = request(port, "/api/run", {"kind": "invoice", "payload": {"amount": 125, "vendor": "Acme"}, "workflows": [VALID]})
        assert not before["tasks"] and not before["outbox"]
        conversation = request(port, "/api/conversation")["messages"]
        assert [(m["role"], m.get("proposal_id")) for m in conversation[-2:]] == [
            ("owner", None), ("assistant", proposal["proposal_id"])]
        assert conversation[-2]["text"] == "Préviens-moi pour une facture de plus de 100 €"
        assert not any(KEY in m["text"] for m in conversation)
        request(port, "/api/approve", {"proposal_id": proposal["proposal_id"]})
        result = request(port, "/api/run", {"kind": "invoice", "payload": {"amount": 125, "vendor": "Acme"}})
        assert len(result["outbox"]) == 1 and result["tasks"][0]["title"] == "Payer la facture"
        request(port, "/api/approve", {"proposal_id": proposal["proposal_id"]}, 409)
        # The owner closes and reopens the task by hand; repeating an action changes nothing.
        closed = request(port, "/api/tasks/task-1/done", {})
        assert closed["tasks"][0]["status"] == "done" and closed["tasks"][0]["closed_at"]
        assert closed["capabilities"].count("task_actions") == 1
        assert request(port, "/api/tasks/task-1/done", {}) == closed
        request(port, "/api/tasks/task-9/done", {}, 404)
        reopened = request(port, "/api/tasks/task-1/reopen", {})
        assert reopened["tasks"][0]["status"] == "open" and reopened["tasks"][0]["closed_at"] is None
        assert request(port, "/api/tasks/task-1/reopen", {}) == reopened
        closed = request(port, "/api/tasks/task-1/done", {})
        # The owner disables the workflow: it no longer runs, and its runs stay counted.
        assert "workflow_toggle" in closed["capabilities"]
        assert closed["workflows"][0]["enabled"] and closed["workflows"][0]["run_count"] == 1
        off = request(port, "/api/workflows/invoice-over-100/disable", {})
        assert off["workflows"][0]["enabled"] is False
        assert request(port, "/api/workflows/invoice-over-100/disable", {}) == off
        request(port, "/api/workflows/nope/disable", {}, 404)
        request(port, "/api/run", {"kind": "invoice", "payload": {"amount": 125, "vendor": "Acme"}}, 409)
        assert request(port, "/api/state") == off
        on = request(port, "/api/workflows/invoice-over-100/enable", {})
        assert on["workflows"][0]["enabled"] and on["workflows"][0]["last_run_at"]
        off = request(port, "/api/workflows/invoice-over-100/disable", {})
    finally:
        stop(proc)

    # The approved workflow, its task, notification and trace survive a restart.
    assert stat.S_IMODE(os.stat(state).st_mode) == 0o600
    port = free_port()
    proc = start(port, None, state)
    try:
        restored = request(port, "/api/state")
        definition = {k: v for k, v in restored["workflows"][0].items() if k not in ("enabled", "last_run_at", "run_count")}
        assert len(restored["workflows"]) == 1 and definition == VALID
        assert restored["tasks"][0]["title"] == "Payer la facture" and len(restored["outbox"]) == 1
        assert restored["trace"][-1]["status"] == "final_state"
        assert restored["tasks"] == closed["tasks"]
        assert restored["workflows"] == off["workflows"]
        assert request(port, "/api/conversation")["messages"] == conversation
        assert "conversation" in restored["capabilities"]
        assert "ask" in restored["capabilities"]
        assert "busy_state" in restored["capabilities"]
        assert restored["busy"] == {"read_mail": False, "ask": False, "digest": False, "propose": False}
        assert restored["tasks"][0]["source_mail_id"] is None
        request(port, "/api/ask", {"question": "Quoi ?"}, 503)
        assert restored["capabilities"].count("task_actions") == 1
    finally:
        stop(proc)

    port = free_port()
    proc = start(port, model.server_port)
    try:
        FakeModel.responses = [INVALID, INVALID]
        proposal = request(port, "/api/propose", {"message": "Une proposition invalide"})
        assert any("missing" in error for error in proposal["errors"])
        # Still invalid after the repair round: never pending, so neither decision is possible.
        assert proposal["status"] == "invalid"
        request(port, "/api/approve", {"proposal_id": proposal["proposal_id"]}, 409)
        request(port, "/api/refuse", {"proposal_id": proposal["proposal_id"]}, 409)
        assert request(port, "/api/state")["workflows"] == []
        FakeModel.responses = [VALID]
        proposal = request(port, "/api/propose", {"message": "Une proposition valide"})
        result = request(port, "/api/refuse", {"proposal_id": proposal["proposal_id"]})
        assert result["workflows"] == []
        result = request(port, "/api/run", {"kind": "invoice", "payload": {"amount": 125, "vendor": "Acme"}})
        assert result["workflows"] == [] and result["outbox"] == [] and result["tasks"] == []
    finally:
        stop(proc)
        model.shutdown()
    print("PASS: no model, retry, approve/run, task done/reopen, workflow disable/enable, conversation, ask without model, restart restore, invalid refusal, valid refusal, and secret exclusion")


if __name__ == "__main__":
    main()
