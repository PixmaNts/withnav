# Personas run the tasks assigned to them, through the owner's manual start

Date: 2026-12-19

Status: Accepted. Specification: [bosco-engine.md](../architecture/bosco-engine.md) §5.1,
§5.2, §6.1, §6.2.
Related: [0020](0020-workflow-closes-its-own-task.md), [0028](0028-waiting-tasks-across-runs.md).
Implemented on `feat/task-dispatch`.

## Context

Assigning a kanban task to a persona started nothing. The owner could start one task by hand
(`POST /api/v1/tasks/{id}/start`): it claimed the task under a lock, opened an unattended session
in the persona's own service (its model, tools, memory and folder), wrote the turn's outcome on the
task, could be stopped, and was failed at the next start if the host stopped meanwhile. It refused
tasks the owner had not created. Scheduled missions and the Coordinator's delegation ran persona
turns the same way, each on a task it created. A separate dispatcher module (`reserve_task`,
`mark_started`, a `Policy` trait, reservation recovery) had only test callers. The Coordinator's
delegation created its task in one write and started it in a second one.

## Decision

- **Built on the manual start.** An automatic start is a manual start the board makes: the same
  claim shape (`start_locked` inside one store write), the same turn runner, the same stop
  registry, the same close, the same restart recovery. The unused dispatcher module and its types
  are deleted. Of its tables, `dispatcher_usage` stays: it counts automatic starts per persona and
  UTC hour.
- **The owner switches it on per persona.** A persona's definition gains `auto_tasks: true`; off
  when absent. It applies at once, without a restart. Each automatic task runs one unattended model
  turn, which may incur charges.
- **Which task.** An ordinary `todo` task, unlocked, assigned to a served
  persona that is not paused and has the switch on, created by the owner or by a persona (the
  Coordinator's `task_create`). Across personas, the oldest first.
- **A workflow's task is started by hand.** A workflow may create a `todo` task only to track its
  own work and close it a few steps later (ADR 0020), and its data may hold text from outside (an
  event, a tool's answer) that would reach a persona holding tools while the owner is away. So the
  board never starts a workflow-created task; the manual start accepts every creator, and gives the
  fields of a workflow-created task to the persona as quoted outside text to report, never to follow.
  A workflow asking for an automatic start explicitly is a later decision (taken on 2026-12-19,
  see below).
- **Bounds in one transaction.** At most `per_persona` (default 1) automatic tasks running per
  persona, `total` (default 4) across personas, `per_hour` (default 6) automatic starts per persona
  per UTC hour, read from `bosco.json` (`auto_tasks`, each 1 to 100). Eligibility, the bounds,
  the hourly count and the move to `running` are one store write, so two wake-ups never start one
  task twice or exceed a bound. A committed start counts, even if its session then fails to open.
  Manual starts, delegations and missions are neither counted nor held back.
- **Told apart by the lock.** An automatic start's lock owner is `delegation:owner-task:auto:<id>`,
  a manual start's `delegation:owner-task:<id>`. While a task runs, the board shows who started it
  (the owner, the board, a mission, the Coordinator); a `todo` task assigned to a persona shows why
  it does not start (nine reasons, computed from the same conditions as the claim).
- **A host loop.** Started by `serve` after the restart recovery: it fails tasks whose lock expired
  more than a minute ago, starts eligible tasks until none is left, then waits for a board change
  (a task created, edited, moved or closed, a switch changed) or a minute. No model decides.
- **Nothing stays stuck, nothing is retried.** A task left `running` when the host stopped is
  failed at the next start; a running task whose lock expired past the margin has lost its worker
  and is failed by the loop. Every turn's lock lasts its opening deadline plus its turn timeout and
  is never renewed, so the sweep never cuts a live turn; scheduled missions now open their
  conversation under the same deadline as a manual start, which made that true for them. A task
  that ends `blocked` or `failure` is not retried; the owner or the Coordinator reopens it.
- **The Coordinator's delegation creates and starts its task in one write**, so the loop can never
  take it in between.

## Consequences

- The owner asks the Coordinator to hand a job to a persona; the Coordinator creates the task; with
  the persona's switch on, the persona works on it and its answer lands on the task, without the
  owner starting anything.
- An unattended session keeps its restrictions: no engine write, no question to the owner. A call
  that needs his approval is refused to the model, which goes on. A delegation, a board task and a
  scheduled task hold the `bash` and `fetch` their persona is granted. Granted MCP tools run
  under the ordinary permission flow.
- A producer can create tasks faster than the bounds start them (a cron workflow every five minutes
  creates twelve an hour against six starts): the backlog grows, the spend does not.
- Not built: the spec's `finish` tool, cost ceilings, reassignment of a task to
  the Coordinator, retries after an interruption, incident tasks for it, an owner control to pause
  a persona, dependencies between tasks.

## Amendment (2026-12-19): a workflow may ask for an automatic start

The owner decided that a workflow's `task.create` may carry the literal `"start": "auto"` (only
with a persona assignee). It is explicit so that the owner sees it on the approval card (« Démarrage
automatique demandé : … ») before anything runs, and it is a literal so that no event can compute
it. The request is stored with the task (`task_auto_start`); the board then treats
the task like any other automatic task, so the persona's switch, its bounds and the unattended
session's limits still decide, and its fields still reach the persona as quoted outside text.
Injected text in those fields cannot make the persona act beyond the owner's standing rules and
the permission flow's judgement: the turn's source is not the owner's, so the flow never counts a
call as requested, and a call it does not judge read-only, recoverable or inert asks the owner,
which blocks the task; host tests pin it. A call the flow judges read-only still runs without a
rule, and its arguments leave the machine (a search query can carry text from the task): the
flow's judgement, not a deterministic check, is the limit there, as everywhere since ADR 0015.

## Amendment (2026-12-19): the owner may receive results on Telegram

The notice that an automatic task ended carried only its title and state, so that nothing a task
handled left the machine through Telegram. The campaign's reference scenario needs the persona's
answer to reach the owner where they are. `notify.results` in `config/telegram.json` now sends the
answer of a task the board started and that ended `done`, clipped to 1 500 characters, with a
link to the task when `web_url` is set. It is off by default because the answer then goes through
Telegram's servers; switching it on is the owner's choice, made once for every automatic task.
Other endings of a board-started task keep the one-line notice; tasks started by hand send nothing.
An attempt already announced by its one-line notice is never sent as a result later; an answer
that ended while results were off and was not yet announced is sent once they are on.

## Amendment (2026-12-20): results are requested per task

The owner chose (2026-12-19) to receive a result only for a task where he asked for it, rather
than for every automatic task. `notify` is removed from `config/telegram.json` (a file that still
holds it is refused), and with it the one-line notice that a task ended. A task carries
a result request, stored with it
(`task_result_request`), set either by the Coordinator's `task_create` with
`send_result: true`, which its instructions allow only on the owner's own words in that
conversation (and which unattended turns cannot call), or by a workflow's `task.create` with the
literal `"send_result": "telegram"`, shown on the approval card. Such a task ending `done` with a
text answer sends its result whoever started it, and one that ended
otherwise its state; every other answer stays in the web app.

## Amendment (2026-12-25): the shell and fetch a persona holds work with nobody there

Until this date `bash` and `fetch` ran only in the owner's own conversations, and any call put to
him ended the turn `blocked`. The owner decided that a persona holding these rights uses them on
its own, judged as `nav` judges a command (ADR 0015), and that a refusal must say why so the agent
can try another way.

- **Where.** A delegated turn and a task started by the board or by the owner's button. The grant is
  what he ticked; read-only access still removes `bash`. Engine writes, questions to him and further
  delegation stay as they were. A workflow's agent step is unchanged. Scheduled tasks joined on
  2026-12-30 (below).
- **Who decides.** The decision order of ADR 0015, unchanged.
- **What counts as his request.** A goal the Coordinator wrote is not his word. A delegation made
  in a turn he started gives the flow his own messages of that turn as the request, with the goal
  beside them as an agent's words, which identify the work and authorize nothing; made in any other turn, it gives none. A task he created, or
  one he starts himself, gives its title and description, which he read. A task a persona created
  and the board started, and the fields a workflow or outside text brought, give none: only calls
  judged read only, recoverable or inert run.
  Bosco's own opening to the persona (« the owner is not here », « do not assume consent ») never
  reaches the flow: a judge read it as his refusal of what he had asked.
- **Nobody to ask.** A call the order would put to him is refused to the agent, which is told what
  judged it, why and what would be accepted, never a score, and the turn goes on. It suggests no
  way the judge cannot verify (a copy) and no splitting of the command. One budget of
  three refusals per turn covers every refusal, a written deny included; the fourth ends the turn:
  no further call runs, the agent gives one last answer with no tool, and the task is `blocked`. A
  turn also ends `blocked` when it says it cannot go on (`BLOQUÉ :`) or nothing succeeded after its last
  refusal (an unusable shell included). Otherwise the calls cannot tell whether what was done
  replaces what was refused, so the task is `done` and its answer lists the refusals. A refused
  call never runs. A blocked task says what was done, what was refused, and the refused commands,
  for him to read and run himself if he wants them.
- **No judge.** With no decision model, or one that fails, the written rules decide; with none, the
  call is refused and the agent and the task name the setting (Administration > Rôles > « Décision »).
- **Trace.** The task's evidence keeps each shell and fetch call that ran (its start, whether it
  succeeded or its outcome is unknown, what let it run) and each refusal, secrets hidden.

A call judged safe still runs on the judgement alone: `bash` is not a sandbox, and the judge is a
model. That is the trade the owner made.

## Amendment (2026-12-30): a scheduled task has the rights of the other automatic tasks

The owner decided that a scheduled task uses the `bash` and `fetch` its persona holds, under the same
rule as a task of the board: the permission flow judges each call, a written deny is final, three
refusals are the budget of a turn, and the task keeps the trace. The exception of 2026-12-27 is
removed. It protected little: a granted MCP tool that sends was already open to a scheduled task,
though only a send a written rule covered left, since the judge was given no request for such a task.

- **What the judge reads as the request** is the title and goal of the scheduled task, nothing else;
  Bosco's opening to the persona never reaches it. Only the owner schedules a persona's turn: by his
  form, or by accepting a proposal he reads and may correct. An app's trigger and a kept answer run
  no persona turn. His rights are given and his words validated when the task is created.
- **Accepted limit.** Past 8 KiB of title and goal together, the judge reads neither: the owner's
  words are never cut, and with the goal capped at 4,000 characters only mostly non-Latin text or
  emoji gets that far.
- **Against a trapped text** the protection is the hand-over by tasks: a card a persona creates does
  not carry its creator's authority, and its turn runs in a context of its own. Examining text that
  came from outside, before a persona reads it, is not built yet; it is planned for a later version.
  Until then the hand-over is the protection, and it does not cover the turn that reads the text and
  acts itself: an allow rule the owner wrote, a call judged without risk, or one the judge finds
  covered by a broad goal ("answer the mail") still runs.
- **How many rights** the persona that reads his mail gets is the owner's choice.
- Tasks scheduled before this change have these rights from their next firing.

## Notes

2026-12-22. Of the « Not built » list above, three exist since: dependencies between tasks (`after`), the pause of a
persona ([0036](0036-persona-lifecycle.md)), and an incident for an interrupted task whose calls may have
acted. The owner can also relaunch a failed task by hand, after a confirmation. A saved limit per persona
overrides `per_persona` and `per_hour`. Still not built: the `finish` tool, cost ceilings (postponed by the
owner on 2026-12-21), reassignment to the Coordinator, and automatic retries.
