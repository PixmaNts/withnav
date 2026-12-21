#!/usr/bin/env python3
"""Exercise the mail endpoint using only local scripted MCP and OpenAI fakes."""
import json
import os
from pathlib import Path
import socket
import stat
import subprocess
import sys
import tempfile
import threading
import time
from datetime import datetime, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.error import HTTPError
from urllib.request import Request, urlopen

ROOT = Path(__file__).resolve().parents[3]
# The server built by `cargo build -p assistant-poc`, under CARGO_TARGET_DIR when set (absolute, or
# relative to the repository root, where the build is expected to run), else ROOT/target.
BINARY = ROOT / (os.environ.get("CARGO_TARGET_DIR") or "target") / "debug/assistant-poc"
KEY = "mail-smoke-only-key"
BODY_MARKER = "PRIVATE_FIXTURE_BODY_MUST_NOT_LEAK_72d91"


def free_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


class Model(BaseHTTPRequestHandler):
    requests = []
    refuse_extra_field = False

    def log_message(self, *_):
        pass

    def do_POST(self):
        assert self.headers.get("Authorization") == f"Bearer {KEY}"
        req = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        Model.requests.append(req)
        if "response_format" not in req:
            message = req["messages"][-1]["content"]
            kind = "mail" if "bank notification" in message.lower() else ("receipt" if "receipt" in message.lower() else "invoice")
            if kind == "mail":
                wf = {"id":"bank-alert", "name":"Bank notification", "kind":"mail", "schema":{"type":"object", "required":["subject", "sender"], "properties":{"subject":{"type":"string"}, "sender":{"type":"string"}}}, "steps":[{"id":"task", "when":"'Relevé de compte disponible' in fields.subject", "tool":"create_task", "args":{"title":"Review bank notification"}}]}
            elif kind == "invoice":
                wf = {"id":"invoice", "name":"Invoice", "kind":"invoice", "schema":{"type":"object", "required":["amount", "vendor"], "properties":{"amount":{"type":"number"}, "vendor":{"type":"string"}}}, "steps":[{"id":"task", "when":None, "tool":"create_task", "args":{"title":"Review invoice", "amount":{"n0":"fields.amount"}, "vendor":{"n0":"fields.vendor"}}}]}
            else:
                wf = {"id":"receipt", "name":"Receipt", "kind":"receipt", "schema":{"type":"object", "required":["task_id"], "properties":{"task_id":{"type":"string"}}}, "steps":[{"id":"complete", "when":None, "tool":"complete_task", "args":{"task_id":{"n0":"fields.task_id"}}}]}
            if any("unknown kind" in m["content"] for m in req["messages"]):
                wf["kind"] = "bank_notification"
            if any("forbidden write" in m["content"] for m in req["messages"]):
                wf["steps"][0]["tool"] = "updateMessage"
            data = {"explanation":"Simulated workflow", "workflow":wf}
            body = json.dumps({"choices":[{"message":{"content":json.dumps(data)}}]}).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        if req["response_format"]["json_schema"]["name"] == "mail_answer":
            mails = json.loads(req["messages"][1]["content"].split("non fiables) :\n", 1)[1])["mails"]
            invoices = [m["id"] for m in mails if m["is_invoice"]]
            data = {"answer": f"{len(invoices)} facture(s).", "sources": invoices}
            body = json.dumps({"choices": [{"message": {"content": json.dumps(data)}}]}).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        user = json.loads(req["messages"][1]["content"])
        text = user["body"]
        if "INVOICE_FIXTURE" in text:
            data = dict(is_invoice=True, is_payment_receipt=False, amount=42, currency="EUR", vendor="Acme", due_date=None)
        elif "RECEIPT_FIXTURE" in text:
            data = dict(is_invoice=False, is_payment_receipt=True, amount=42, currency="EUR", vendor="Acme", due_date=None)
        else:
            data = dict(is_invoice=False, is_payment_receipt=False, amount=None, currency=None, vendor=None, due_date=None)
        if Model.refuse_extra_field:
            data["tool_call"] = "updateMessage"
        body = json.dumps({"choices": [{"message": {"content": json.dumps(data)}}]}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def mail_server(log):
    # MCP stdio protocol fake, invoked by the prototype as a child process.
    script = r'''import json,sys
log=sys.argv[1]
fields={"listAccounts":"", "listFolders":"accountId folderPath", "searchMessages":"query folderPath startDate endDate maxResults offset sortOrder includeSubfolders searchBody dedupByMessageId countOnly", "refreshFolder":"folderPath", "getMessage":"messageId folderPath saveAttachments includeInlineImages bodyFormat rawSource", "updateMessage":"messageId folderPath"}
folder="fake://inbox"
for line in sys.stdin:
 r=json.loads(line)
 if "id" not in r: continue
 m=r["method"]
 if m=="initialize": out={"protocolVersion":"2025-11-25","capabilities":{"tools":{}},"serverInfo":{"name":"fake-mail","version":"1"}}
 elif m=="tools/list": out={"tools":[{"name":n,"inputSchema":{"type":"object","properties":{k:{} for k in args.split()}}} for n,args in fields.items()]}
 elif m=="tools/call":
  n,a=r["params"]["name"],r["params"]["arguments"]
  with open(log,"a") as f: f.write(n+" "+json.dumps(a)+"\n")
  dt=__import__('datetime'); now=dt.datetime.now(dt.timezone.utc)
  stamp=lambda minutes:(now-dt.timedelta(minutes=minutes)).isoformat().replace('+00:00','Z')
  if n=="listAccounts": v=[{"id":"fake-account","type":"imap"}]
  elif n=="listFolders": v=[{"accountId":"fake-account","path":folder,"totalMessages":3}]
  elif n=="refreshFolder": v={"success":True,"status":"loaded","folderPath":folder,"updateConfirmed":True,"totalAfter":3}
  elif n=="searchMessages":
   assert a["sortOrder"]=="desc"
   v={"messages":[{"id":"unrelated","folderPath":folder,"date":stamp(1),"author":"sender@test","subject":"La Banque Postale : Relevé de compte disponible"},{"id":"receipt","folderPath":folder,"date":stamp(2),"author":"sender@test","subject":"Receipt"},{"id":"invoice","folderPath":folder,"date":stamp(3),"author":"sender@test","subject":"Invoice"}],"totalMatches":3,"offset":0,"limit":30,"hasMore":False,"truncated":False,"folderRefresh":{"updateConfirmed":True}}
  elif n=="getMessage":
   assert not a.get("rawSource") and not a.get("saveAttachments") and not a.get("includeInlineImages")
   body={"invoice":"INVOICE_FIXTURE "+"PRIVATE_FIXTURE_BODY_MUST_NOT_LEAK_72d91","receipt":"RECEIPT_FIXTURE "+"PRIVATE_FIXTURE_BODY_MUST_NOT_LEAK_72d91","unrelated":"UNRELATED_FIXTURE "+"PRIVATE_FIXTURE_BODY_MUST_NOT_LEAK_72d91"}[a["messageId"]]
   v={"id":a["messageId"],"body":body}
  else: raise AssertionError("forbidden tool "+n)
  out={"content":[{"type":"text","text":json.dumps(v)}]}
 else: raise AssertionError(m)
 print(json.dumps({"jsonrpc":"2.0","id":r["id"],"result":out}),flush=True)
'''
    # Keep executable fixture in the test's temporary directory only.
    path = Path(log).parent / "fake_mcp.py"
    path.write_text(script)
    return [sys.executable, str(path), log]


def request(port, path, body=None, expected=200):
    data = None if body is None else json.dumps(body).encode()
    req = Request(f"http://127.0.0.1:{port}{path}", data=data,
                  headers={"Content-Type": "application/json"} if data else {})
    try:
        with urlopen(req, timeout=8) as response:
            status, text = response.status, response.read().decode()
    except HTTPError as error:
        status, text = error.code, error.read().decode()
    assert status == expected, (path, status, text)
    assert KEY not in text
    return json.loads(text)


def main():
    model = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=model.serve_forever, daemon=True).start()
    port = free_port()
    with tempfile.TemporaryDirectory(prefix="assistant-poc-mail-") as temp:
        log = str(Path(temp) / "mcp.log")
        config = {"account_id": "fake-account", "folder_path": "fake://inbox",
                  "mcp": {"command": mail_server(log), "enabled": True}}
        config_path = Path(temp) / "mail.json"
        config_path.write_text(json.dumps(config))
        env = {"PATH": os.environ.get("PATH", ""), "HOME": temp,
               "ASSISTANT_POC_PORT": str(port), "ASSISTANT_POC_MAIL_CONFIG": str(config_path),
               "ASSISTANT_POC_MODEL_URL": f"http://127.0.0.1:{model.server_port}/v1/chat/completions",
               "ASSISTANT_POC_API_KEY": KEY, "ASSISTANT_POC_MODEL": "fake",
               "ASSISTANT_POC_STATE_DB": str(Path(temp) / "state" / "state.sqlite3")}

        def start():
            proc = subprocess.Popen([str(BINARY)], cwd=ROOT, env=env,
                                    stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            for _ in range(400):
                try:
                    request(port, "/api/state")
                    return proc
                except OSError:
                    if proc.poll() is not None:
                        raise RuntimeError("prototype failed to start")
                    time.sleep(.05)
            proc.terminate()
            raise RuntimeError("prototype did not start")

        def stop(proc):
            proc.terminate()
            stdout, stderr = proc.communicate(timeout=6)
            assert KEY.encode() not in stdout + stderr
            assert BODY_MARKER.encode() not in stdout + stderr

        proc = start()
        try:
            for kind, message in (("invoice", "Build an invoice workflow for Acme"),
                                  ("receipt", "Build a receipt workflow that completes the matching task")):
                proposal = request(port, "/api/propose", {"message": message})
                assert not proposal["errors"] and proposal["workflow"]["kind"] == kind
                if kind == "invoice":
                    old_id = proposal["proposal_id"]
                    proposal = request(port, "/api/propose", {"message": "mets le seuil à 200"})
                    assert not proposal["errors"]
                    assert '"kind":"invoice"' in Model.requests[-1]["messages"][-1]["content"]
                    assert "mets le seuil à 200" in Model.requests[-1]["messages"][-1]["content"]
                    request(port, "/api/approve", {"proposal_id": old_id}, 409)
                request(port, "/api/approve", {"proposal_id": proposal["proposal_id"]})
            result = request(port, "/api/read-mail", {"days": 7, "limit": 30})
            assert len(result["mails"]) == 3
            # The read's own answer says it is no longer running.
            assert result["busy"] == {"read_mail": False, "ask": False, "digest": False, "propose": False}
            assert "busy_state" in result["capabilities"]
            assert len(result["tasks"]) == 1 and result["tasks"][0]["vendor"] == "Acme"
            assert result["tasks"][0]["status"] != "open"
            assert all("UNRELATED_FIXTURE" not in row["sent_to_model"] or not row["classification"]["is_invoice"] for row in result["mails"])
            bank = request(port, "/api/propose", {"message": "Build a bank notification workflow"})
            assert not bank["errors"] and bank["workflow"]["kind"] == "mail"
            request(port, "/api/approve", {"proposal_id": bank["proposal_id"]})
            replay = request(port, "/api/replay", {})
            tasks = replay["app"]["tasks"]
            bank_tasks = [task for task in tasks if task.get("title") == "Review bank notification"]
            assert len(bank_tasks) == 1
            assert bank_tasks[0]["subject"] == "La Banque Postale : Relevé de compte disponible"
            assert bank_tasks[0]["sender"] == "sender@test"
            assert "amount" not in bank_tasks[0] and "vendor" not in bank_tasks[0]
            request(port, "/api/replay", {})
            assert len([task for task in request(port, "/api/state")["tasks"] if task.get("title") == "Review bank notification"]) == 1
            # Restart: everything comes back from the state file without Thunderbird or the model.
            before = request(port, "/api/state")
            stop(proc)
            state_file = Path(env["ASSISTANT_POC_STATE_DB"])
            assert stat.S_IMODE(state_file.stat().st_mode) == 0o600
            assert stat.S_IMODE(state_file.parent.stat().st_mode) == 0o700
            calls, mcp_lines = len(Model.requests), len(Path(log).read_text().splitlines())
            proc = start()
            after = request(port, "/api/state")
            for field in ("workflows", "tasks", "outbox", "trace"):
                assert after[field] == before[field], field
            assert [m["classification"] for m in after["mails"]] == [m["classification"] for m in before["mails"]]
            assert all(m["classification"] for m in after["mails"])
            assert all(BODY_MARKER not in m["sent_to_model"] for m in after["mails"])
            assert request(port, "/api/replay", {})["runs"] == 0
            assert len([task for task in request(port, "/api/state")["tasks"] if task.get("title") == "Review bank notification"]) == 1
            assert len(Model.requests) == calls and len(Path(log).read_text().splitlines()) == mcp_lines
            reread = request(port, "/api/read-mail", {"days":7, "limit":30})
            assert len([task for task in reread["tasks"] if task.get("title") == "Review bank notification"]) == 1
            unknown = request(port, "/api/propose", {"message":"unknown kind"})
            assert unknown["errors"] and all(kind in str(unknown["errors"]) for kind in ("mail", "invoice", "receipt"))
            # Invalid after the repair round: never pending, so neither decision is possible.
            assert unknown["status"] == "invalid"
            request(port, "/api/approve", {"proposal_id":unknown["proposal_id"]}, 409)
            request(port, "/api/refuse", {"proposal_id":unknown["proposal_id"]}, 409)
            model_requests = [r for r in Model.requests if "response_format" in r]
            assert len(model_requests) == 6
            for req in model_requests:
                assert req["model"] == "fake"
                assert req["response_format"]["type"] == "json_schema"
                assert req["response_format"]["json_schema"]["strict"] is True
                assert req["response_format"]["json_schema"]["schema"]["additionalProperties"] is False
                assert "untrusted data" in req["messages"][0]["content"]
                assert BODY_MARKER in req["messages"][1]["content"]
            tools = [line.split(" ", 1)[0] for line in Path(log).read_text().splitlines()]
            assert "updateMessage" not in tools and all(t in tools for t in ("listAccounts", "listFolders", "searchMessages", "getMessage"))
            # A question about the saved mails cites them by public id, without any body.
            state = request(port, "/api/state")
            ids = {m["id"] for m in state["mails"]}
            assert all(i and i.startswith("mail-") for i in ids)
            invoice_ids = [m["id"] for m in state["mails"] if m["classification"]["is_invoice"]]
            answer = request(port, "/api/ask", {"question": "Quelles factures ai-je reçues cette semaine et pour combien au total ?"})
            assert invoice_ids and answer["sources"] == invoice_ids
            assert BODY_MARKER not in json.dumps(answer) and KEY not in json.dumps(answer)
            assert answer["sent_to_model"] == Model.requests[-1]
            linked = [t for t in state["tasks"] if t.get("title") == "Review invoice"]
            assert linked and all(t["source_mail_id"] in invoice_ids for t in linked)
            # The existing closed extraction schema refuses extra/action-shaped fields.
            Model.refuse_extra_field = True
            refused = request(port, "/api/read-mail", {"days": 7, "limit": 30})
            assert all(row["classification"] is None and row["error"] for row in refused["mails"])
            assert "updateMessage" not in [line.split(" ", 1)[0] for line in Path(log).read_text().splitlines()]
            forbidden = request(port, "/api/propose", {"message": "forbidden write"})
            assert forbidden["errors"]
            assert forbidden["status"] == "invalid"
            request(port, "/api/approve", {"proposal_id": forbidden["proposal_id"]}, 409)
        finally:
            stop(proc)
            model.shutdown()
    print("PASS: approved invoice/receipt follow-ups, recent mailbox, strict model schema, read-only MCP, body redaction, restart restore, ask with citations")


if __name__ == "__main__":
    main()
