"""Local stdio-only Thunderbird MCP fake. Never connects to a mailbox."""
import json
import sys
from datetime import datetime

mode, log = sys.argv[1:]
folder = "fake://inbox"
fields = {
    "listAccounts": "",
    "listFolders": "accountId folderPath",
    "searchMessages": "query folderPath startDate endDate maxResults offset sortOrder includeSubfolders searchBody dedupByMessageId countOnly",
    "refreshFolder": "folderPath",
    "getMessage": "messageId folderPath saveAttachments includeInlineImages bodyFormat rawSource",
    "deleteMessages": "",
}
if mode == "missing":
    del fields["getMessage"]


def header(i):
    identifier = f"id{i:02}@example.test" if i % 2 == 0 else f"id{i:02}"
    return {"id": identifier, "folderPath": folder, "date": "2026-11-29T12:00:00Z" if i == 0 else "2026-12-02T11:30:00Z",
            "author": "fake@example.test", "subject": "Synthetic"}

old = {"large": 5000, "deleted-old": 4999, "backdated": 5001}.get(mode, 0)
recent = 0 if mode in ("empty", "gone") else 51
if mode == "too-many":
    recent = 1001
for line in sys.stdin:
    request = json.loads(line)
    if "id" not in request:
        continue
    method = request["method"]
    if method == "initialize":
        result = {"protocolVersion": "2025-11-25", "capabilities": {"tools": {}},
                  "serverInfo": {"name": "fixture", "version": "1"}}
    elif method == "tools/list":
        second = request.get("params", {}).get("cursor") == "second"
        names = list(fields)[2:] if second else list(fields)[:2]
        result = {"tools": [{"name": name, "inputSchema": {"type": "object", "properties": {
            key: {} for key in fields[name].split()}}} for name in names]}
        if not second:
            result["nextCursor"] = "second"
    elif method == "tools/call":
        name, args = (request["params"][key] for key in ("name", "arguments"))
        with open(log, "a") as trace:
            trace.write(name + "\n")
        if name == "listAccounts":
            assert args == {}
            payload = [{"id": "fake-account", "type": "imap"}, {"id": "other-account", "type": "imap"}]
        elif name == "listFolders":
            assert args in ({}, {"folderPath": folder})
            good = {"accountId": "fake-account", "path": folder, "totalMessages": old + recent}
            wrong = {"accountId": "other-account", "path": folder, "totalMessages": old + recent}
            if not args:
                payload = [good, {"accountId": "other-account", "path": "fake://other"}]
            elif mode == "wrong-account":
                payload = [wrong]
            elif mode == "duplicate-scope":
                payload = [good, wrong]
            elif mode == "missing-scope":
                payload = []
            else:
                payload = [good]
        elif name == "refreshFolder":
            payload = {"success": True, "status": "loaded", "folderPath": folder,
                       "updateConfirmed": mode != "unconfirmed", "totalAfter": old + recent}
        elif name == "getMessage":
            assert not (args["rawSource"] or args["saveAttachments"] or args["includeInlineImages"])
            assert args["messageId"].startswith("id")
            payload = {"id": args["messageId"], "body": "fixture body"}
            if mode == "message-mismatch":
                payload["id"] = "id99"
            elif mode == "withheld":
                payload["encryptedContentWithheld"] = True
            elif mode == "message-gone":
                payload = {"error": "Message not found"}
        elif name == "searchMessages":
            assert args["folderPath"] == folder and args["query"] == ""
            assert args["includeSubfolders"] is False and args["searchBody"] is False
            assert args["dedupByMessageId"] is False
            offset, limit = args.get("offset", 0), args.get("maxResults", 50)
            start = datetime.fromisoformat(args["startDate"]) if "startDate" in args else None
            end = datetime.fromisoformat(args["endDate"]) if "endDate" in args else None
            def in_range(date):
                date = datetime.fromisoformat(date)
                return (start is None or start <= date) and (end is None or date <= end)
            messages = [header(i) for i in range(recent)]
            if mode == "unknown-old" and start is not None:
                messages.pop()
            messages = [row for row in messages if in_range(row["date"])]
            if mode == "wrong-folder":
                messages[0]["folderPath"] = "fake://elsewhere"
            payload = {"messages": messages[offset:offset+limit], "totalMatches": len(messages),
                       "offset": offset, "limit": limit, "hasMore": offset + limit < len(messages),
                       "truncated": mode == "truncated",
                       "folderRefresh": {"updateConfirmed": mode != "stale"}}
            if args.get("countOnly"):
                payload["count"] = len(messages) + (old if in_range("2026-11-01T00:00:00Z") else 0) - (mode == "mismatch" and start is None and end is None)
            else:
                assert args["sortOrder"] == "asc"
                assert not old or not in_range("2026-11-01T00:00:00Z")
        else:
            raise AssertionError(f"forbidden tool {name}")
        result = {"content": [{"type": "text", "text": json.dumps(payload)}]}
    else:
        raise AssertionError(method)
    print(json.dumps({"jsonrpc": "2.0", "id": request["id"], "result": result}), flush=True)
