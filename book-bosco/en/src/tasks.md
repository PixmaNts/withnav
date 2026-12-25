# Follow tasks

Tasks are in **« Travail »** (work). Yours also appear in **« Aujourd’hui »** (today).

## Add a task

1. In **« Travail »**, click **« Ajouter une tâche »** (add a task).
2. Fill in **« Titre »** (title) and **« Catégorie »** (category).
3. In **« Pour »** (for), choose yourself or a persona.
4. If needed, add a due date, or tasks to finish before this one in **« Attend (facultatif) »** (waits for, optional).
5. Click **« Ajouter »** (add).

You can also ask the Coordinator to create it.

**Giving a task to a persona does not start it.** You must launch it, or turn on automatic tasks.

## Put a persona to work

1. Open the task.
2. Click **« Lancer »** (launch), then confirm.

The persona works alone, in its own conversation. Its answer appears on the task. During this time, it cannot ask you a question. It reads the web or runs a command only if you gave it these rights ([what is judged](personas.md)). If it cannot go on without you, the task becomes **« Bloquée »** (blocked).

**« Arrêter »** (stop) interrupts the work, without undoing what is done. **« Relancer »** (launch again) retries a failed task.

A task given to an [outside agent](outside-agents.md#give-work-and-follow-it) is followed here, but is never relaunched.

## Let a persona take its tasks

1. Open **« Personas »** (personas) and choose the persona.
2. In **« Tâches automatiques »** (automatic tasks), turn on **« Tâches automatiques activées »** (automatic tasks enabled).
3. Click **« Enregistrer »** (save).

It then takes the tasks that you or the Coordinator give it. Each one is a call to the model, which may be billed.

At the start, Bosco limits itself to one task at a time per persona, four in total, and six per hour per persona. Change these limits in **« Administration »** (administration), **« Réglages »** (settings), **« Tâches automatiques »**.

A task created by a workflow starts on its own only if the workflow asked for it on its card.

## The states

| State | Meaning | What to do |
|---|---|---|
| **« À faire »** (to do) | Waits for the one it is given to | **« Terminer »** (finish), or **« Lancer »** for a persona |
| **« En cours »** (in progress) | A persona is working | nothing |
| **« En attente »** (waiting) | Set aside by you, or waiting for an event | nothing, or **« Remettre à faire »** (put back to do) |
| **« Bloquée »** | An agreement or a piece of information is missing | read the reason on the task |
| **« Échouée »** (failed) | Did not succeed | **« Relancer »** or **« Rouvrir »** (reopen) |
| **« Terminée »** (finished), **« Annulée »** (cancelled) | Over | **« Rouvrir »** if needed |

**« Mettre en attente »** (put on hold) asks for a reason: only you decide when to resume.

## Change the view

**« Tableau »** (board) shows columns. **« Déplacer… »** (move) changes the state of a card. **« Liste »** (list) adds filters by state, person and type.

Next: [set a reminder or a mission](reminders-missions.md).
