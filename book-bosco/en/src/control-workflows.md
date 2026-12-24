# Answer, fix, stop a workflow

## Answer a question

A workflow can stop to ask you for a choice. The **« Étape à confirmer »** (step to confirm) card appears in **« Aujourd’hui »** (today) and, if you set it up, on Telegram.

1. Read the data shown, under **« Données de l’exécution »** (data from the run). It comes from the workflow, sometimes from a message you received: it is not Bosco speaking. **« Les données exactes »** (the exact data) shows it as it is.
2. Click the answer you want, or **« Refuser »** (refuse).

The run resumes at once. Without an answer within the hour, the question counts as refused and the workflow follows the path planned for a refusal. At night, the hour is counted from the end of quiet hours, except for a question the workflow marked as urgent.

Sometimes the workflow found several things (five cars, say) and has you take one. The card shows the list, with a « Choisir » button per item and « Aucun » apart; on Telegram the list is numbered and each number has its button. The rest of the workflow uses the item as you saw it. When nothing was found, you are not asked and the run says so. When the list does not fit in one Telegram message, choose in Bosco. In Bosco, an item’s link opens its page; on Telegram the address is written out. The list has no pictures yet.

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

## When an outside service is down

A service that does not answer stops the run, but the workflow is not at fault: it does not count towards the three failures, and the workflow tries again at its next start. This covers an address that is not found, a connection refused or cut, an answer that is too slow, the HTTP answers 429, 502, 503 and 504, and an MCP server that is not connected.

As long as the last run of a workflow stopped this way, **« En panne »** (down) shows it in **« Aujourd’hui »** (today), with the step and since when. [Telegram](telegram.md#receive-alerts) warns you at the first run, then when the workflow works again.

Any other answer, such as a page not found (404) or a refused access (401), is a failure.

## Repair a workflow stopped after three failures

After three failures in a row, the workflow goes to the **« Invalide »** (invalid) state and no longer starts. An incident appears in **« Travail »** (work).

1. Fix the cause: moved page, expired key, answer whose shape changed.
2. Click **« Modifier avec le Coordinateur »** (change with the Coordinator) and ask for a fixed version.
3. Approve the card. The failure count starts again from zero.

Retiring it and putting it back in service is not enough.

## Limit the number of runs

Ask the Coordinator, for example: `limit this workflow to 5 runs per day`. The card shows the limit. Once it is reached, later starts are ignored until midnight.

## Erasing of details

Bosco erases the details of a run 30 days after it ends. The line stays in the list. To change this duration: **« Administration »** (administration), **« Réglages »** (settings), **« Conservation des exécutions »** (run retention).

Next: [add a page of your own](extensions.md).
