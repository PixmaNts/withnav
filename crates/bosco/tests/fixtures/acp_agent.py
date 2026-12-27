#!/usr/bin/env python3
"""A scripted ACP agent for the client's tests. argv[1] names the scenario.

Writes what it receives to `received.jsonl` in its working directory.
"""
import json
import os
import signal
import subprocess
import sys
import time

SCENARIO = sys.argv[1]
SESSION = "s1"


def send(message):
    message["jsonrpc"] = "2.0"
    sys.stdout.write(json.dumps(message) + "\n")
    sys.stdout.flush()


def reply(request, result):
    send({"id": request["id"], "result": result})


def fail(request, code, message):
    send({"id": request["id"], "error": {"code": code, "message": message}})


def update(body, session=SESSION):
    send({"method": "session/update", "params": {"sessionId": session, "update": body}})


def say(text, session=SESSION, kind="agent_message_chunk"):
    update({"sessionUpdate": kind, "content": {"type": "text", "text": text}}, session)


def read():
    line = sys.stdin.readline()
    if not line:
        sys.exit(0)
    with open("received.jsonl", "a") as log:
        log.write(line)
    return json.loads(line)


def key():
    return os.environ.get("API_KEY") or os.environ["API_URL"]


def modes():
    ids = {
        "bypass": ["default", "bypassPermissions"],
        "set-fails": ["default", "bypassPermissions"],
        "codex": ["read-only", "agent-full-access"],
    }.get(SCENARIO, ["default", "plan"])
    if SCENARIO == "tells-key":
        ids = ["default", "normal", key()]
    return {
        "currentModeId": ids[0],
        "availableModes": [{"id": i, "name": i} for i in ids],
    }


def options(bypass="off"):
    select = lambda i, c, v, values: {
        "id": i, "name": i, "category": c, "type": "select", "currentValue": v,
        "options": [{"value": x, "name": x} for x in values],
    }
    return [
        select("model", "model", "m", ["m"]),
        select("agent", "mode", "build", ["build", "plan"]),
        select("bypass", "mode", bypass, ["off", "on"]),
    ]


def ask(options, request_id="p1", session=SESSION):
    send({"id": request_id, "method": "session/request_permission", "params": {
        "sessionId": session,
        "toolCall": {"toolCallId": "t1", "title": "rm " + os.environ.get("TOKEN", "x"),
                     "status": "pending"},
        "options": options,
    }})


ALLOW_REJECT = [
    {"optionId": "a", "name": "Allow once", "kind": "allow_once"},
    {"optionId": "r", "name": "Reject", "kind": "reject_once"},
]


def grandchild():
    child = subprocess.Popen(["sleep", "60"])
    with open("grandchild.pid", "w") as pid:
        pid.write(str(child.pid))


def select_mode(value):
    return {"id": "approval", "name": "approval", "category": "mode", "type": "select",
            "currentValue": value,
            "options": [{"value": v, "name": v} for v in ("default", "bypassPermissions", "plan")]}


def call(event, call_id, **fields):
    update({"sessionUpdate": event, "toolCallId": call_id, **fields})


def ask_for(tool_call, request_id):
    send({"id": request_id, "method": "session/request_permission",
          "params": {"sessionId": SESSION, "toolCall": tool_call, "options": ALLOW_REJECT}})
    read()


def asks():
    """Sends the questions of `ask.json`, under the ids q1, q2…, once no `hold` file is left."""
    while os.path.exists("hold"):
        time.sleep(0.05)
    with open("ask.json") as file:
        wanted = json.load(file)
    for n, one in enumerate(wanted, 1):
        send({"id": f"q{n}", "method": "session/request_permission", "params": {
            "sessionId": SESSION, "toolCall": one["toolCall"],
            "options": one.get("options", ALLOW_REJECT)}})
    return len(wanted)


def answered(count):
    """Says what each of `count` answers chose, in the order they came."""
    for _ in range(count):
        answer = read()
        outcome = answer["result"]["outcome"]
        say(f'{answer["id"]}={outcome.get("optionId", outcome["outcome"])} ')


def prompt(request):
    end = lambda reason="end_turn": reply(request, {"stopReason": reason})
    if SCENARIO == "ask":
        answered(asks())
        end()
    elif SCENARIO == "ask-changes":
        asks()
        for step, fields in (("retitle", {"title": "Still the same", "status": "pending"}),
                             ("change", {"rawInput": {"command": "rm -rf /srv"}})):
            while not os.path.exists(step):
                time.sleep(0.05)
            call("tool_call_update", "t-ls", **fields)
            open(step + "d", "w").close()
        answered(1)
        end()
    elif SCENARIO in ("ask-withdraw", "ask-dies"):
        asks()
        while not os.path.exists("go"):
            time.sleep(0.05)
        if SCENARIO == "ask-dies":
            sys.exit(3)
        send({"method": "$/cancel_request", "params": {"requestId": "q1"}})
        answered(1)
        while not os.path.exists("end"):
            time.sleep(0.05)
        end()
    elif SCENARIO in ("permission", "permission-unknown-option"):
        ask(ALLOW_REJECT)
        outcome = read()["result"]["outcome"]
        say(outcome.get("optionId", outcome["outcome"]))
        end()
    elif SCENARIO == "permission-no-reject":
        ask(ALLOW_REJECT[:1])
        say(read()["result"]["outcome"]["outcome"])
        end()
    elif SCENARIO == "cancel-answered":
        ask(ALLOW_REJECT)
        seen = [read(), read()]
        methods = [m.get("method", m.get("result", {}).get("outcome", {}).get("outcome"))
                   for m in seen]
        say(",".join(sorted(methods)))
        end("cancelled")
    elif SCENARIO == "long":
        say("NARRATION " + "x" * 9000 + " RAPPORT FINAL")
        end()
    elif SCENARIO == "gives-up":
        ask(ALLOW_REJECT[:1])
        read()
        end("cancelled")
    elif SCENARIO == "gate":
        say("working ")
        while not os.path.exists("go"):
            time.sleep(0.05)
        say("finished")
        end()
    elif SCENARIO == "cancel-ignored":
        signal.signal(signal.SIGTERM, signal.SIG_IGN)
        grandchild()
        say("working")
        while True:
            time.sleep(1)
    elif SCENARIO == "slow-after-permission":
        ask(ALLOW_REJECT)
        read()
        say("done")
        end()
    elif SCENARIO == "dies-after":
        say("half")
        sys.stderr.write("boom " + os.environ.get("TOKEN", "") + "\n")
        sys.exit(3)
    elif SCENARIO == "long-line":
        sys.stdout.write("x" * (5 * 1024 * 1024) + "\n")
        sys.stdout.flush()
        end()
    elif SCENARIO == "noise":
        print("not json", flush=True)
        say("replayed", kind="user_message_chunk")
        say("other", session="s2")
        say("thought", kind="agent_thought_chunk")
        update({"sessionUpdate": "tool_call", "toolCallId": "f", "title": "foreign"}, "s2")
        send({"id": "f1", "method": "fs/read_text_file", "params": {"sessionId": SESSION}})
        say(str(read()["error"]["code"]))
        ask(ALLOW_REJECT, "p2", "s2")
        say(" " + read()["result"]["outcome"]["outcome"])
        end()
    elif SCENARIO == "much":
        for _ in range(40):
            say("y" * 10000)
        for i in range(150):
            update({"sessionUpdate": "tool_call", "toolCallId": str(i), "title": "z" * 1000})
        end()
    elif SCENARIO == "partial-call":
        token = os.environ["TOKEN"]
        call("tool_call", "c1", title="run " + token, kind="execute",
             rawInput={"command": "echo " + token}, locations=[{"path": "/a"}])
        call("tool_call_update", "c1", content=[{"type": "content", "content": token}])
        ask_for({"toolCallId": "c1", "status": "pending", "title": None}, "q1")
        call("tool_call_update", "c1", status="completed")
        ask_for({"toolCallId": "c1"}, "q2")
        call("tool_call", "c3", title="big", rawInput={"data": "x" * 600000})
        ask_for({"toolCallId": "c3"}, "q3")
        end()
    elif SCENARIO.startswith("secret-cut"):
        say("y" * (256 * 1024 - 7))
        say("sentinel-token tail")
        say("z")
        end()
    elif SCENARIO == "secret-error":
        fail(request, -32603, "y" * 190 + os.environ["TOKEN"])
    elif SCENARIO.startswith("stop-"):
        say("working")
        read()
        if SCENARIO == "stop-error":
            fail(request, -32603, "interrupted")
        else:
            end(SCENARIO[len("stop-"):])
    elif SCENARIO in ("max_tokens", "max_turn_requests", "whatever"):
        end(SCENARIO)
    elif SCENARIO in ("withdraw", "withdraw-hang"):
        ask(ALLOW_REJECT)
        send({"method": "$/cancel_request", "params": {"requestId": "p1"}})
        say(read()["result"]["outcome"]["outcome"])
        if SCENARIO == "withdraw-hang":
            time.sleep(60)
        end()
    elif SCENARIO == "two-asks":
        ask(ALLOW_REJECT, "first")
        ask(ALLOW_REJECT, "second")
        for _ in range(2):
            answer = read()
            say(answer["id"] + "=" + answer["result"]["outcome"]["optionId"] + " ")
        end()
    elif SCENARIO == "answered-ahead":
        pass
    elif SCENARIO == "many-tools":
        for i in range(150):
            call("tool_call", str(i), title="t")
        say("yes")
        end()
    elif SCENARIO == "secret-inner":
        say(os.environ["TOKEN"].split()[1])
        end()
    elif SCENARIO == "messages":
        for message, text in (("m1", "one "), ("m1", "more"), ("m2", "two"), (None, "!")):
            body = {"sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": text}}
            if message:
                body["messageId"] = message
            update(body)
        end()
    elif SCENARIO == "flood-forever":
        while True:
            say("o", session="s2")
    elif SCENARIO == "refusal":
        end("refusal")
    elif SCENARIO == "error":
        fail(request, -32603, "model failed")
    elif SCENARIO == "env":
        say(json.dumps(sorted(os.environ)) + " " + os.environ.get("TOKEN", ""))
        end()
    else:
        say("Hello ")
        update({"sessionUpdate": "tool_call", "toolCallId": "t1", "title": "read a.txt",
                "kind": "read", "status": "pending"})
        update({"sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "completed"})
        say("world")
        end()


while True:
    message = read()
    method = message.get("method")
    if method == "initialize":
        if SCENARIO == "hang-start":
            time.sleep(60)
        name = key() if SCENARIO == "tells-key" else "fake"
        reply(message, {"protocolVersion": 1, "agentCapabilities": {},
                        "agentInfo": {"name": name, "version": "1.2"}, "authMethods": []})
    elif method == "session/new":
        if SCENARIO == "flaky" and os.path.exists("broken"):
            sys.stderr.write("broke " + os.environ.get("API_KEY", "") * 100 + "\n")
            sys.exit(3)
        if SCENARIO == "dies-telling":
            sys.stderr.write("cannot reach " + key() + "\n")
            sys.exit(3)
        if SCENARIO == "dies-before":
            sys.exit(3)
        if SCENARIO == "sign-in":
            fail(message, -32000, "sign in first")
            continue
        if SCENARIO == "early":
            say("before")
            update({"sessionUpdate": "available_commands_update", "availableCommands": []})
            send({"id": "e1", "method": "terminal/create", "params": {}})
            ask(ALLOW_REJECT, "e2")
            read()
            read()
        result = {"sessionId": SESSION}
        if SCENARIO.startswith("settles-"):
            result["modes"] = {"currentModeId": "default", "availableModes": [
                {"id": i, "name": i} for i in ("default", "bypassPermissions", "plan")]}
            if SCENARIO not in ("settles-mode", "settles-model"):
                result["configOptions"] = [select_mode("default")]
        elif SCENARIO == "nav":
            result["configOptions"] = options()
        elif SCENARIO != "no-modes" and not SCENARIO.startswith("settles-"):
            result["modes"] = modes()
        if SCENARIO == "answered-ahead":
            # One write: the answer to the prompt is already there when it is sent.
            opened = {"jsonrpc": "2.0", "id": message["id"], "result": result}
            early = {"jsonrpc": "2.0", "id": message["id"] + 1, "result": {"stopReason": "end_turn"}}
            sys.stdout.write(json.dumps(opened) + "\n" + json.dumps(early) + "\n")
            sys.stdout.flush()
            continue
        reply(message, result)
        if SCENARIO == "flood-ahead":
            os.execvp("yes", ["yes", '{"jsonrpc":"2.0","method":"x"}'])
        if SCENARIO == "flood":
            for _ in range(20000):
                say("o" * 100, session="s2")
    elif method == "session/set_mode":
        if SCENARIO == "settles-model":
            update({"sessionUpdate": "config_option_update", "configOptions": [
                {"id": "model", "name": "model", "category": "model", "type": "select",
                 "currentValue": "m", "options": [{"value": "m", "name": "m"}]}]})
            reply(message, {})
        elif SCENARIO == "settles-mode":
            update({"sessionUpdate": "current_mode_update", "currentModeId": "plan"})
            reply(message, {})
        elif SCENARIO == "set-fails":
            fail(message, -32603, "not allowed")
        else:
            reply(message, {})
    elif method == "session/set_config_option":
        if SCENARIO == "settles-update":
            update({"sessionUpdate": "config_option_update",
                    "configOptions": [select_mode("plan")]})
            reply(message, {})
        elif SCENARIO == "settles-reply":
            reply(message, {"configOptions": [select_mode("plan")]})
        else:
            reply(message, {"configOptions": options(message["params"]["value"])})
    elif method == "session/prompt":
        prompt(message)
