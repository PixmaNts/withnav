# Set a reminder or a mission

Both are at the bottom of **« Travail »** (work), under **« Rappels et missions »** (reminders and missions).

- A **reminder** warns you. It does nothing else and calls no model.
- A **mission** makes a persona work at the set time. Each run is a call to the model, which may be billed.

## Set a reminder

1. Click **« Nouveau rappel »** (new reminder).
2. Write the text in **« Rappel »** (reminder).
3. In **« Quand »** (when), choose once or at regular intervals.
4. Click **« Poser le rappel »** (set the reminder).

At the set time, it appears in **« Aujourd’hui »** (today). Click **« Lu »** (read) to remove it.

**A reminder is sent nowhere**: no browser notification, no Telegram. You see it when the page is open.

## Schedule a mission

1. Click **« Nouvelle mission »** (new mission).
2. Choose the persona.
3. Write the goal, as you would say it in a conversation.
4. In **« Quand »**, choose once or at regular intervals.
5. Click **« Programmer la mission »** (schedule the mission).

On each run, a task keeps the answer. **« voir la tâche »** (see the task) opens it. During a mission, the persona cannot ask you a question, run a command or open a page with `fetch`. What would need your agreement is refused to it; it tries another way, and the task is blocked if it cannot finish.

**« Arrêter les prochains »** (stop the next ones) ends a repeated mission. **« Annuler »** (cancel) removes a single mission.

An answer you kept as **« Redemandée »** (asked again) is in this list too: stopping it here ends the question, and the answer stays.

## Mission or workflow?

Take a mission for a simple, open request, where each answer may differ. Take a [workflow](first-workflow.md) for a fixed time every day, or for precise steps: it does the same thing each time, and only pays for the model if a step uses it.

Next: [use Telegram](telegram.md).
