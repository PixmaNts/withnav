"""A backup taken while work is pending, finished since by the source: the copy repeats nothing."""

import json
from datetime import datetime, timedelta, timezone

from harness.fakes import Bot, Call, Mcp, Model
from harness.browser import drive
from harness.world import Bosco, write_config

TOOL = "mcp__mail__send"
SEND = {"server": "mail", "name": "send", "result": {"sent": {"type": "boolean"}}}


def workflow(name, subscribe, message, ask=False):
    send = {"id": "send", "tool": {**SEND, "arguments": {"message": message}}}
    question = {
        "context": message,
        "options": ["envoyer", "garder"],
        "on_answer": {"envoyer": [send], "garder": []},
        "on_refused": [],
    }
    return {
        "lang": 1,
        "kind": "workflow",
        "id": name,
        "persona": "budget",
        "mode": "parallel",
        "sensitivity": "private",
        "ask_on_telegram": ask,
        "inputs": [],
        "subscribe": [subscribe],
        "limits": {"allowance_s": 60},
        "outputs": {},
        "steps": [{"id": "sure", "ask": question}] if ask else [send],
    }


def run(report, world):
    mail = world.fake(Mcp("send", ["message"], lambda _: {"sent": True}))
    model = world.fake(Model())
    bot = world.fake(Bot())
    env = write_config(world.folder / "home", model, mcp={"mail": mail}, telegram=bot)
    source = Bosco(world, "home", env).start().pair()

    def sent():
        return sorted(call["message"] for call in mail.calls)

    def note(bosco, name, text):
        sentence = f"Lance {name} : {text}."
        arguments = {"workflow": name, "reference": text, "text": text}
        model.replies[sentence] = Call("workflow_run_note", arguments)
        return bosco.say("bosco", sentence)[1]

    def titles(bosco):
        return {t["title"] for t in bosco.items("tasks?limit=200")}

    def create(bosco, title):
        bosco.request("POST", "tasks", {"title": title, "category": "essai"})

    source.add_personas("budget")
    source.grant("budget", mcp=("mail", "send"))
    source.grant("bosco", tool_group=("workflow_notes", "workflow_run_note"))
    source.stop()
    source.start()
    source.wait_for_tool("budget", "mail")
    model.replies["Envoie un essai."] = Call(TOOL, {"message": "essai"})
    source.say("budget", "Envoie un essai.", decision="allow_always")

    on_note = {"event": "owner.note@1"}
    text = "event.payload.text"
    source.approve(source.propose(model, workflow("direct", on_note, text)))
    offered = source.propose(model, workflow("asked", on_note, text, ask=True))
    report.check("the proposal shows its right to ask on Telegram", json.loads(offered["definition"]["definition"])["ask_on_telegram"] is True)
    source.approve(offered)
    quiet = workflow("quiet", on_note, text, ask=True)
    quiet.pop("ask_on_telegram")
    source.approve(source.propose(model, quiet))
    note(source, "quiet", "sans Telegram")
    waiting = report.wait("a question without Telegram rights waits on Today", lambda: [q for q in source.items("questions") if q.get("from") == "quiet"])
    drive(report, world, "quietQuestion", "the question without Telegram rights appears on Today", link=source.pairing_link())
    report.equal("the question without Telegram rights sends nothing", bot.questions("sans Telegram"), [])
    source.request("POST", f"questions/{waiting[0]['id']}", {"reply": "option", "option": "garder"})
    note(source, "direct", "avant")
    create(source, "Créée avant la sauvegarde")
    note(source, "asked", "question")
    question = report.wait(
        "a run waits on a Telegram question", lambda: bot.questions("question")
    )[0]
    due = datetime.now(timezone.utc) + timedelta(seconds=25)
    at = due.isoformat(timespec="seconds")
    scheduled = workflow("once", {"event": "clock.once@1", "at": at}, "'horaire'")
    source.approve(source.propose(model, scheduled))
    report.require(
        "before the backup, what was asked for was sent once",
        sent() == ["avant", "essai"],
        f"{sent()}, {model.errors}",
    )

    backup = world.folder / "backup"
    code, out, err = source.run("backup", backup)
    report.require("backup succeeds while Bosco runs", code == 0, err)
    report.require("the schedule was still to come", datetime.now(timezone.utc) < due, "too slow")
    code, _, _ = source.run("backup", backup)
    report.check("a second backup into the same folder is refused", code != 0, f"exit {code}")

    # After the backup the source goes on, then stops for good.
    create(source, "Créée après la sauvegarde")
    tap = bot.tap(question, "envoyer")
    report.wait("the source home's question is answered", lambda: bot.answered(tap))
    once = ["avant", "essai", "horaire", "question"]
    report.wait(
        "the source sends the answered message and the scheduled one",
        sent,
        lambda messages: messages == once,
        seconds=60,
    )
    source.stop()
    messages = len(bot.messages)

    copy = Bosco(world, "restored", env)
    code, out, err = world.run("restore", backup, "--home", copy.home)
    report.require("restore fills a new home", code == 0, err)
    report.check(
        "it says what the first start will stop", "1 unfinished workflow run(s)" in out, out + err
    )
    code, _, _ = world.run("restore", backup, "--home", copy.home)
    report.check("restoring over a home in use is refused", code != 0, f"exit {code}")
    code, out, err = copy.run("health")
    health = json.loads(out)
    report.equal(
        "health finds the restored home sound",
        (code, health["status"], health["quick_check"]),
        (0, "ok", "ok"),
    )

    copy.start().pair()
    copy.wait_for_tool("budget", "mail")
    found = titles(copy)
    report.check(
        "the restored home holds what the backup held, and nothing later",
        "Créée avant la sauvegarde" in found and "Créée après la sauvegarde" not in found,
        found,
    )
    report.equal(
        "its waiting run is stopped, not resumed",
        [r["state"] for r in copy.items("runs?workflow=asked")],
        ["stopped"],
    )
    report.equal("no question is left pending", copy.items("questions?state=pending"), [])
    # The old button, tapped again, then new work: were a message to go twice, it would go first.
    tap = bot.tap(question, "envoyer")
    report.wait("the old question's button is told off", lambda: bot.answered(tap))
    note(copy, "direct", "nouveau")
    # Every worker of Bosco looks for work at least once a minute. A schedule set further
    # than that, once it ran, shows that each of them had its chance to send something again.
    later = datetime.now(timezone.utc) + timedelta(seconds=70)
    at = later.isoformat(timespec="seconds")
    fresh = workflow("later", {"event": "clock.once@1", "at": at}, "'plus tard'")
    copy.approve(copy.propose(model, fresh))
    report.wait(
        "new work runs normally, a new schedule included",
        sent,
        lambda messages: "nouveau" in messages and "plus tard" in messages,
        seconds=120,
    )
    report.equal("nothing was sent again", sent(), sorted([*once, "nouveau", "plus tard"]))
    told = bot.messages[messages:]
    report.equal("Telegram got nothing from the restored home", told, [])
    report.equal("the schedule that passed did not run", copy.items("runs?workflow=once"), [])
    report.equal("the fakes got only expected requests", world.unexpected(), [])
