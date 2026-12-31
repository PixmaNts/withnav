# Tasks, scheduled tasks and reminders

Three ways to have work done, all in **« Travail »** (work).

| You want to | Create | Does a model work? |
|---|---|---|
| Follow something to do: « trim the hedge » | A **task** | Only if a persona takes it |
| Have a persona work at a set time: « every Monday, compare the price of the shopping » | A **scheduled task** | Yes, at each run |
| Be told: « pay the electricity bill » | A **reminder** | No |

You can also ask Bosco for it in a conversation.

## Add a task

1. In « Travail », click **« Ajouter une tâche »** (add a task).
2. Fill in **« Titre »** (title) and **« Catégorie »** (category).
3. In **« Pour »** (for), choose yourself or a persona.
4. If needed, add a due date, or the tasks to finish before in **« Attend (facultatif) »** (waits for, optional).
5. Click **« Ajouter »** (add).

Your tasks also appear in « Aujourd’hui », with **« Terminer »** (finish).

**Giving a task to a persona does not start it.** Open it, click **« Lancer »** (launch) and confirm. It works alone, in its own conversation, and its answer shows on the task. **« Arrêter »** (stop) interrupts the work, without undoing what is done. **« Relancer »** (launch again) retries a failed task, or one stopped after it may have sent or changed something outside: that one cannot be reopened, so that nothing starts again without you.

## Let a persona take its tasks

1. Open « Personas » and choose the persona.
2. Turn on **« Tâches automatiques activées »** (automatic tasks enabled), then save.

Each task is a call to the model, which may be billed. At the start: one task at a time per persona, four in total, six per hour per persona. A task stopped or failed after it may have sent or changed something outside never starts by itself, even taken back by you and given to the persona again: launch it yourself. These limits are changed in « Administration », « Réglages », « Tâches automatiques ».

## Read the states

| State | Meaning | What to do |
|---|---|---|
| **« À faire »** (to do) | Waits for the one it is given to | « Terminer », or « Lancer » |
| **« En cours »** (in progress) | A persona is working | Nothing |
| **« En attente »** (waiting) | Set aside by you, or waiting for an event | Nothing |
| **« Bloquée »** (blocked) | An agreement or a piece of information is missing | Read **« Bloquée parce que »** (blocked because) |
| **« Échouée »** (failed) | Did not succeed | « Relancer » |
| **« Terminée »** (finished), **« Annulée »** (cancelled) | Over | Reopen it if needed; « Relancer » if « Arrêter » cut it after a possible send |

**« Tableau »** (board) shows columns, and **« Déplacer… »** (move) changes the state. **« Liste »** (list) adds filters.

## Schedule a task

1. Under **« Tâches programmées »** (scheduled tasks), click **« Nouvelle tâche programmée »** (new scheduled task).
2. Choose the persona.
3. Write the **« But »** (goal), as in a conversation.
4. In **« Quand »** (when), choose **« Une fois, dans… »** (once, in…), **« Toutes les… »** (every…) or **« Une fois, le… »** (once, on…).
5. Click **« Programmer la tâche »** (schedule the task).

Each run is a task, with its answer: **« voir la tâche »** (see the task) opens it.

- **A scheduled task acts like the other tasks without you**, with the persona's rights, `bash` and `fetch` included ([without you](personas.md)). No question: what would need your agreement is refused. Everything not [recognised as risky](answering.md#what-you-are-asked) goes through, web addresses and tools declared read-only included: a trapped message can suggest some.
- **« Arrêter les prochains »** (stop the next ones) ends a repeated task. **« Annuler »** (cancel) removes a single one.
- A kept answer **« Redemandée »** (asked again) appears in the same list.
- It only starts if Bosco runs. If it missed several runs, it starts only once when Bosco is back.

For precise steps, the same every time, prefer a [workflow](workflows.md).

## Set a reminder

1. Under **« Rappels »** (reminders), click **« Nouveau rappel »** (new reminder).
2. Write the text, for example `Take out the bins`.
3. Choose « Quand », then click **« Poser le rappel »** (set the reminder).

At the set time, it shows in « Aujourd’hui ». Click **« Lu »** (read) to remove it.

**A reminder goes nowhere else**: neither Telegram, nor a browser notification. To be told on your phone, ask Bosco for a workflow at the same time, which [sends you the result of a task](telegram.md#what-bosco-sends-you).

Next: [workflows and triggers](workflows.md).
