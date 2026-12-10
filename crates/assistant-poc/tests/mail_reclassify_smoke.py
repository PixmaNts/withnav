#!/usr/bin/env python3
"""Reclassify one mail over HTTP through local scripted MCP and OpenAI fakes.

Covers two folders holding the same Thunderbird-local id, a restart between the read and the
reclassification, a targeted read-only fetch (no search, no refresh), a workflow that acts once,
a disabled workflow, a repeated request, a failure that stays replayable, and the private location
never reaching the API. Needs `cargo build -p assistant-poc` first; never reaches a real model or
mailbox.
"""
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
from http.server import ThreadingHTTPServer

sys.path.insert(0, str(Path(__file__).resolve().parent))
from mail_smoke import BINARY, KEY, ROOT, Model, free_port, request  # noqa: E402
from mail_accounts_smoke import mail_server  # noqa: E402


def main():
    model = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=model.serve_forever, daemon=True).start()
    port = free_port()
    with tempfile.TemporaryDirectory(prefix="assistant-poc-reclassify-") as temp:
        log = Path(temp) / "mcp.log"
        mcp = {"command": mail_server(str(log)), "enabled": True}
        config_path = Path(temp) / "mail.json"
        both = {"mcp": mcp, "accounts": [
            {"account_id": "acct-b", "folder_path": "fake://b/inbox"},
            {"account_id": "acct-a", "folder_path": "fake://a/inbox"}]}
        config_path.write_text(json.dumps(both))
        state_db = Path(temp) / "state" / "state.sqlite3"
        env = {"PATH": os.environ.get("PATH", ""), "HOME": temp,
               "ASSISTANT_POC_PORT": str(port), "ASSISTANT_POC_MAIL_CONFIG": str(config_path),
               "ASSISTANT_POC_MODEL_URL": f"http://127.0.0.1:{model.server_port}/v1/chat/completions",
               "ASSISTANT_POC_API_KEY": KEY, "ASSISTANT_POC_MODEL": "fake",
               "ASSISTANT_POC_STATE_DB": str(state_db)}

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
            out = stdout + stderr
            assert KEY.encode() not in out and b"fake://" not in out, out

        def mail(state, subject):
            [found] = [m for m in state["mails"] if m["subject"] == subject]
            return found

        def private_free(body):
            text = json.dumps(body)
            for secret in ("fake://", "inv-1@acme.test", "other@b.test", "dup@shared.test"):
                assert secret not in text, (secret, text)

        def calls():
            return [json.loads(line.split(" ", 1)[1]) | {"tool": line.split(" ", 1)[0]}
                    for line in log.read_text().splitlines()]

        proc = start()
        try:
            proposal = request(port, "/api/propose", {"message": "Build an invoice workflow for Acme"})
            request(port, "/api/approve", {"proposal_id": proposal["proposal_id"]})
            assert "mail_reclassify" in request(port, "/api/state")["capabilities"]

            # Every classification fails: each mail is kept, failed, with no task.
            Model.refuse_extra_field = True
            read = request(port, "/api/read-mail", {"days": 7, "limit": 30})
            assert len(read["mails"]) == 5 and all(m["classification_failed"] for m in read["mails"])
            assert read["tasks"] == []
            private_free(read)
            with sqlite3.connect(state_db) as db:
                rows = dict(db.execute(
                    "SELECT subject, source_folder || '|' || source_locator FROM mails"))
            assert rows["Local a"] == "fake://a/inbox|17" and rows["Local b"] == "fake://b/inbox|17", rows
            assert rows["Invoice"] == "fake://a/inbox|inv-1@acme.test", rows

            # After a restart, the same local id in two folders still names two mails.
            stop(proc)
            proc = start()
            Model.refuse_extra_field = False
            state = request(port, "/api/state")
            local_a, local_b = mail(state, "Local a"), mail(state, "Local b")
            assert local_a["id"] != local_b["id"]
            log.write_text("")
            before = len(Model.requests)
            done = request(port, f"/api/mails/{local_a['id']}/reclassify", {})
            private_free(done)
            assert done["busy"]["read_mail"] is False
            assert not mail(done, "Local a")["classification_failed"]
            assert mail(done, "Local b")["classification_failed"]
            assert [c["tool"] for c in calls()] == ["listAccounts", "listFolders", "getMessage"], calls()
            fetch = calls()[2]
            assert fetch["messageId"] == "17" and fetch["folderPath"] == "fake://a/inbox", fetch
            sent = Model.requests[before:]
            assert len(sent) == 1 and "local a" in sent[0]["messages"][1]["content"]
            assert "local b" not in sent[0]["messages"][1]["content"]

            # Asking again: the mail is no longer failed, nothing is fetched or sent.
            log.write_text("")
            again = request(port, f"/api/mails/{local_a['id']}/reclassify", {}, 409)
            assert "a échoué" in again["error"] and calls() == []
            missing = request(port, "/api/mails/mail-0000/reclassify", {}, 404)
            private_free(missing)

            # A disabled workflow does not act; enabled again, replay acts once.
            workflow_id = request(port, "/api/state")["workflows"][0]["id"]
            request(port, f"/api/workflows/{workflow_id}/disable", {})
            invoice = mail(state, "Invoice")
            done = request(port, f"/api/mails/{invoice['id']}/reclassify", {})
            assert mail(done, "Invoice")["classification"]["is_invoice"] is True
            assert done["tasks"] == []
            request(port, f"/api/workflows/{workflow_id}/enable", {})
            assert request(port, "/api/replay", {})["runs"] == 1
            assert request(port, "/api/replay", {})["runs"] == 0
            tasks = request(port, "/api/state")["tasks"]
            assert len(tasks) == 1 and tasks[0]["source_mail_id"] == invoice["id"], tasks

            # A failure again is saved as the mail's error and stays replayable.
            Model.refuse_extra_field = True
            shared = mail(state, "Shared")
            failed = request(port, f"/api/mails/{shared['id']}/reclassify", {})
            assert mail(failed, "Shared")["classification_failed"]
            assert mail(failed, "Shared")["error"].startswith("Classification échouée")
            Model.refuse_extra_field = False

            # A source no longer configured is refused before any fetch; state unchanged.
            stop(proc)
            config_path.write_text(json.dumps(
                {"account_id": "acct-a", "folder_path": "fake://a/inbox", "mcp": mcp}))
            proc = start()
            before_state = request(port, "/api/state")
            log.write_text("")
            gone = request(port, f"/api/mails/{local_b['id']}/reclassify", {}, 503)
            assert "n'est plus dans la configuration" in gone["error"], gone
            private_free(gone)
            assert calls() == []
            after_state = request(port, "/api/state")
            for field in ("mails", "tasks", "outbox"):
                assert after_state[field] == before_state[field], field
            private_free(after_state)
        finally:
            stop(proc)
            model.shutdown()
    print("PASS: reclassify by private locator after restart, same local id in two folders, targeted "
          "read-only getMessage, act once, disabled workflow, repeat refused, failure replayable, "
          "unconfigured source refused, no private id in answers")


if __name__ == "__main__":
    main()
