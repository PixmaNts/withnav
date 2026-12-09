#!/usr/bin/env python3
"""Read two Thunderbird accounts through local scripted MCP and OpenAI fakes over HTTP.

Covers a message present in both accounts, Thunderbird-local ids that must not collapse,
accumulation across reads, restart, the legacy one-account config and an invalid config.
Needs `cargo build -p assistant-poc` first; never reaches a real model or mailbox.
"""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import time
from http.server import ThreadingHTTPServer

sys.path.insert(0, str(Path(__file__).resolve().parent))
from mail_smoke import KEY, ROOT, Model, free_port, request  # noqa: E402

ALLOWED = {"listAccounts", "listFolders", "searchMessages", "getMessage"}


def mail_server(log):
    script = r'''import json,sys
log=sys.argv[1]
fields={"listAccounts":"", "listFolders":"accountId folderPath", "searchMessages":"query folderPath startDate endDate maxResults offset sortOrder includeSubfolders searchBody dedupByMessageId countOnly", "refreshFolder":"folderPath", "getMessage":"messageId folderPath saveAttachments includeInlineImages bodyFormat rawSource", "updateMessage":"messageId folderPath"}
accounts={"fake://a/inbox":"acct-a","fake://b/inbox":"acct-b"}
dt=__import__('datetime'); now=dt.datetime.now(dt.timezone.utc)
stamp=lambda minutes:(now-dt.timedelta(minutes=minutes)).isoformat().replace('+00:00','Z')
mails={
 "fake://a/inbox":[("inv-1@acme.test",3,"Invoice","INVOICE_FIXTURE from a"),("dup@shared.test",2,"Shared","UNRELATED_FIXTURE copy a"),("17",4,"Local a","UNRELATED_FIXTURE local a")],
 "fake://b/inbox":[("dup@shared.test",2,"Shared","UNRELATED_FIXTURE copy b"),("other@b.test",1,"La Banque Postale : Relevé de compte disponible","UNRELATED_FIXTURE other"),("17",5,"Local b","UNRELATED_FIXTURE local b")],
}
for line in sys.stdin:
 r=json.loads(line)
 if "id" not in r: continue
 m=r["method"]
 if m=="initialize": out={"protocolVersion":"2025-11-25","capabilities":{"tools":{}},"serverInfo":{"name":"fake-mail","version":"1"}}
 elif m=="tools/list": out={"tools":[{"name":n,"inputSchema":{"type":"object","properties":{k:{} for k in args.split()}}} for n,args in fields.items()]}
 elif m=="tools/call":
  n,a=r["params"]["name"],r["params"]["arguments"]
  with open(log,"a") as f: f.write(n+" "+json.dumps(a)+"\n")
  if n=="listAccounts": v=[{"id":acct,"type":"imap"} for acct in accounts.values()]
  elif n=="listFolders": v=[{"accountId":accounts[a["folderPath"]],"path":a["folderPath"],"totalMessages":3}]
  elif n=="searchMessages":
   assert a["sortOrder"]=="desc"
   found=sorted(mails[a["folderPath"]],key=lambda x:x[1])
   v={"messages":[{"id":i,"folderPath":a["folderPath"],"date":stamp(age),"author":"sender@test","subject":s} for i,age,s,_ in found],"totalMatches":3,"offset":0,"limit":30,"hasMore":False,"truncated":False}
  elif n=="getMessage":
   assert not a.get("rawSource") and not a.get("saveAttachments") and not a.get("includeInlineImages")
   v={"id":a["messageId"],"body":{i:b for i,_,_,b in mails[a["folderPath"]]}[a["messageId"]]}
  else: raise AssertionError("forbidden tool "+n)
  out={"content":[{"type":"text","text":json.dumps(v)}]}
 else: raise AssertionError(m)
 print(json.dumps({"jsonrpc":"2.0","id":r["id"],"result":out}),flush=True)
'''
    path = Path(log).parent / "fake_mcp.py"
    path.write_text(script)
    return [sys.executable, str(path), log]


def view(app):
    return sorted((m["account_id"], m["subject"]) for m in app["mails"])


def classify_calls():
    return len([r for r in Model.requests if "response_format" in r])


def main():
    model = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=model.serve_forever, daemon=True).start()
    port = free_port()
    with tempfile.TemporaryDirectory(prefix="assistant-poc-accounts-") as temp:
        log = str(Path(temp) / "mcp.log")
        mcp = {"command": mail_server(log), "enabled": True}
        config_path = Path(temp) / "mail.json"
        # acct-b is listed first, so the copy of the shared message is shown under acct-b.
        config_path.write_text(json.dumps({"mcp": mcp, "accounts": [
            {"account_id": "acct-b", "folder_path": "fake://b/inbox"},
            {"account_id": "acct-a", "folder_path": "fake://a/inbox"}]}))
        env = {"PATH": os.environ.get("PATH", ""), "HOME": temp,
               "ASSISTANT_POC_PORT": str(port), "ASSISTANT_POC_MAIL_CONFIG": str(config_path),
               "ASSISTANT_POC_MODEL_URL": f"http://127.0.0.1:{model.server_port}/v1/chat/completions",
               "ASSISTANT_POC_API_KEY": KEY, "ASSISTANT_POC_MODEL": "fake",
               "ASSISTANT_POC_STATE_DB": str(Path(temp) / "state" / "state.sqlite3")}

        def start():
            proc = subprocess.Popen([str(ROOT / "target/debug/assistant-poc")], cwd=ROOT, env=env,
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
            return stderr.decode()

        proc = start()
        try:
            for message in ("Build an invoice workflow for Acme", "Build a bank notification workflow"):
                proposal = request(port, "/api/propose", {"message": message})
                assert not proposal["errors"], proposal
                request(port, "/api/approve", {"proposal_id": proposal["proposal_id"]})

            expected = sorted([("acct-a", "Invoice"), ("acct-b", "Shared"), ("acct-a", "Local a"),
                               ("acct-b", "Local b"),
                               ("acct-b", "La Banque Postale : Relevé de compte disponible")])
            first = request(port, "/api/read-mail", {"days": 7, "limit": 30})
            assert view(first) == expected, view(first)
            shared = [m for m in first["mails"] if m["subject"] == "Shared"]
            assert len(shared) == 1 and shared[0]["account_id"] == "acct-b"
            # One model call per distinct message: the shared copy is classified once.
            assert classify_calls() == 5
            assert not any("copy a" in r["messages"][1]["content"]
                           for r in Model.requests if "response_format" in r)
            invoice_tasks = [t for t in first["tasks"] if t.get("vendor") == "Acme"]
            bank_tasks = [t for t in first["tasks"] if t.get("title") == "Review bank notification"]
            assert len(invoice_tasks) == 1 and len(bank_tasks) == 1, first["tasks"]

            second = request(port, "/api/read-mail", {"days": 7, "limit": 30})
            assert view(second) == expected and second["tasks"] == first["tasks"]
            assert classify_calls() == 10
            assert request(port, "/api/replay", {})["runs"] == 0

            # Restart on the legacy one-account file: mail from acct-b stays, nothing acts twice.
            before = request(port, "/api/state")
            stop(proc)
            config_path.write_text(json.dumps(
                {"account_id": "acct-a", "folder_path": "fake://a/inbox", "mcp": mcp}))
            proc = start()
            after = request(port, "/api/state")
            assert view(after) == expected
            for field in ("tasks", "outbox", "workflows"):
                assert after[field] == before[field], field
            legacy = request(port, "/api/read-mail", {"days": 7, "limit": 30})
            # The shared copy is now read from acct-a only and updated in place under it.
            expected = sorted(("acct-a", s) if s == "Shared" else (a, s) for a, s in expected)
            assert view(legacy) == expected, view(legacy)
            assert [m["subject"] for m in legacy["mails"]] == [m["subject"] for m in after["mails"]]
            assert legacy["tasks"] == before["tasks"]
            assert classify_calls() == 13
            assert request(port, "/api/replay", {})["runs"] == 0

            # An invalid file disables mail reading and says why at start, without its contents.
            stop(proc)
            config_path.write_text(json.dumps({"mcp": mcp, "accounts": [
                {"account_id": "acct-a", "folder_path": "fake://a/inbox"},
                {"account_id": "acct-a", "folder_path": "fake://a/inbox"}]}))
            proc = start()
            request(port, "/api/read-mail", {"days": 7, "limit": 30}, 503)
            assert view(request(port, "/api/state")) == expected
            stderr = stop(proc)
            assert "same account_id and folder_path twice" in stderr, stderr
            assert "fake_mcp" not in stderr
            proc = start()

            tools = {line.split(" ", 1)[0] for line in Path(log).read_text().splitlines()}
            assert tools == ALLOWED, tools
        finally:
            stop(proc)
            model.shutdown()
    print("PASS: two accounts, shared message once under the first listed account, local ids kept apart, "
          "accumulation without repeated actions, restart, legacy config, invalid config, read-only MCP")


if __name__ == "__main__":
    main()
