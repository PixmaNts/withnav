"""Loopback stand-ins for what the assistant talks to: the Bot API, a model provider, an MCP server.

Each keeps what it received, so that a journey asserts on what left the assistant. A request a
fake did not expect is an entry of its `errors`, which every journey checks at its end.
"""

import http.server
import json
import threading
import time


class Fake:
    """A JSON-over-POST server on a free loopback port."""

    def __init__(self):
        self.changed = threading.Condition()
        self.errors = []
        fake = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass

            def do_POST(self):
                body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
                try:
                    status, kind, answer = fake.answer(
                        self.path, self.headers, json.loads(body) if body else {}
                    )
                except Exception as error:  # noqa: BLE001 - reported by the journey
                    fake.fail(f"{type(error).__name__}: {error}")
                    status, kind, answer = 500, "application/json", b"{}"
                try:
                    self.send_response(status)
                    self.send_header("Content-Type", kind)
                    self.send_header("Content-Length", str(len(answer)))
                    self.end_headers()
                    self.wfile.write(answer)
                except OSError:
                    pass  # The assistant hung up, as it does when it stops.

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.server.daemon_threads = True
        self.url = f"http://127.0.0.1:{self.server.server_port}"
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def fail(self, text):
        with self.changed:
            self.errors.append(text)

    def close(self):
        self.server.shutdown()
        self.server.server_close()


def as_json(value, status=200):
    return status, "application/json", json.dumps(value).encode()


class Bot(Fake):
    """The Bot API of one bot and its private chat with the owner.

    `getUpdates` filters by offset as Telegram does, with one difference on purpose: an update
    already confirmed is kept and served again to whoever asks from an older offset, so an
    assistant that forgot where it was is caught handling it twice.
    """

    TOKEN = "123456:acceptance-bot"
    OWNER = 4242

    def __init__(self):
        self.updates = []
        self.polls = []
        self.messages = []
        self.callback_answers = []
        self.cleared_keyboards = []
        super().__init__()

    def answer(self, path, _headers, body):
        prefix = f"/bot{self.TOKEN}/"
        if not path.startswith(prefix):
            raise ValueError(f"unexpected Bot API path or token: {path}")
        method = path[len(prefix) :]
        with self.changed:
            if method == "getUpdates":
                return as_json({"ok": True, "result": self._updates(body)})
            if method == "sendMessage":
                message_id = 1000 + len(self.messages)
                self.messages.append({**body, "message_id": message_id})
                chat = {"id": body.get("chat_id"), "type": "private"}
                result = {"message_id": message_id, "chat": chat, "date": int(time.time())}
                return as_json({"ok": True, "result": result})
            if method == "answerCallbackQuery":
                self.callback_answers.append(body)
                return as_json({"ok": True, "result": True})
            if method == "editMessageReplyMarkup":
                self.cleared_keyboards.append(body.get("message_id"))
                return as_json({"ok": True, "result": {"message_id": body.get("message_id")}})
        raise ValueError(f"unexpected Bot API method: {method}")

    def _updates(self, body):
        offset = body.get("offset")
        self.polls.append(offset)

        def pending():
            if offset is not None and offset < 0:
                return self.updates[offset:]
            return [u for u in self.updates if u["update_id"] >= (offset or 0)]

        # Shorter than Telegram's long poll, so that a stop never waits on it.
        self.changed.wait_for(pending, timeout=min(body.get("timeout") or 0, 0.5))
        return pending()

    def tap(self, message, label, by=OWNER):
        """`by` presses the button `label` under `message`; returns the callback's id."""
        buttons = [b for row in message["reply_markup"]["inline_keyboard"] for b in row]
        data = next(b["callback_data"] for b in buttons if b["text"] == label)
        with self.changed:
            number = len(self.updates) + 1
            callback = {
                "id": f"tap-{number}",
                "from": {"id": by, "is_bot": False, "first_name": "x"},
                "message": {
                    "message_id": message["message_id"],
                    "date": int(time.time()),
                    "chat": {"id": message["chat_id"], "type": "private"},
                    "text": message["text"],
                },
                "chat_instance": "acceptance",
                "data": data,
            }
            self.updates.append({"update_id": number, "callback_query": callback})
            self.changed.notify_all()
        return callback["id"]

    def handled(self, callback_id):
        """Whether the assistant asked for what comes after this tap, so is done with it."""
        after = int(callback_id.removeprefix("tap-")) + 1
        with self.changed:
            return any(offset is not None and offset >= after for offset in self.polls)

    def answered(self, callback_id):
        with self.changed:
            return [a for a in self.callback_answers if a.get("callback_query_id") == callback_id]

    def questions(self, text=""):
        """The messages with buttons whose text holds `text`."""
        with self.changed:
            return [m for m in self.messages if m.get("reply_markup") and text in m["text"]]

    def notices(self):
        """The texts of the messages without buttons."""
        with self.changed:
            return [m["text"] for m in self.messages if not m.get("reply_markup")]


def labels(question):
    return [b["text"] for row in question["reply_markup"]["inline_keyboard"] for b in row]


class Call:
    """A model's answer that calls one tool; `then` follows once it answered: a text, or a `Call`."""

    def __init__(self, name, arguments, then="Terminé."):
        self.name = name
        self.arguments = arguments
        self.then = then


class Model(Fake):
    """A provider of a chat model and of a decision model.

    `replies` maps a piece of the last user message to a text or a `Call`; after the tool answered,
    the model says « Terminé. ». `decide` answers a workflow's decision from the state it is given.
    The questions of the permission flow are answered « acts outside », so a call is asked about;
    with `permission = "requested"` they are answered « the owner asked for it », so it is not.

    Bosco also has a finished conversation read for what it teaches about the owner: `readings`
    keeps what each such call was given, and `lessons` maps a piece of the owner's messages to the
    lessons to answer, none without it.
    """

    # What only the instructions of that reading say.
    READER = "worth remembering"

    KEY = "synthetic-acceptance-provider-key"

    def __init__(self, decide=None):
        self.replies = {}
        self.permission = "external_effect"
        self.decide = decide
        self.decisions = []
        self.prompts = []
        self.readings = []
        self.lessons = {}
        super().__init__()

    def answer(self, path, headers, body):
        if headers.get("Authorization") != f"Bearer {self.KEY}":
            raise ValueError(f"{path} called without the provider's key")
        if path.endswith("/systemone"):
            return self._system_one(body)
        if path.endswith("/chat/completions"):
            return self._chat(body)
        raise ValueError(f"unexpected provider path: {path}")

    def _system_one(self, body):
        answers = {}
        for name, question in body["questions"].items():
            if question.get("type") != "choice":
                answers[name] = {"type": "noul", "noul": float(name == self.permission)}
                continue
            state = json.loads(body["state"])
            choice = self.decide(state)
            with self.changed:
                self.decisions.append((state, choice))
            odds = {key: float(key == choice) for key in question["criteria"]}
            answers[name] = {
                "type": "choice",
                "choice": choice,
                "probabilities": odds,
                "confidence": 1.0,
            }
        return as_json({"answers": answers, "usage": {"input_tokens": 5, "output_tokens": 1}})

    def _chat(self, body):
        messages = body["messages"]
        if self.READER in str(messages[0]["content"]):
            return self._read(body)
        last = max(i for i, m in enumerate(messages) if m["role"] == "user")
        content = messages[last]["content"]
        if not isinstance(content, str):
            content = " ".join(part.get("text", "") for part in content)
        prompt = content
        with self.changed:
            self.prompts.append(prompt)
        called = 1
        reply = next((r for piece, r in self.replies.items() if piece in prompt), None)
        for number in range(sum(m["role"] == "tool" for m in messages[last + 1 :])):
            reply = reply.then if isinstance(reply, Call) else "Terminé."
            called = number + 2
        if reply is None:
            raise ValueError(f"no scripted reply for: {prompt[:300]}")
        if isinstance(reply, Call):
            offered = [tool["function"]["name"] for tool in body.get("tools") or []]
            if reply.name not in offered:
                raise ValueError(f"{reply.name} was not offered to the model: {offered}")
            function = {"name": reply.name, "arguments": json.dumps(reply.arguments)}
            call = {"index": 0, "id": f"call-{called}", "type": "function", "function": function}
            delta, finish = {"tool_calls": [call]}, "tool_calls"
        else:
            delta, finish = {"content": reply}, "stop"
        return self._stream(delta, finish)

    def _read(self, body):
        if body.get("tools"):
            raise ValueError("the reading of a conversation was offered tools")
        given = json.loads(body["messages"][-1]["content"])
        with self.changed:
            self.readings.append(given)
        typed = " ".join(m["text"] for m in given["messages"] if m["who"] == "owner")
        lessons = next((found for piece, found in self.lessons.items() if piece in typed), [])
        return self._stream({"content": json.dumps({"done": True, "lessons": lessons})}, "stop")

    def _stream(self, delta, finish):
        chunk = {"choices": [{"index": 0, "finish_reason": finish, "delta": delta}]}
        return 200, "text/event-stream", f"data: {json.dumps(chunk)}\n\ndata: [DONE]\n\n".encode()


class Mcp(Fake):
    """An MCP server over HTTP with one tool; `handle(arguments)` gives its structured answer."""

    def __init__(self, tool, properties, handle):
        self.tool = tool
        self.properties = properties
        self.handle = handle
        self.calls = []
        super().__init__()

    def answer(self, _path, _headers, body):
        if "id" not in body:
            return 202, "application/json", b""
        params = body.get("params") or {}
        method = body.get("method")
        if method == "initialize":
            result = {
                "protocolVersion": params.get("protocolVersion"),
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "acceptance", "version": "1"},
            }
        elif method == "tools/list":
            schema = {
                "type": "object",
                "properties": {name: {"type": "string"} for name in self.properties},
                "required": self.properties,
                "additionalProperties": False,
            }
            described = {"name": self.tool, "description": "Fake tool.", "inputSchema": schema}
            result = {"tools": [described]}
        elif method == "tools/call" and params.get("name") == self.tool:
            with self.changed:
                self.calls.append(params["arguments"])
            answer = self.handle(params["arguments"])
            text = {"type": "text", "text": json.dumps(answer)}
            result = {"content": [text], "structuredContent": answer, "isError": False}
        else:
            raise ValueError(f"unexpected MCP request: {body}")
        return as_json({"jsonrpc": "2.0", "id": body["id"], "result": result})
