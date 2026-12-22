# Answer, fix, stop a workflow

## Answer a question

A workflow can stop to ask you for a choice. The **« Étape à confirmer »** (step to confirm) card appears in **« Aujourd’hui »** (today) and, if you set it up, on Telegram.

1. Read the data shown.
2. Click the answer you want, or **« Refuser »** (refuse).

The run resumes at once. Without an answer within the hour, the question counts as refused and the workflow follows the path planned for a refusal. At night, the hour is counted from the end of quiet hours, except for a question the workflow marked as urgent.

## Choose the right command

All of them are on the workflow’s page, in **« Workflows »** (workflows).

| You want to | Command |
|---|---|
| Suspend it for a while | **« Mettre en pause… »** (pause), then **« Reprendre… »** (resume) |
| Stop using it, without losing its history | **« Retirer ce workflow… »** (retire this workflow), then **« Remettre en service… »** (put back in service) |
| Stop a single run | **« Exécutions »** (runs), open the line, **« Annuler cette exécution… »** (cancel this run) |
| Get an old version back | **« Versions »** (versions), then **« Revenir à cette version »** (return to this version) |

- **Pause** does not stop what has started. On resume, missed starts follow the catch-up rule. The confirmation window lists what will start.
- **Retiring** catches up nothing on return.
- **Cancelling** does not undo what a tool has already done.
- **An old version** goes through a new card to approve.

A workflow cannot be deleted: retire it.

## Understand a failure

1. Open the **« Exécutions »** tab.
2. Open the **« Échouée »** (failed) line.
3. Read **« Chemin »** (path): the last step gives the reason.

A step that fails stops the run. There is no automatic retry: the workflow starts again at its next start.

## Repair a workflow stopped after three failures

After three failures in a row, the workflow goes to the **« Invalide »** (invalid) state and no longer starts. An incident appears in **« Travail »** (work).

1. Fix the cause: stopped service, expired key, removed permission.
2. Click **« Modifier avec le Coordinateur »** (change with the Coordinator) and ask for a fixed version.
3. Approve the card. The failure count starts again from zero.

Retiring it and putting it back in service is not enough.

## Limit the number of runs

Ask the Coordinator, for example: `limit this workflow to 5 runs per day`. The card shows the limit. Once it is reached, later starts are ignored until midnight. It does not apply to workflows started by an HTTP source.

## Erasing of details

The assistant erases the details of a run 30 days after it ends. The line stays in the list. To change this duration: **« Administration »** (administration), **« Réglages »** (settings), **« Conservation des exécutions »** (run retention).

Next: [follow tasks](tasks.md).
