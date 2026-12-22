# Known limits

What may surprise you in version 0.11.0, and what to do instead.

## Workflows

**A card expires after one hour.** Without an answer, it counts as a refusal. For a card created during quiet hours, the hour is counted from their end, unless the workflow marked its question as urgent. A workflow set for a precise date must be approved before that date.\
→ Ask for a workflow when you are free to approve it. For a question asked by a workflow, have it plan a harmless next step in case of refusal.

**An unreachable server stops the run.** A workflow cannot go on after a step fails. Three failures in a row put it out of service.\
→ Do not use it to watch a service that may go down. Split into several workflows what must not stop together. To repair: [after three failures](control-workflows.md#repair-a-workflow-stopped-after-three-failures).

**A workflow started by an HTTP source resumes late after a question.** Your answer is saved, but the run resumes only at the next successful read of the source. If the source is stopped or broken, the run stays stuck. Waiting for the result of another workflow has the same flaw.\
→ Do not put questions in these workflows. Have them create a task for you.

**The daily run limit ignores HTTP sources.** The card shows it, but it does not apply to these starts.\
→ Space out the reads of the source instead.

**A broken HTTP source does not warn you.**\
→ Look at **« Sources HTTP »** (HTTP sources), in **« Workflows »** (workflows), from time to time.

**A workflow cannot give a task a due date.**\
→ Have the date written in the task, then add the due date yourself with **« Modifier »** (edit). In a conversation, the Coordinator can create a task with a due date.

**A workflow reads almost no web page.** Each address must be allowed by a written rule, and no screen or command of the assistant lets you write it.\
→ For public JSON data, use an [HTTP source](triggers.md#a-public-feed). For the rest, go through an MCP server.

**A workflow that uses an MCP tool fails without a saved rule.** Nobody can answer a permission request during a run.\
→ Before you activate it, have the same persona use this tool in a conversation, and accept with the button that starts with `Always`.

**No button starts a workflow right away.** Only a workflow [started by a note](triggers.md#a-note-from-you) starts on request.\
→ Ask for a start in a few minutes, then have the schedule fixed.

**A decision step needs a special model.** Without a model of type **« Décision »** (decision) in **« Rôles »** (roles), the proposal is refused.\
→ Ask the Coordinator for a simple condition, or a step given to the persona.

## Personas

**Personas have few permissions at the start.** They do not read the web and do not read PDFs. The Coordinator cannot add a model, prepare a persona or set a reminder, even if some screens suggest it can.\
→ [Tick the permissions you need](personas.md#give-a-permission). For a PDF, attach its text.

## Reminders and Telegram

**A reminder only appears in the page.**\
→ To be warned on your phone, ask the Coordinator for a workflow at the same time. It gives an automatic task to a persona, which sends you its result on Telegram. Telegram alerts and the [automatic tasks](tasks.md#let-a-persona-take-its-tasks) of this persona must be on.

**The bot ignores photos, files and voice messages, without saying so.**\
→ Send text, or go through the page.

**The page and part of the bot’s messages are in French**: [the meaning of the messages is here](telegram.md#messages-in-french). Terminal commands are in English.

## Backups and access

**After a restore, old browsers are accepted again.** This applies to all those you disconnected since the backup.\
→ Run `pair --revoke-all` before you restart, as in [the procedure](backup-update.md#restore-on-the-same-machine). Check **« Droits »** (permissions) too.

**Backups are on the same disk as the assistant.**\
→ Copy them elsewhere, and the vault key separately.

**The `pair` commands shown by the program and the page forget `--home`.** As they are, they answer `run serve first`.\
→ Use the one on [this page](devices.md#the-first-browser).

**The webhook source works only on `127.0.0.1`.** You cannot use it together with direct access from a phone.\
→ Replace the webhook with a repeated schedule, or reach the page through an SSH tunnel.

Next: [solve a problem](troubleshooting.md).
