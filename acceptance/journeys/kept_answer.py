"""An answer the model draws, seen in a real browser, kept, then read again without the model."""

from harness.browser import drive
from harness.fakes import Call, Model
from harness.world import Assistant, write_config

ASKED = "montre-moi mes tâches en image"
DRAWING = {
    "title": "Mes tâches",
    "summary": "Une seule, rien ne presse.",
    "blocks": [
        {
            "type": "list",
            "label": "À faire",
            "from": {
                "read": "tasks_read",
                "rows": "result.items",
                "title": "title",
                "value": "category",
            },
        }
    ],
}


def run(report, world):
    model = world.fake(Model())
    assistant = Assistant(world, "home")
    assistant.env.update(write_config(assistant.home, model))
    assistant.start()
    assistant.pair()
    assistant.request("POST", "tasks", {"title": "Acheter du pain", "category": "maison"})
    drawn = Call("display", DRAWING, then="Une seule tâche.")
    model.replies[ASKED] = Call("tasks_read", {"state": "todo"}, then=drawn)
    # Read again with nobody there, the board needs a rule of the owner, as any other read.
    asked, results = assistant.say("coordinator", ASKED, decision="allow_always")
    report.equal("reading the board is asked once", asked, ["tasks_read"])
    report.equal("drawing asks the owner nothing", "display" in asked, False)
    answer = results["display"].get("metadata", {}).get("display") or {}
    report.equal("its values are the ones Bosco read", answer.get("reads"), ["tasks_read"])

    session = assistant.get("personas/coordinator/conversations")["sessions"][0]["id"]
    prompts = len(model.prompts)
    # Made after the answer was drawn: only a new reading can show it.
    assistant.request("POST", "tasks", {"title": "Rendre les livres", "category": "maison"})
    drive(
        report,
        world,
        "keptAnswer",
        "a drawn answer is seen, kept and read again in a browser at 360 and 1280 px",
        link=assistant.pairing_link(),
        url=assistant.url,
        conversation=session,
    )
    report.equal("no model was called to read it again", len(model.prompts), prompts)
    report.equal("the model was asked nothing unexpected", model.errors, [])
