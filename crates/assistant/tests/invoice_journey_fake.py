"""A file-backed, stdio-only Thunderbird MCP fixture; it never opens the network."""
import json
import sys
from datetime import datetime

state, log = sys.argv[1:]
folder = "fake://inbox"
fields = {
    "listAccounts": "",
    "listFolders": "accountId folderPath",
    "searchMessages": "query folderPath startDate endDate maxResults offset sortOrder includeSubfolders searchBody dedupByMessageId countOnly",
    "refreshFolder": "folderPath",
    "getMessage": "messageId folderPath saveAttachments includeInlineImages bodyFormat rawSource",
}

for line in sys.stdin:
    request = json.loads(line)
    if "id" not in request:
        continue
    method = request["method"]
    if method == "initialize":
        result = {"protocolVersion": "2025-11-25", "capabilities": {"tools": {}},
                  "serverInfo": {"name": "invoice-fixture", "version": "1"}}
    elif method == "tools/list":
        result = {"tools": [{"name": name, "inputSchema": {"type": "object", "properties": {
            key: {} for key in keys.split()}}} for name, keys in fields.items()]}
    elif method == "tools/call":
        name = request["params"]["name"]
        args = request["params"]["arguments"]
        with open(log, "a", encoding="utf-8") as trace:
            trace.write(name + "\n")
        with open(state, encoding="utf-8") as source:
            messages = json.load(source)
        if name == "listAccounts" and not messages:
            # The server's real-time startup pass runs before these explicitly clocked
            # scenarios begin. Do not commit a machine-clock baseline for an empty fixture.
            payload = {"error": "invoice journey fixture is not populated yet"}
        elif name == "listAccounts":
            payload = [{"id": "fake-account", "type": "imap"}]
        elif name == "listFolders":
            payload = [{"accountId": "fake-account", "path": folder, "totalMessages": len(messages)}]
        elif name == "refreshFolder":
            payload = {"success": True, "status": "loaded", "folderPath": folder,
                       "updateConfirmed": True, "totalAfter": len(messages)}
        elif name == "searchMessages":
            assert args["folderPath"] == folder and args["query"] == ""
            assert not args["includeSubfolders"] and not args["searchBody"] and not args["dedupByMessageId"]
            start = datetime.fromisoformat(args["startDate"]) if "startDate" in args else None
            end = datetime.fromisoformat(args["endDate"]) if "endDate" in args else None
            selected = [m for m in messages if (start is None or datetime.fromisoformat(m["date"]) >= start)
                        and (end is None or datetime.fromisoformat(m["date"]) <= end)]
            offset, limit = args.get("offset", 0), args.get("maxResults", 50)
            headers = [{k: v for k, v in m.items() if k != "body"} for m in selected]
            payload = {"messages": headers[offset:offset + limit], "totalMatches": len(headers),
                       "offset": offset, "limit": limit, "hasMore": offset + limit < len(headers),
                       "truncated": False, "folderRefresh": {"updateConfirmed": True}}
            if args.get("countOnly"):
                payload["count"] = len(headers)
        elif name == "getMessage":
            assert not (args["rawSource"] or args["saveAttachments"] or args["includeInlineImages"])
            message = next(m for m in messages if m["id"] == args["messageId"])
            payload = {"id": message["id"], "body": message["body"]}
        else:
            raise AssertionError(f"unexpected tool {name}")
        result = {"content": [{"type": "text", "text": json.dumps(payload)}]}
    else:
        raise AssertionError(method)
    print(json.dumps({"jsonrpc": "2.0", "id": request["id"], "result": result}), flush=True)
