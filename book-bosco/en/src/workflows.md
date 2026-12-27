# Workflows and triggers

A **workflow** is a series of steps written in advance, accepted by you and replayed as it is. Each pass is a **run**. A **trigger** is what starts it.

To create one, tell Bosco what to do and when, then [accept the proposal](first-workflow.md).

## Choose the trigger

| Trigger | Example request | To prepare |
|---|---|---|
| A repeated schedule | « every Monday at 9:00 » | nothing |
| A date | « on January 12 at 8:00 » | nothing |
| A finished task | « when I finish the task Pay the tax » | the task must exist |
| A source | « when this weather feed publishes an alert » | a source to accept |
| A note from you | « when I send you a note for this workflow » | a right to tick |
| A program on the machine | « when my backup script finishes » | a webhook source |

### A repeated schedule

At most one run per minute. Say what to do with the starts missed while Bosco was stopped:

- one single catch-up on return, the default;
- all of them, up to 24;
- none.

### A date

Within 366 days, and the proposal must be accepted before the planned time. If Bosco is stopped at that moment, the workflow starts once when it is back.

### A finished task

A single run, when you finish that task. If you change the task in the meantime, ask for a new version.

### A source

A **source** is a public web address, read again at regular intervals; an address of your local network is refused. Each new item starts the workflow.

1. Give Bosco the address and the frequency.
2. Accept the source: **« Ce qu’elle peut faire »** (what it can do) shows the exact address.
3. Ask for the workflow that reacts to this source, then accept it.

The address starts with `https://`, answers in JSON and asks for no key. **« Sources HTTP »** (HTTP sources), in « Workflows », says whether the last read succeeded and stops the source.

### A note from you

Bosco does not have that right at the start. In « Personas », open Bosco, then in **« Droits (outils) »** (rights, tools), **« Notes vers un workflow »** (notes to a workflow), tick `workflow_run_note` and save. Then write your note and say which workflow to send it to.

### A program on the machine

A **webhook source** lets a program of the same machine give the signal, with no data. There is only one at a time.

1. Open « Administration », « Réglages », **« Source webhook »** (webhook source).
2. In **« Identifiant du nouveau workflow »** (identifier of the new workflow), write a name that does not exist yet, then **« Créer la source »** (create the source).
3. Copy the token. It will not be shown again.
4. Ask Bosco for the workflow under that name, and accept it.

**« Comment l’appeler »** (how to call it) gives the command to put in your program. An `id` already received starts nothing.

This trigger works only if Bosco listens on `127.0.0.1`, with no public address.

## What accepting a workflow allows it

The proposal says it before your click.

- **Read the public sites written in the workflow**, such as the weather page of your town. Another site, a site computed from a datum or an address of your network asks for a rule.
- **Write to you on Telegram**, only if it announces it. Otherwise its questions wait in « Aujourd’hui ».
- **Call a tool** of an MCP server: that also needs a rule. Allow that tool first, for the same persona, with « Toujours autoriser » in a conversation. Without a rule, the step fails and says why.
- **Have a persona work**, with the tools listed.

A workflow stops for a question only where it planned to. See [answer a workflow](answering.md#answer-a-workflow).

## Steer it

Everything is on its page, in « Workflows ».

| You want to | Command |
|---|---|
| Start it right away | **« Lancer maintenant »** (run now), for a scheduled workflow. The next start does not change |
| Suspend it | **« Mettre en pause »** (pause), then **« Reprendre »** (resume) |
| Stop using it | **« Retirer ce workflow… »** (retire this workflow…), then **« Remettre en service… »** (put back in service…) |
| Stop a run | « Exécutions », open the line, **« Annuler cette exécution… »** (cancel this run…) |
| Find a version again | « Versions », **« Revenir à cette version »** (go back to this version), then accept the proposal |
| Change it | « Modifier avec Bosco » |

- A pause does not stop what has begun. The page says which missed starts will go at the resume.
- Retiring catches nothing up on return.
- Cancelling does not undo what a tool has already done.
- A workflow is not deleted: you retire it.
- The old version stays in service until you have accepted the new one.

## Understand a failure

Open « Exécutions », then the « Échouée » line: the last step of the **« Chemin »** (path) gives the reason. There is no new try: the workflow starts again at its next start.

**A service that is down** (address not found, answer too slow, MCP server not connected) stops the run without counting against the workflow. **« En panne »** (down), in « Aujourd’hui », points to it.

**After three failures in a row**, the workflow becomes **« Invalide »** (invalid) and no longer starts:

1. Correct the cause: a page moved, a key expired.
2. Click « Modifier avec Bosco » and ask for a corrected version.
3. Accept it. The count starts again from zero.

## Limit and keep

- Ask Bosco: `limit this workflow to 5 runs per day`. After that, starts are ignored until midnight.
- The detail of a run is erased 30 days after its end; the line stays. « Administration », « Réglages », **« Conservation »** (retention).

Next: [apps](apps.md).
