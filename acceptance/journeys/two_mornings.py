"""Two mornings of a watch the owner approved once: search, judge, ask on Telegram, delegate."""

from harness.fakes import Bot, Call, Mcp, Model, labels
from harness.world import Assistant, write_config

WORKFLOW = "morning-offers"
TOOL = "mcp__shop__search_offers"
ORDER = "mcp__orders__place_order"
QUERY = "lampe de bureau"
LINK = "https://bosco.example/#taches/"
# The owner's first message to Budget: a request, and a taste that will outlive it.
SEARCH_ONCE = "Cherche une fois. J’aime le laiton."
ANSWER = "La lampe de laiton est retenue.\nPrix vérifié : 39 euros."


def offer(name, price):
    return {"title": f"Lampe {name}", "url": f"https://shop.example/{name}", "price": price}


BRASS, OAK, GLASS, STEEL = (
    offer("laiton", 39),
    offer("chene", 24),
    offer("verre", 58),
    offer("acier", 31),
)
WORTH_ASKING = {BRASS["title"]: "yes", OAK["title"]: "yes", GLASS["title"]: "no"}
WORTH_ASKING[STEEL["title"]] = "yes"


def definition():
    fields = {"title": {"type": "string"}, "url": {"type": "string"}, "price": {"type": "number"}}
    offers = {
        "type": "array",
        "items": {"type": "object", "properties": fields, "required": list(fields)},
    }
    task = {
        "assignee": "persona:shopper",
        "start": "auto",
        "send_result": "telegram",
        "title": "item.title",
        "category": "offers",
        "data": {"url": "item.url", "price": "item.price"},
    }
    ask = {
        "context": "item",
        "options": ["oui", "non"],
        "on_answer": {"oui": [{"id": "study", "task": {"create": task}}], "non": []},
        "on_refused": [],
    }
    judge = {
        "question": "Is this offer worth a closer look for the owner?",
        "arguments": {name: f"item.{name}" for name in fields},
        "answers": {"yes": [{"id": "consent", "ask": ask}], "no": [], "unsure": []},
    }
    seen = {"set": "offers", "key": "item.url"}
    each = [
        {"id": "known", "seen": {**seen, "mode": "check"}},
        {
            "id": "fresh",
            "if": "not known.seen",
            "then": [{"id": "judge", "decide": judge, "model": "fake/decision"}],
            "else": [],
        },
        {"id": "remember", "seen": {**seen, "mode": "add"}},
    ]
    program = (
        "{'offers': [{'title': o['title'].strip(), 'url': o['url'], 'price': o['price']}"
        " for o in source['found']]}"
    )
    search = {
        "server": "shop",
        "name": "search_offers",
        "arguments": {"query": f"'{QUERY}'"},
        "result": {"results": offers},
    }
    shape = {
        "program": program,
        "arguments": {"found": "search.results"},
        "result": {"offers": offers},
    }
    return {
        "lang": 1,
        "kind": "workflow",
        "id": WORKFLOW,
        "persona": "budget",
        "mode": "queued",
        "sensitivity": "private",
        "inputs": [],
        # A cron fires once a minute at most: each morning is one minute here.
        "subscribe": [
            {"event": "clock.cron@1", "expression": "* * * * *", "timezone": "Europe/Paris"}
        ],
        "limits": {"allowance_s": 600},
        "outputs": {},
        "steps": [
            {"id": "search", "tool": search},
            {"id": "shape", "transform": shape},
            {"id": "each", "loop": {"over": "shape.offers", "max": 10, "as": "item", "do": each}},
        ],
    }


def run(report, world):
    on_sale = [BRASS, OAK, GLASS]
    shop = world.fake(
        Mcp(
            "search_offers",
            ["query"],
            # Padded titles, so that only the workflow's own program gives the clean ones.
            lambda _: {"results": [{**o, "title": f"  {o['title']}  "} for o in on_sale]},
        )
    )
    orders = world.fake(Mcp("place_order", ["item"], lambda _: {"ordered": True}))
    model = world.fake(Model(decide=lambda state: WORTH_ASKING[state["title"]]))
    bot = world.fake(Bot())
    servers = {"shop": shop, "orders": orders}
    env = write_config(world.folder / "home", model, mcp=servers, telegram=bot)
    assistant = Assistant(world, "home", env).start().pair()

    def all_tasks():
        return assistant.items("tasks?limit=200")

    def tasks():
        return {t["title"]: t for t in all_tasks()}

    def runs(state):
        return assistant.items(f"runs?workflow={WORKFLOW}&state={state}&limit=100")

    # What the owner sets up once: he adds Budget and Shopper; Budget may search; Shopper may order, once the owner agrees to
    # each order, and takes its tasks by itself.
    assistant.add_personas("budget", "shopper")
    assistant.grant("budget", mcp=("shop", "search_offers"))
    assistant.grant("shopper", mcp=("orders", "place_order"), auto_tasks=True)
    assistant.stop()
    assistant.start()
    assistant.wait_for_tool("budget", "shop")
    assistant.wait_for_tool("shopper", "orders")

    # A workflow's tool runs unattended, so it needs the rule an « always » answer saves.
    model.replies["Cherche une fois."] = Call(TOOL, {"query": QUERY})
    # Read later for what it teaches: one lesson quotes the owner, the other what the shop answered.
    taught = {"kind": "preference", "for": "everyone", "replaces": None}
    model.lessons["Cherche une fois."] = [
        {**taught, "text": "Aime le laiton.", "quote": "J'aime le laiton"},
        {**taught, "text": "Veut une lampe en chêne.", "quote": OAK["title"]},
    ]
    asked, results = assistant.say("budget", SEARCH_ONCE, decision="allow_always")
    report.require(
        "a persona asks before it calls a new tool, and calls it once allowed",
        asked == [TOOL] and results[TOOL]["status"] == "ok" and len(shop.calls) == 1,
        f"asked {asked}, results {results}, calls {shop.calls}",
    )

    card = assistant.propose(model, definition())
    report.check(
        "the proposal waits on a card that names the tool, and nothing runs before the answer",
        card["change"]["rights_delta"]["added"] == ["mcp:shop/search_offers"]
        and not assistant.items(f"runs?workflow={WORKFLOW}")
        and len(shop.calls) == 1,
        f"card {card}, calls {shop.calls}",
    )
    assistant.approve(card)

    # First morning.
    question = report.wait(
        "first morning: the schedule starts the workflow and a question reaches Telegram",
        lambda: bot.questions(BRASS["title"]),
        seconds=90,
    )[0]
    report.equal("the question offers its buttons", labels(question), ["oui", "non", "Refuser"])
    report.check(
        "the question shows the offer read by the tool",
        BRASS["url"] in question["text"] and question["chat_id"] == bot.OWNER,
        question,
    )
    model.replies["Lampe laiton"] = ANSWER

    # The stranger picks the other answer, alone, so that an answer taken from him would show.
    stranger = bot.tap(question, "non", by=666)
    report.wait("Bosco has read a stranger's tap", lambda: bot.handled(stranger))
    waiting = assistant.items("cards?state=pending")
    report.check("a stranger's tap leaves the question waiting", len(waiting) == 1, waiting)
    yes = bot.tap(question, "oui")
    taken = report.wait("the owner's button is acknowledged", lambda: bot.answered(yes))
    report.check("… as the answer, not as a late one", not taken[0].get("text"), taken)
    report.wait(
        "its keyboard is removed", lambda: question["message_id"] in bot.cleared_keyboards
    )
    report.check("the stranger gets no reply", not bot.answered(stranger), bot.callback_answers)
    report.wait(
        "the answered run goes on within 10 s",
        lambda: tasks().get(BRASS["title"]),
        seconds=10,
    )
    done = report.wait(
        "« oui » creates a task that Shopper does by itself",
        lambda: tasks().get(BRASS["title"], {}),
        lambda task: task.get("state") == "done",
        seconds=90,
    )
    result = f"shopper — {BRASS['title']}\n\n{ANSWER}\n\n{LINK}{done['id'].replace(':', '%3A')}"
    report.wait("its answer reaches Telegram", bot.notices)
    report.equal("the answer is the persona's, with a link to the task", bot.notices(), [result])

    question = report.wait(
        "the second offer is asked about in turn",
        lambda: bot.questions(OAK["title"]),
        seconds=90,
    )[0]
    report.wait("« non » is acknowledged", lambda n=bot.tap(question, "non"): bot.answered(n))
    report.wait("the first run ends well", lambda: runs("succeeded"), seconds=90)
    report.equal("« non » creates no task", [t["title"] for t in all_tasks()], [BRASS["title"]])
    report.equal(
        "the model judged each offer once, on the fields the program cleaned",
        model.decisions,
        [(BRASS, "yes"), (OAK, "yes"), (GLASS, "no")],
    )
    report.equal("an offer judged « no » is not asked about", bot.questions(GLASS["title"]), [])

    late = bot.tap(question, "oui")
    refused = report.wait("a second tap on an answered question", lambda: bot.answered(late))
    report.check("… is told it came too late", "déjà reçu" in refused[0].get("text", ""), refused)

    # The night: a restart, and one more offer on sale.
    report.equal("Bosco stops cleanly on SIGTERM", assistant.stop(), 0)
    on_sale.append(STEEL)
    assistant.start()
    report.equal("the browser is still signed in", assistant.get("session")["via"], "cookie")

    # Second morning. This time Shopper wants to order, which only the owner may allow.
    model.replies["Lampe acier"] = Call(ORDER, {"item": STEEL["url"]})
    question = report.wait(
        "second morning: the new offer is asked about",
        lambda: bot.questions(STEEL["title"]),
        seconds=90,
    )[0]
    bot.tap(question, "oui")
    blocked = report.wait(
        "Shopper's task stops at the tool it may not call alone",
        lambda: tasks().get(STEEL["title"], {}),
        lambda task: task.get("state") == "blocked",
        seconds=90,
    )
    reason = assistant.get(f"tasks/{blocked['id']}")["block_reason"]
    report.check("the task says which tool", ORDER in reason, reason)
    report.equal("nothing was ordered", orders.calls, [])
    link = LINK + blocked["id"].replace(":", "%3A")
    notice = f"shopper finished: {STEEL['title']} (blocked); {link}"
    report.wait("the owner is told of it", lambda: bot.notices()[1:])
    report.equal("the notice names the task and links to it", bot.notices()[1:], [notice])

    # One more occurrence over the same offers.
    ended, searched = len(runs("succeeded")), len(shop.calls)
    report.wait(
        "a later occurrence searches again and ends",
        # The second morning's own run ends too: two more, so that one of them came after it.
        lambda: len(shop.calls) > searched and len(runs("succeeded")) >= ended + 2,
        seconds=150,
    )
    titles = [BRASS["title"], OAK["title"], STEEL["title"]]
    report.equal(
        "over both mornings each offer was asked about once",
        [[t for t in titles if t in q["text"]] for q in bot.questions()],
        [[t] for t in titles],
    )
    report.equal("nothing was sent twice", bot.notices(), [result, notice])
    report.equal("no offer was judged twice", len(model.decisions), 4)
    report.equal(
        "two tasks exist, one for each accepted offer",
        sorted(t["title"] for t in all_tasks()),
        sorted([BRASS["title"], STEEL["title"]]),
    )
    report.equal("still nothing was ordered", orders.calls, [])
    report.equal("no run failed", runs("failed") + runs("stopped") + runs("timed_out"), [])
    # The workflow's runs, and the two tasks Shopper did by itself, are nobody's words to learn from.
    report.wait(
        "Bosco reads the owner's conversations once they are over",
        lambda: len(model.readings) >= 2,
        seconds=90,
    )
    typed = [[m["text"] for m in r["messages"] if m["who"] == "owner"] for r in model.readings]
    report.equal(
        "each conversation in which he typed is read once, and nothing else is",
        sorted(typed),
        sorted([[SEARCH_ONCE], [f"Propose le workflow {WORKFLOW}."]]),
    )
    given = str([r["messages"] for r in model.readings])
    outside = [*titles, GLASS["title"], "shop.example", ANSWER.split("\n")[0]]
    report.equal(
        "no tool's result, run or task was given to that reading",
        [text for text in outside if text in given],
        [],
    )
    known = report.wait("what he said is kept", lambda: assistant.get("memory")["lessons"])
    report.equal(
        "only the lesson in his own words is, with them",
        [(lesson["text"], lesson["quote"], lesson["source"]) for lesson in known],
        [("Aime le laiton.", "J'aime le laiton", "learned")],
    )
    report.equal("the fakes got only expected requests", world.unexpected(), [])
