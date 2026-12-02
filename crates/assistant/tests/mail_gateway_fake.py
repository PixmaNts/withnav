"""Local stdio-only Thunderbird MCP fake. Never connects to a mailbox."""
import json
import sys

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
    return {"id": identifier, "folderPath": folder, "date": "2026-12-02T11:30:00Z",
            "author": "fake@example.test", "subject": "Synthetic"}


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
            assert args in ({}, {"accountId": "fake-account", "folderPath": folder})
            payload = [{"accountId": "fake-account", "path": folder, "totalMessages": 0 if mode in ("empty", "gone") else 51}, {"accountId": "other-account", "path": "fake://other"}]
        elif name == "refreshFolder":
            payload = {"success": True, "status": "loaded", "folderPath": folder,
                       "updateConfirmed": mode != "unconfirmed", "totalAfter": 0 if mode in ("empty", "gone") else 51}
        elif name == "getMessage":
            assert not (args["rawSource"] or args["saveAttachments"] or args["includeInlineImages"])
            payload = {"id": args["messageId"], "body": "fixture body"}
        elif name == "searchMessages":
            assert args["folderPath"] == folder and args["query"] == ""
            assert args["includeSubfolders"] is False and args["searchBody"] is False
            assert args["dedupByMessageId"] is False
            offset, limit = args.get("offset", 0), args.get("maxResults", 50)
            messages = [] if mode in ("empty", "gone") else [header(i) for i in range(51)]
            if mode == "unknown-old" and "startDate" in args:
                messages.pop()
            if "startDate" in args:
                messages = [row for row in messages if args["startDate"] <= row["date"] <= args["endDate"]]
            if mode == "wrong-folder":
                messages[0]["folderPath"] = "fake://elsewhere"
            payload = {"messages": messages[offset:offset+limit], "totalMatches": len(messages),
                       "offset": offset, "limit": limit, "hasMore": offset + limit < len(messages),
                       "truncated": mode == "truncated",
                       "folderRefresh": {"updateConfirmed": mode != "stale"}}
            if args.get("countOnly"):
                payload["count"] = len(messages) - (mode == "mismatch")
            else:
                assert args["sortOrder"] == "asc"
        else:
            raise AssertionError(f"forbidden tool {name}")
        result = {"content": [{"type": "text", "text": json.dumps(payload)}]}
    else:
        raise AssertionError(method)
    print(json.dumps({"jsonrpc": "2.0", "id": request["id"], "result": result}), flush=True)
