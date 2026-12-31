#!/usr/bin/env python3
"""Takes the website's pictures of Bosco again, from the built program and invented data.

    python3 site/screenshots/take.py <path to bosco>

See README.md. No network and no real model: the fakes of `acceptance/` answer on loopback.
"""

import json
import sys
import tempfile
import traceback
from datetime import datetime, timedelta, timezone
from pathlib import Path

SITE = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(SITE.parent / "acceptance"))

from harness.browser import drive  # noqa: E402
from harness.fakes import Call, Model  # noqa: E402
from harness.report import Report, Stop  # noqa: E402
from harness.world import Bosco, World, write_config  # noqa: E402

OUT = SITE / "assets" / "img"


def workflow(name, subscribe, steps):
    return {
        "lang": 1,
        "kind": "workflow",
        "id": name,
        "persona": "budget",
        "mode": "queued",
        "sensitivity": "private",
        "inputs": [],
        "subscribe": [subscribe],
        "limits": {"allowance_s": 60},
        "outputs": {},
        "steps": steps,
    }


def create(title, category, step="note", **fields):
    task = {"assignee": "owner", "title": f"'{title}'", "category": category, "data": {}, **fields}
    return {"id": step, "task": {"create": task}}


# Weekly, so that no occurrence falls while the pictures are taken: each run is started by hand.
WEEKLY = {"event": "clock.cron@1", "expression": "0 3 * * 1", "timezone": "Europe/Paris"}


def run(report, world):
    model = world.fake(Model())
    # The owner asked for each proposal, so no permission card stands before the workflow's card.
    model.permission = "requested"
    env = write_config(world.folder / "home", model)
    bosco = Bosco(world, "home", env).start().pair()
    bosco.grant("shopper", auto_tasks=True)

    def add(title, category, days, description="", assignee="owner"):
        due = datetime.now(timezone.utc) + timedelta(days=days, hours=1)
        body = {
            "title": title,
            "category": category,
            "description": description,
            "assignee": assignee,
            "due_at": due.strftime("%Y-%m-%dT%H:%M:%SZ"),
        }
        bosco.request("POST", "tasks", body)
        return next(t for t in bosco.items("tasks?limit=200") if t["title"] == title)

    def propose(sentence, definition, then="C’est prêt : il reste à activer la carte."):
        model.replies[sentence] = Call(
            "workflow_propose", {"definition": json.dumps(definition)}, then
        )
        _, results = bosco.say("coordinator", sentence)
        cards = bosco.items("cards?state=pending")
        card = next(
            (c for c in cards if (c.get("change") or {}).get("target_id") == definition["id"]), None
        )
        report.require(f"{definition['id']} is proposed", card, results)
        return card

    def finish(task):
        match = {"If-Match": f'"{task["revision"]}"'}
        bosco.open("POST", f"tasks/{task['id']}/done", headers=match).close()

    plumber = add(
        "Payer la facture du plombier",
        "factures",
        0,
        "Entretien de la chaudière : 142,00 €.",
    )
    backup = add("Copier la sauvegarde sur le disque externe", "informatique", 0)
    add("Rempoter le basilic", "maison", 2, "Le pot est devenu trop petit.")
    model.replies["Comparer deux devis"] = "Le second devis couvre aussi le vol, pour 4 € de plus."
    add("Comparer deux devis d’assurance habitation", "maison", 5, assignee="persona:shopper")

    receipt = workflow(
        "ranger-le-justificatif",
        WEEKLY,
        [
            create("Classer le justificatif du plombier", "factures"),
            create(
                "Remboursement de l’assurance",
                "factures",
                step="attente",
                waiting_for={"de": "'l’assurance'"},
            ),
        ],
    )
    check = {
        "context": "'La copie de la sauvegarde est deux fois plus petite que la précédente.'",
        "options": ["La garder", "Recommencer"],
        "on_answer": {"La garder": [], "Recommencer": []},
        "on_refused": [],
    }
    verify = workflow("verifier-la-sauvegarde", WEEKLY, [{"id": "verification", "ask": check}])
    add("Préparer le budget de janvier", "factures", 6, assignee="persona:budget")

    for definition, sentence in [
        (receipt, "Chaque lundi, rappelle-moi de classer le justificatif du plombier."),
        (verify, "Chaque lundi, vérifie avec moi la taille de la sauvegarde."),
    ]:
        bosco.approve(propose(sentence, definition))
    finish(plumber)
    finish(backup)
    for definition in (receipt, verify):
        bosco.request("POST", f"workflows/{definition['id']}/run")
    report.wait(
        "both workflows ran, and the second one asks",
        lambda: bosco.items("cards?state=pending"),
        seconds=60,
    )
    report.wait(
        "Shopper finished its task",
        lambda: bosco.items("tasks?limit=200"),
        lambda tasks: any(t["assignee"] != "owner" and t["state"] == "done" for t in tasks),
        seconds=60,
    )

    def take(names, **inputs):
        drive(
            report,
            world,
            "pictures",
            "the pictures are taken",
            link=bosco.pairing_link(),
            url=bosco.url,
            out=str(OUT),
            names=names,
            **inputs,
        )

    OUT.mkdir(parents=True, exist_ok=True)
    take(["today", "tools"])

    # Last, so that « Aujourd'hui » holds one question and not also this card.
    sentence = "Chaque jour à 8 h, crée-moi une tâche : arroser les plantes."
    plants = workflow(
        "arroser-plantes",
        {"event": "clock.cron@1", "expression": "0 8 * * *", "timezone": "Europe/Paris"},
        [create("Arroser les plantes", "maison")],
    )
    propose(sentence, plants, "Voici la carte. Rien ne démarre tant que vous ne l’activez pas.")
    conversations = bosco.get("personas/coordinator/conversations")
    take(["card"], conversation=conversations["sessions"][0]["id"])

    report.equal("the fakes got only expected requests", world.unexpected(), [])


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    binary = Path(sys.argv[1]).resolve()
    report = Report("pictures")
    with tempfile.TemporaryDirectory(prefix="bosco-pictures-") as folder:
        world = World(binary, Path(folder))
        try:
            run(report, world)
        except Stop:
            pass
        except Exception:  # noqa: BLE001 - said, and the run fails
            report.check("the pictures are taken", False, traceback.format_exc())
        finally:
            world.close()
    return 1 if report.counts["FAIL"] or report.counts["SKIP"] else 0


if __name__ == "__main__":
    sys.exit(main())
