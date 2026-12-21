"""Deterministic stateless Streamable HTTP MCP fixture on loopback, for browser walkthroughs of the
assistant against a real `assistant serve` (the Rust tests serve the same protocol in-process from
crates/assistant/tests/support/personas.rs).

Usage: mcp_http_server.py <calls-file> <tool> [<tool> ...]

Serves POST /mcp with one JSON body per request (no SSE stream: GET answers 405), offering the
named tools, each taking {"text": string}. Every tools/call is appended to <calls-file> as one
JSON line {"name", "arguments"} before it is answered with "FIXTURE_RESULT <text>", so a test
counts the calls that reached the server. Prints "PORT <n>" once listening on an ephemeral port.
"""
import json
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

CALLS, TOOLS = sys.argv[1], sys.argv[2:]


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def reply(self, status, body=None):
        data = b"" if body is None else json.dumps(body).encode()
        self.send_response(status)
        if body is not None:
            self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        self.reply(405)

    def do_DELETE(self):
        self.reply(202)

    def do_POST(self):
        length = int(self.headers.get("content-length") or 0)
        try:
            message = json.loads(self.rfile.read(length) or b"{}")
        except ValueError:
            return self.reply(400)
        if "id" not in message:
            return self.reply(202)
        method, params = message.get("method"), message.get("params") or {}
        if method == "initialize":
            result = {
                "protocolVersion": params.get("protocolVersion"),
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "fixture", "version": "1"},
            }
        elif method == "tools/list":
            schema = {"type": "object", "properties": {"text": {"type": "string"}}}
            result = {"tools": [{"name": t, "description": "fixture tool", "inputSchema": schema} for t in TOOLS]}
        elif method == "tools/call":
            arguments = params.get("arguments") or {}
            with open(CALLS, "a", encoding="utf-8") as calls:
                calls.write(json.dumps({"name": params.get("name"), "arguments": arguments}) + "\n")
            text = "FIXTURE_RESULT %s" % arguments.get("text", "")
            result = {"content": [{"type": "text", "text": text}]}
        else:
            error = {"code": -32601, "message": "unknown method"}
            return self.reply(200, {"jsonrpc": "2.0", "id": message["id"], "error": error})
        self.reply(200, {"jsonrpc": "2.0", "id": message["id"], "result": result})


server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
print("PORT %d" % server.server_address[1], flush=True)
server.serve_forever()
