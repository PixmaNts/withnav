"""A synthetic Thunderbird MCP server over newline JSON-RPC stdio, for the mail intake tests.

It serves one local account `acct` with one folder `/INBOX` whose messages are read, at every
call, from the JSON file named by TB_STATE: {"messages": [{"id", "date", "author", "subject",
"body"}]}. Only the read tools the reader uses exist, with the answers the reader checks:
listAccounts, listFolders, searchMessages (dates inclusive, ascending, paged, countOnly),
getMessage and refreshFolder. Nothing is ever changed. No network, no real mailbox.
"""
import json
import os
import sys
from datetime import datetime

FOLDER = "/INBOX"
ACCOUNT = "acct"

def state():
    with open(os.environ["TB_STATE"]) as handle:
        return json.load(handle)["messages"]

def when(text):
    return datetime.fromisoformat(text.replace("Z", "+00:00"))

def send(identifier, result):
    print(json.dumps({"jsonrpc": "2.0", "id": identifier, "result": result}), flush=True)

def text(payload):
    return {"content": [{"type": "text", "text": json.dumps(payload)}], "isError": False}

def schema(fields):
    return {"type": "object", "properties": {field: {} for field in fields}}

TOOLS = {
    "listAccounts": [],
    "listFolders": ["accountId", "folderPath"],
    "searchMessages": ["query", "folderPath", "startDate", "endDate", "maxResults", "offset",
                       "sortOrder", "includeSubfolders", "searchBody", "dedupByMessageId",
                       "countOnly"],
    "getMessage": ["messageId", "folderPath", "saveAttachments", "includeInlineImages",
                   "bodyFormat", "rawSource"],
    "refreshFolder": ["folderPath"],
}

def matching(args):
    found = state()
    if args.get("startDate"):
        found = [m for m in found if when(m["date"]) >= when(args["startDate"])]
    if args.get("endDate"):
        found = [m for m in found if when(m["date"]) <= when(args["endDate"])]
    return sorted(found, key=lambda m: (when(m["date"]), m["id"]))

def call(name, args):
    messages = state()
    if name == "listAccounts":
        return [{"id": ACCOUNT, "type": "none"}]
    if name == "listFolders":
        return [{"accountId": ACCOUNT, "path": FOLDER, "totalMessages": len(messages)}]
    if name == "refreshFolder":
        return {"success": True, "updateConfirmed": True, "status": "loaded",
                "folderPath": FOLDER, "totalAfter": len(messages)}
    if name == "searchMessages":
        found = matching(args)
        if args.get("countOnly"):
            return {"count": len(found)}
        offset, limit = args.get("offset", 0), args.get("maxResults", 50)
        page = found[offset:offset + limit]
        return {"messages": [{"id": m["id"], "folderPath": FOLDER, "date": m["date"],
                              "author": m["author"], "subject": m["subject"]} for m in page],
                "totalMatches": len(found), "offset": offset, "limit": limit,
                "hasMore": offset + len(page) < len(found)}
    if name == "getMessage":
        for m in messages:
            if m["id"] == args.get("messageId"):
                return {"id": m["id"], "body": m["body"]}
        return {"error": "not found"}
    return {"error": "unknown tool"}

for line in sys.stdin:
    message = json.loads(line)
    method, identifier = message.get("method"), message.get("id")
    if method == "initialize":
        send(identifier, {"protocolVersion": "2025-11-25", "capabilities": {"tools": {}},
                          "serverInfo": {"name": "thunderbird-fixture", "version": "1"}})
    elif method == "tools/list":
        send(identifier, {"tools": [{"name": name, "description": name, "inputSchema": schema(fields)}
                                    for name, fields in TOOLS.items()]})
    elif method == "tools/call":
        params = message["params"]
        send(identifier, text(call(params["name"], params.get("arguments") or {})))
    elif identifier is not None:
        print(json.dumps({"jsonrpc": "2.0", "id": identifier,
                          "error": {"code": -32601, "message": "Method not found"}}), flush=True)
