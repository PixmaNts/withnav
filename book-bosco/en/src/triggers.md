# Choose what starts a workflow

Tell the Coordinator when the workflow must start. Here is what it can do.

| Start | Example request | To prepare |
|---|---|---|
| A repeated schedule | every Monday at 9:00 | nothing |
| A precise date | on January 12 at 8:00 | nothing |
| A finished task | when I finish the task Sign the lease | the task must exist |
| A public feed | when this feed publishes a new item | a source to approve |
| A note from you | when I send you a note for this workflow | a permission to tick |
| A program on the machine | when my backup script finishes | a webhook source |

## A repeated schedule

The shortest interval is one minute. Say what to do with the starts missed while Bosco was stopped:

- one single catch-up on return, the default;
- all of them, up to 24;
- none.

## A precise date

The date must be at most 366 days away. The card must be approved before the planned time. If Bosco is stopped at that moment, the workflow starts once when it is back.

## A finished task

The workflow starts only once, when you finish that task. If you change the task in the meantime, the start is lost: ask for a new version.

## A public feed

An **HTTP source** reads a public web address at regular intervals. Each new item starts the workflow.

1. Give the Coordinator the address and the frequency.
2. Approve the **« nouvelle source »** (new source) card. **« Ce qu’elle peut faire »** (what it can do) shows the exact address.
3. Ask for the workflow that reacts to this source, then approve its card.

The address must start with `https://`, answer in JSON and require no key. An address on your own network is refused. The first read also handles the item already published.

**« Sources HTTP »** (HTTP sources), in **« Workflows »** (workflows), says whether the last read succeeded. After three failures in a row, **« Aujourd’hui »** (today) shows the source under **« En panne »** (down) and Telegram tells you once, with the reason. **« Arrêter »** (stop) ends the source.

## A note from you

This start needs a permission that the Coordinator does not have at first:

1. Open **« Personas »** (personas), then **« Coordinateur »** (Coordinator).
2. In **« Droits (outils) »** (permissions, tools), find **« Notes vers un workflow »** (notes to a workflow) and tick `workflow_run_note`.
3. Click **« Enregistrer »** (save).

The permission applies from your next message, in a conversation already started too.

Then write your note and say which workflow to send it to.

## A program on the machine

A **webhook source** lets a program on the same machine wake a workflow. It passes no data, only the signal. There is only one at a time.

1. Open **« Administration »** (administration), **« Réglages »** (settings), then **« Source webhook »** (webhook source).
2. In **« Identifiant du nouveau workflow »** (identifier of the new workflow), write a name that does not exist yet.
3. Click **« Créer la source »** (create the source).
4. Copy the token. It will not be shown again.
5. Send the Coordinator the sentence the page gives you, adding what the workflow must do.
6. Approve the card.

**« Comment l’appeler »** (how to call it) gives the command to put in your program. Give a different `id` for each call: an `id` already received starts nothing.

This start works only if Bosco listens on `127.0.0.1`, without `--public-origin`.

Next: [answer, fix, stop a workflow](control-workflows.md).
