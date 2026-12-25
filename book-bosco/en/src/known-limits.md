# Known limits

What may surprise you in version 0.16.0, and what to do instead.

## Workflows

**A card expires after one hour.** Without an answer, it counts as a refusal. For a card created during quiet hours, the hour is counted from their end, unless the workflow marked its question as urgent. A workflow set for a precise date must be approved before that date.\
→ Ask for a workflow when you are free to approve it. For a question asked by a workflow, have it plan a harmless next step in case of refusal.

**An unreachable service stops the run.** A workflow cannot go on after a step fails. [An outage](control-workflows.md#when-an-outside-service-is-down) does not put it out of service: it tries again at its next start.\
→ Split into several workflows what must not stop together. A workflow that calls another one counts a failure when that one meets an outage.

**A workflow cannot give a task a due date.**\
→ Have the date written in the task, then add the due date yourself with **« Modifier »** (edit). In a conversation, the Coordinator can create a task with a due date.

**A workflow step with a fixed address reads almost no web page.** Each address must be allowed by a written rule, and no screen or command of Bosco lets you write it.\
→ For a research, give the persona’s step `fetch`: once you approve the card, it reads any public page. For public JSON data, use an [HTTP source](triggers.md#a-public-feed).

**A workflow step that calls an MCP tool directly fails without a saved rule.** Nobody can answer a permission request during a run.\
→ Before you activate it, have the same persona use this tool in a conversation, and accept with the button that starts with `Always`.

**Only a scheduled workflow or one [started by a note](triggers.md#a-note-from-you) starts on request.** A scheduled one has « Lancer maintenant » (run now) on its page.\
→ For another one, give it a schedule or have it started by a note.

**A decision step needs a special model.** Without a model of type **« Décision »** (decision) in **« Rôles »** (roles), the proposal is refused.\
→ Ask the Coordinator for a simple condition, or a step given to the persona.

## Extensions

**An extension watches nothing as it changes.** It runs alone only at the hours of its rendez-vous, and no workflow or other persona can use it.\
→ To react to an event, ask for a workflow.

**An extension does not itself read a PDF or another file that is not text.**\
→ Grant the Coordinator a read-only MCP tool that reads it and ask for an extension that uses it, or give the CSV of the same statement.

## Personas

**Personas have few permissions at the start.** They do not read the web and do not read PDFs. The Coordinator cannot add a model, prepare a persona or set a reminder, even if some screens suggest it can.\
→ [Tick the permissions you need](personas.md#give-a-permission). For a PDF, attach its text.

**Bosco does not add up for you.** It copies the figures of a read; a total the model works out is marked **« Donné par le modèle, non vérifié par Bosco »** (given by the model, not checked by Bosco) and disappears from a recomputed answer.\
→ Ask for a tool or a workflow that already gives the totals.

**The time of an answer asked again cannot be changed.**\
→ Remove it, then keep the answer again from its conversation.

**A shell command or a fetch run with nobody there is judged by a model.** It can be wrong, and `bash` is not a sandbox. Without a « Décision » model, only what a rule allows runs.\
→ For a certain limit, write a refusal rule, or do not give the right.

**Bosco does not confine an outside agent.** nav, Claude Code or Codex keep their own rules and their own model.\
→ Read [the limits to know](outside-agents.md#limits-to-know) before you declare one.

## Reminders and Telegram

**A reminder only appears in the page.**\
→ To be warned on your phone, ask the Coordinator for a workflow at the same time. It gives an automatic task to a persona, which sends you its result on Telegram. Telegram alerts and the [automatic tasks](tasks.md#let-a-persona-take-its-tasks) of this persona must be on.

**On Telegram, the bot reads text and images only: no voice, video or other file.**\
→ Go through the page.

**The page and part of the bot’s messages are in French**: [the meaning of the messages is here](telegram.md#messages-in-french). Terminal commands are in English.

## Backups and access

**After a restore, the permissions you had removed since the backup are back.**\
→ Check **« Droits »** (permissions), as in [the procedure](backup-update.md#restore-on-the-same-machine).

**Backups are on the same disk as Bosco.**\
→ Copy them elsewhere, and the vault key separately.

**The `pair` command the program writes in its log forgets `--home`.** As it is, it answers `run serve first`.\
→ Use the one on [this page](devices.md#the-first-browser).

**The webhook source works only on `127.0.0.1`.** You cannot use it together with direct access from a phone.\
→ Replace the webhook with a repeated schedule, or reach the page through an SSH tunnel.

Next: [solve a problem](troubleshooting.md).
