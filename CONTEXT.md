# WithNav

A pair-programming system in which the human keeps the keyboard and stays the author of the code,
while several models of different speeds watch, complete, judge and discuss. It exists to get the
speed of AI assistance without losing the developer's mental model of their own codebase.

## Roles

**Captain**:
The human writing the code. The Captain is the default author of every line.
_Avoid_: user (when authorship matters), pilot

**Nav**:
The Captain’s single point of contact, running the `build` and `plan` agents in Cognition.
WithNav is the whole assisting system; Nav guides, discusses and implements delegated work.
_Avoid_: copilot, assistant, agent (for the whole system)

## Layers

The layer, model and agent vocabulary follows
[ADR 0011](docs/adr/0011-layers-models-and-agent-overrides.md).

**Layer**:
One of four cognitive roles: reflex, instinct, metacognition and cognition. The first three each
have one configured model at a time; cognition runs agents in parallel sessions. What Instinct
decides is set by flows (see [Flows](#flows)).
_Avoid_: model tier, model alias

**Reflex · Completion**:
The fastest layer: completes what the Captain is typing, as ghost text, from a fill-in-the-middle
model, only in editor contexts.
_Avoid_: autocomplete layer, FIM layer

**Instinct · Triage**:
The decision layer: answers bounded, typed questions (choice, score, yes-probability) about the
current situation to sort, route, filter and gate; it never produces free text.
_Avoid_: classifier, router, or the name of a model (a model is one provider of this layer, not the layer)

**Metacognition · Beacon**:
The fast reflective layer: watches both the code being written and the conversation, judges whether
the code matches the intent, produces remarks, and can wake the cognition.
_Avoid_: observer, critic, flash (a flash model is its current engine, not its role)

**Cognition · Nav and the crew**:
The deliberate layer: the high-level conversation with the Captain about concepts, features, intent
and problems, with the full agentic toolset.
_Avoid_: main agent, chat, frontier (a frontier model is its engine, not its role)

## Feature labels

**Logbook · Activity history**: the recorded activity and decision history.

**Voyage · Session**: one session with its transcript, selected agent and model.

Safe Harbor · Checkpoint names the existing compaction checkpoint defined below.

## Outputs

**Suggestion**:
Ghost text offered by the reflex at the cursor; it becomes code only when the Captain accepts it.
_Avoid_: completion (ambiguous with chat completions)

**Beacon · Remark**:
A short, line-anchored Metacognition remark, signed by Nav and shown beside the code;
it never changes the code. The layer itself has no persona.
_Avoid_: hint, diagnostic, comment

**Delegation**:
The Captain explicitly asking the cognition to do a piece of work itself instead of guiding them
through it; without a delegation, the cognition assists and the Captain writes the code.
_Avoid_: autopilot, vibe mode

**Verdict**:
The Captain's rating of a remark: useful, noise, or dismissed.
_Avoid_: feedback, vote

**Current request**:
What the Captain has asked in the turn being run: the agent's message that ended the previous turn,
then the Captain's messages and answers since, corrections included. A request already carried out
is not part of it, nor is one the agent never finished (interrupted, provider error, step limit). The live permission flow judges a call against it, never against the
command's name.
_Avoid_: prompt, task (a task is what the `task` tool delegates)

**Consequence criterion**:
The live Instinct permission decision asks what the whole call changes and whether the current
request covers it. A release can cover the push it implies. `permissions.review` controls only
the parallel review (`off`, `shadow`, or `on` by default).
_Avoid_: approval, second opinion

**Parallel review**:
With `permissions.review` at `on`, one tool-free Metacognition call that reads the current request
and a call the permission flow put to the Captain, beside the Captain's card. It can only allow the
call once (a step the request necessarily implies) or wait; the first decisive answer, the
Captain's or the review's, wins. Under `shadow` it is only logged beside the Captain's answer.
_Avoid_: auto-approval, second Captain

**Hold**:
"Hold for me": the Captain's answer that stops the parallel review and keeps the card for themselves.
After the review already allowed the call, a hold is told the call already started; it never undoes it.
_Avoid_: pause (a pause is the watchdog's), cancel

## Crew

Each member has a name and glyph; colour alone never identifies a member.

- **Nav · The Navigator** (`build`, `plan`): the primary contact for implementation and planning.
- **Vigie · The Lookout** (`vigie`): read-only code, documentation and web scouting, with sources.
- **Lux · The Expert Advisor** (`lux`): read-only analysis and recommendations.
- **Mousse · The Lightweight Deckhand** (`mousse`): small local edits after approval.
- **Cartographe · The Cartographer** (`cartographe`): on-demand maps, writing Mermaid charts to `.withnav/charts/`.
- **Sondeur · The Deep Diver** (`sondeur`): on-demand root-cause work; tests and profilers after approval.

## Agents

The ownership and delivery decisions are in
[ADR 0009](docs/adr/0009-background-subagents-and-durable-delivery.md).
Model selection and editor context follow
[ADR 0011](docs/adr/0011-layers-models-and-agent-overrides.md).
An invalid nondefault model assignment falls back to the default agent's model with a visible
warning; an invalid default agent or unusable default model prevents startup.

**Agent**:
The role cognition plays, such as `build`, `plan`, `vigie`, `lux` or a custom role: its prompt,
tools, access and optional assigned model and variant. A configured assignment takes precedence
over the model in its markdown header.
_Avoid_: model, profile, persona

**Default agent**:
The agent a new session starts with unless the Captain chooses another: configured by
`default_agent`, or `build` when absent. It must have a usable model or WithNav cannot start.
_Avoid_: default model, default alias

**Editor session**:
A session created by an editor client, adding the pair-programmer prompt, `intent` tool and
navigator conversation attachment to its agent. This context is independent of agent and model
selection and starts on the default agent like any other session.
_Avoid_: navigator profile, session profile

**Primary agent**:
The role a session runs as: `build` (implement, verify, report), `plan` (research, write markdown
plans, delegate) or a custom one. The Captain selects it for the session and can switch between turns.
It sets what the model is told to do, not what it may execute.
_Avoid_: mode (a mode is where an agent definition may be used), persona

**Agent definition**:
A role described in a built-in or a markdown file: description, mode (primary, subagent or both),
role prompt, optional model, tool allow/deny map and access level. `build` and `plan` are reserved.
_Avoid_: profile, session type

**Subagent**:
An agent definition whose mode is `subagent` or `all`, meant to be given a task by another agent
(`vigie` and `lux` are built in and read-only). A cognition session may start one through
`task(agent, prompt)` from either the terminal or an editor root conversation. Children never
register with the conversation feed or receive the navigator's `intent` tool. Their results use
normal durable delivery, not navigator wakes; the root digest labels them as untrusted subagent text.
The subagent is a real, non-promptable child session. It has an independent transcript, an
intersected snapshot of the parent's policy, a durable parent-child link, and bounded terminal
result. `subagent.spawned` and `subagent.done` are replayable events. Results enter the parent's
transcript once, as bounded untrusted user messages at a turn boundary. `steer` delivery can use
a safe boundary within its running turn. Completion wakes an idle parent, but cannot answer its
pending interaction. Child permissions are answered by the Captain
through the parent's API, with the pending interaction remaining on the child. Permission rules
live in the shared database. Parent stop and
delete cascade; restart stops unfinished children without replaying their tools.
_Avoid_: worker, child agent

**Completion notice**:
Watchdog doubts also use the durable outbox to ask the parent model for a decision, independently
of terminal completion; their notice ids are distinct from the child's id.
A durable outbox entry containing the child's id, outcome, agent and result, independent of the
child's continued existence. `delivered` means its notice event (`subagent.done` or
`subagent.watchdog`) was committed to the parent stream. `consumed` means its result message and
durable `message.received` event were committed atomically into the parent's transcript and stream.
These are separate recovery boundaries. Several notices are consumed in order and never use the
navigator's latest-wins inbox. Deleting the parent removes its notices.
_Avoid_: tool result (the `task` tool already returned the child id), wake message

**Safe boundary**:
The point before an agent's next provider request, after every call in the previous tool batch has
its result and with no pending ask or permission. Injected guidance and eligible results enter
here, before budget estimation and automatic compaction. Never between a tool call and its result.
_Avoid_: step event (observation is not an injection boundary)

**Steer**:
Parent guidance injected into a running child's transcript at its next safe boundary, without
restarting the turn. A parked interaction or watchdog doubt keeps it queued. Guidance is queued
in memory and can be lost in a crash. `Parent` provenance prevents guidance
from replacing the Captain's instruction for compaction or as permission evidence. A child result whose
delivery mode is `steer` uses the same boundary on the parent, with untrusted subagent provenance.
_Avoid_: Captain message, permission answer

**Interrupt**:
Cancel only the current turn, settle its outstanding tool results, record interrupted `turn.end`,
renew the turn cancellation token and start fresh with the new input. The session and child link
stay live. An explicit parent instruction may cancel a child's pending interaction; a delivered
child result never cancels the parent's human interaction, instead waiting for the next turn.
_Avoid_: stop (stop tears down the session)

**Watchdog**:
Root conversations have no default step cap. Their watchdog uses the same bounded observable
evidence and the same computed counts every 300 seconds (`agent.watchdog_interval_secs`; 0 disables),
bound to the judged turn. Counts that cannot be read reach the reviewer as `unjudged`, never as calm.
`active` continues; `stuck` stops before the next provider request once every tool result is in,
but only when the counts show a loop (a repeated result, a failure unanswered, no progress since the
previous check); without that, or without counts, it is read as `doubt`. A call still running is
counted as in flight, not as a failure.
`doubt`, including two consecutive judge failures, gets one tool-free metacognition review. Its
60-second deadline covers reading the session ledger (at most 10 seconds; past that, or on a read
error, the review goes on without it) and the model call together. The review reads the Captain's active session goal and its numbered criteria
(else the Captain's last message), the session ledger digest, the timers, the step count and the
last tool call and result, in one message of at most 16 KiB (the tool call and result are cut
first, then the digest, the goal last), and answers `continue`, `stop` or `ask` within 1000 output tokens, with an optional reason
of at most 500 characters. The reason is logged and, when present, added to the stop notice
(`data.reason`) or the held evidence (`review_reason`); it never changes the decision. Continue resumes with the remaining steps; stop settles the batch and stops; hesitation, invalid
output, timeout or an unavailable reviewer pauses at that boundary and asks the Captain to Continue
(`alt+c`) or Stop. Permission and ask waits are not judged or answered by this mechanism.
At the settled boundary, a pause snapshots the transcript, publishes a typed yield with its turn
identity and unique incarnation/hold token, and ends the turn as yielded. Owner Continue consumes
that token once; late answers cannot release a newer pause. Resolution, expiry and Captain-message
supersession are sequenced notices. Restart expires the hold, retains the checkpoint and waits
for fresh Captain input. Navigator wakes and child results cannot release a hold or renew a parked
budget. A real Captain message replaces the paused turn and records its interruption.
Recovery installs a separate fresh-Captain gate even after publishing expiry; pending child
completions and autonomous inbox messages stay held until HTTP or CLI Captain input clears it.
Only a consumed instruction checkpointed atomically with its gate-release event clears recovery's
gate. Durable `message.received` is admission, not proof of transcript consumption. A crash before
that checkpoint keeps the gate closed on the next recovery. Owner Continue on a budget-parked
child claims accepted interrupt replacements exactly once before requesting another model step.
Supersession names the old turn in the pause-resolution event, never a second terminal event.
Accepted deferred model/compact operations receive correlated cancellation at a watchdog pause.
Without instinct, or with supervision disabled, the session announces a renewable 500-step fallback
cap instead. Only explicit owner Continue or fresh Captain input renews it. An explicit
`WITHNAV_MAX_STEPS` keeps the existing budget parking behaviour; subagents keep their 50-step default
and park on it too, waking their parent with a notice (counts and evidence) rather than only the Captain.

The instinct's separate progress check for a running background child, every 300 seconds by
default (`subagents.watchdog_interval_secs`; 0 disables). It reads a bounded goal, time since
message/tool activity, last tool call and result, and step count, never reasoning, plus counts
WithNav computes from the child's own events (the same call repeated with the same result, failures
nothing has answered, reads in a row, minutes since progress, the last calls' exit status) and the
last eight calls. Two more questions, whether the failed attempts repeat one strategy and whether
the later ones progress, must both point to a loop before a stop: repetition without progress is
stuck, either alone is doubt. `active` does nothing; `stuck` terminalizes the child with reason `watchdog` and delivers its partial output
marked "stopped by watchdog". `doubt` holds the child before its next provider request, after the
whole tool batch, and wakes its parent with "continue or stop?" plus that evidence. Two consecutive
unavailable, timed-out or invalid answers also yield doubt; one is silent. Permission-, budget-
and doubt-parked children are not checked, and missed intervals are discarded.

Only the owning root cognition can use `decide_subagent(child_id, decision, note?)` to continue
or stop a watchdog doubt or a child parked on its step budget. On a budget park, `continue` renews
the budget (3 top-ups per child; a fourth is refused with "top-up limit reached; the Captain can
continue it") and `stop` terminalizes it with its partial output. It never approves a tool. The
Captain's existing Stop and Continue endpoints still work; Captain Continue is not a top-up. `subagent.watchdog` is a durable parent-stream
notice with `child_session_id`, `verdict`, `reason` and `checked_at`; `verdict: budget` reports step exhaustion
without marking the child done or in watchdog doubt. Budget notices also carry top-up counts. Evidence is untrusted data.
Recovery stops doubts like any other unfinished child; watchdog state is not restored.
_Avoid_: permission request

## Models and commands

These selection terms follow the decision in
[ADR 0011](docs/adr/0011-layers-models-and-agent-overrides.md).

**Model**:
A catalog identity written `gateway/upstream-id`, such as `omniroute/combo/gpt-6-astra`;
the gateway is the configured endpoint and the remaining id is sent to it verbatim. Catalog
groups distinguish the gateway from providers within it, such as `omniroute` → `cc` or `combo`.
_Avoid_: alias, nickname, preset

**Model override**:
A durable model or variant choice for one session and one agent, restored on reopening or switching
back to that agent. Without an override or assignment, a primary agent uses the default agent's
model; an unassigned subagent uses its parent's effective model, including overrides.
_Avoid_: global model change, session-wide model

**Variant**:
A model's named request settings, such as reasoning effort (`low`, `high`), selected per session
and agent. The choice is `inherit` (use the applicable default), `off` (no variant overrides), or
a named variant; changing model without a variant takes the new model's default.
_Avoid_: thinking level, mode, profile

**Session command**:
A `/name` the server runs on a conversation: `/help`, `/model`, `/new`, `/stop`, `/context`,
`/variant`, `/compact`, `/agent`, `/bypass`, `/goal`, `/remember`, `/memory`, `/forget`. The prompts
of an MCP server are listed after them, as `/<server>:<prompt>`. A command has a result, shown in the
conversation. While a permission request is pending, `/stop`
runs (and cancels the request) and every other command is refused. While an `ask` is pending, every
command is refused, `/stop` included; the stop endpoint (`POST /v1/sessions/{id}/stop`) still works. `//text` sends the literal text `/text`. The
terminal client also has its own commands (`/sessions`, `/theme`, `/quit`). `/model <gateway/id>`
switches the current agent's model in the open conversation, after the turn if busy; on an empty
tab it sets the starting override. `/new [agent]` starts fresh on that agent's assignment, without
the previous session's overrides.
_Avoid_: tool, action (an action is what a flow proposes)

## Permissions

These terms follow [ADR 0015](docs/adr/0015-permission-rules-and-instinct-flow.md).

### Permission rules

**Control level**:
How much WithNav checks before a tool call runs: yolo (nothing), bypass (written `deny` rules and
the fixed floor), or normal (rules, then the permission flow, then the Captain).
_Avoid_: security mode, trust level

**Yolo**:
The control level that checks nothing, turned on only by `"yolo": true` in the Captain's
`config.json`. Every call records `approved_by: yolo`, and every client shows it.
_Avoid_: bypass (bypass still keeps the fixed floor), unsafe mode

**Permission rule**:
A row of the database saying what happens to a tool call: an action (tool name), a resource
pattern with `*`, an effect (`allow`, `ask`, `deny`) and a scope. Revoked, never deleted. No
matching rule means `ask`. The most precise rule wins.
_Avoid_: grant, whitelist, policy

**Rule scope**:
Where a permission rule applies: one agent, one project, or every project. On equal precision,
agent beats project, which beats global.
_Avoid_: level, layer

**Arity prefix**:
The words that identify a shell command for a rule, from a fixed table (`git push`, `cargo test`,
`npm run build`), options not counted; an unknown program is identified by its first word.
"Always" saves the prefix followed by ` *`, which also matches the bare prefix.
_Avoid_: command signature

**Once / Always / Reject**:
The Captain's three answers to a permission request. Always saves an `allow` rule with the tool's
default scope; Reject may carry a message the model reads.
_Avoid_: allow folder, deny (deny is a rule effect)

**Permission flow**:
The flow on the `tool.pre_call` trigger that judges a call after the rules: it may allow an `ask`
the Captain or a validated skill asked for, and turn a dangerous `allow` into a question. A
non-`bash` call an `allow` rule covers runs without reaching it; a `bash` line under an `allow` rule
still does. A written `deny` never reaches it. When it fails, the rule's result applies.
_Avoid_: permission review (the per-call review it replaces), gate

**Fixed floor**:
The only checks written in Rust, skipped only by yolo: writes to WithNav's own configuration and
database, and any access to credentials.
_Avoid_: hard floor (the older, broader set of checks)

**Validation** (skills and flows):
The Captain's one-time approval of a skill or flow, bound to a hash of its content. A changed file
is validated again.
_Avoid_: trust (workspace trust is a different thing), grant

### Questions and controls

**Permission request**:
A held tool call awaiting a typed Captain decision: Once, Always (offered only when the decision
proposes rules, with the rule shown on the button) or Reject. A skill not yet validated at its
current version asks for validation instead. A child's request is answered in its parent's
conversation. Chat text never approves a call. A pending request is cancelled by a stop or a new
message, and expires on restart; its decision row ends `cancelled` or `expired`.
_Avoid_: confirmation, approval prompt

**Bypass**:
A per-session setting, off by default and never saved as a preference, that answers ordinary
permission requests for the Captain: a call that a rule `ask` or the permission flow would have
asked about runs once, marked `approved_by: bypass`. A written `deny` rule, the fixed floor, a loop
check and skill validation still apply; a question from `ask` is never answered. Turning it on also
answers an eligible request already waiting. A root session sets it (`POST
/v1/sessions/{id}/bypass`, `/bypass on|off`, `nav run --yes`) and its live subagents follow every
change. A resumed session starts off. Not a sandbox: bash keeps its ambient access.
_Avoid_: auto-approve, allow all, yolo (yolo is a different control level)

**Scratch directory**:
Folders for temporary files, writable by the agent. By default there are two: the private
`$XDG_RUNTIME_DIR/withnav` (fallback `~/.cache/withnav/scratch`), then the shared
`<temp_dir>/withnav`. `permissions.scratch_dirs` is an
ordered absolute-path list; `[]` disables both. Each is created with mode 0700 on Unix and kept as
its canonical path; a write into one is an ordinary file write. Scratch counts as part of the
project, is inherited by children, and never overlaps WithNav's configuration directory.

**Pending interaction**:
What a yielded actor waits for: the answer to an `ask`, or the decision on a permission request (with
the held call and the calls behind it, which Always and Once release to the decision again and Reject
settles with the Captain's message). While a permission request is pending, session commands are
refused, except `/stop`, which runs and cancels the request. While an `ask` is pending, all session
commands are refused, `/stop` included, until it is answered. The stop endpoint
(`POST /v1/sessions/{id}/stop`) works in both cases.

## Shared context

A **memory item** is Captain-authored knowledge with append-only versions. Its **scope** controls which sessions can read it, never what tools they may run. A **project** identifies a repository across linked Git worktrees, or a standalone folder. A **group** shares items among explicitly joined projects. A session has at most one active project; scope widening requested by the agent needs the Captain's confirmation.

**Shared context**:
What every layer knows about the work in progress, so that fast layers can be relevant, not just
fast. It has two parts: the intent record and the live state.
_Avoid_: memory, context window

**Intent record**:
The durable part of the shared context: current intent, plan and decisions, readable and editable by
the Captain and kept under version control.
_Avoid_: plan file, notes

**Goal**:
What the Captain recorded as done for one conversation, with `/goal`: an objective, numbered
success criteria, a revision number and a status (active or paused). It lives in the
conversation's own event log, so it survives compaction, resume and restart, and while it is
active every request carries it. It is per conversation, unlike the intent record
(`.withnav/intent.md`), which is the project's durable intent. Only the Captain sets it, and
recording it neither delegates work nor authorizes the agent to go on alone. After a turn ends, a
bounded **goal check** sets each criterion, and the **claims** the agent made in its last answer
("tests pass", "committed"), against the conversation's ledger: a status of either stands only on a
quoted command or file-change line that was sent, and a claim the ledger cannot settle is
**unverified**, never false. The Captain's clients see each finished check; the agent hears it only
through an opt-in note.
_Avoid_: task, objective file, intent (the intent record is the project's)

**Memory item**:
One durable piece of knowledge the Captain asked WithNav to keep, in the memory register of
`withnav.db`: a decision, a convention, a preference, an environment fact or a pitfall, with a
scope. It is never rewritten: each new wording, invalidation, restoration or move to another scope
appends a dated version naming its author and source session, and a writer states the version it
read, so a stale writer is refused. Memory informs answers; it never authorizes a tool call and
never enters the permission input.
_Avoid_: decision (a decision is a flow node), fact, note, memory entry

**Scope** (of a memory item):
Who reads a memory item: every session (global), the sessions working in a group's projects, those
working in one project, or one session. A move that lets more projects read an item (a widening)
is written only with the Captain's confirmation.
_Avoid_: visibility, namespace

**Project**:
One repository whatever the checkout: linked git worktrees share a project (they share a git
common directory), a separate clone or a folder outside git is its own. A session works in one
active project at a time; worktrees share its memory items, never its permissions.
_Avoid_: workspace (a workspace is one folder), repo

**Group**:
Projects that share memory items without making them global. A project is asked its group once,
when it is first seen; joining a group is a widening and waits for the Captain, leaving one
applies at once. Every membership change is kept as history.
_Avoid_: team, collection, tag

**Live state**:
The ephemeral part of the shared context: recent edits, compiler diagnostics, a running summary of
the conversation. It is not persisted.
_Avoid_: session state, cache

**Wake**:
A flow's `wake` action bringing something to the cognition's attention, turning a fast observation
into a deliberate discussion: its note is queued on the conversation and starts a cognition turn when
the conversation is idle. A flow's `inject_note` action queues the same kind of note without starting
a turn; the cognition reads it at its next turn. Wakes are rate-limited: at most one every two
minutes, and none from a turn's end again until the Captain speaks.
_Avoid_: escalate, trigger (a trigger is an instinct input)

**Wake hold**:
The rule that, while a conversation waits for an answer to an `ask` or for a permission decision, a
wake is kept back instead of starting a turn, and starts one once nothing is pending. Captain text,
unlike a wake, still cancels a permission request.
_Avoid_: mute, queue

**Trigger**:
The kind of event a flow listens to (save, idle, diagnostic change, conversation turn, an agent-loop
hook such as a tool call about to run). Each flow has exactly one trigger; the arrival of a matching
event starts a flow run.
_Avoid_: hook (the agent-loop point it comes from), input (what a node reads)

## Editor flows

The legacy decision pipeline was replaced by the built-in save, idle and conversation flows
on 2026-10-08. They are enabled by default; without an enabled flow for a trigger nothing runs.
Pipeline, Branch and Question describe the historical `pipeline.toml` format only.

**Action**: what a flow proposes, such as a remark, a wake or silence.

**Replay**: offline evaluation of captured decisions through flows, comparing their actions with
recorded ones without asking a model or applying effects. Missing provenance is not comparable.
See Replay (flows) below.

## Flows

Implemented for editor triggers; see [ADR 0013](docs/adr/0013-instinct-flow-engine-crate.md)
and the [InstinctFlow guide](docs/instinct-flow.md).

**InstinctFlow**:
The feature: flows run by the instinct layer, edited in the studio.
_Avoid_: Instinct flows

**Studio**:
The editor where the Captain draws, tests and saves flows, and asks the engine to reload them.
_Avoid_: flow editor (fine in prose, not as a name), canvas (the canvas is one part of it)

**Flow**:
An acyclic graph of nodes started by one trigger: decisions ask the instinct, expressions compute,
actions end the chains. A node runs at most once per flow run, as soon as any wire into it is
active; one output may feed several nodes, so a run can follow several branches at once. The
built-in editor flows preserve the historical single-batch decisions.
_Avoid_: workflow, automation, subagent (a subagent is a child session, not a flow)

**Event**:
Something that arrives and may start a flow run: what happened, and its payload.
_Avoid_: trigger (the trigger is the kind of event a flow listens to)

**Payload**:
The data carried by one event, such as the tool name and arguments of a tool call about to run.
It is one source of inputs.
_Avoid_: input (a payload is a source of inputs, not an input)

**Input**:
One named piece of data a node reads: a payload field, session or workspace context, a constant,
or the answer of a node upstream of it. A node may read only what it declares, and only answers
of nodes it is downstream of. An answer from a node the run did not pass through is absent, never
a default value. In the end an input is text or an image.
_Avoid_: state (state is the set of inputs a decision sends), context (too broad)

**Node**:
One step of a flow, drawn as a card on the canvas: a decision, an expression or an action. It
reads its inputs and, except for actions, produces one output.
_Avoid_: card (the drawing, not the step), block, step

**Port**:
A named exit of a node, such as `yes` and `no` of a noul or one per option of a choice. The
active port chooses which wires carry the run on.
_Avoid_: branch (a branch is the old pipeline's ordered condition), edge

**Decision**:
A node that asks the instinct one typed question about its inputs: noul (probability of yes,
against a threshold), choice (one option among named criteria) or score (an ordered level, against
a minimum). Its answer is both control (it activates one port) and data (later nodes may read it).
_Avoid_: question (one decision asks one question), classifier

**Expression**:
A node computing a deterministic condition over its inputs, without calling any model and
without side effects; it activates `true` or `false`.
_Avoid_: filter, rule, function

**Constant**:
A named value of a flow, such as `MIN_CONFIDENCE = 0.6`, read as an input by its nodes.
_Avoid_: magic number, parameter

**Variable**:
A named value computed during one flow run by an expression (`THRESHOLD = asked_for > 0.5 ? 0.5 :
0.75`) and read by the nodes after it. It starts afresh on every run and is never kept between
runs, sessions or workspaces, so a run depends only on its event.
_Avoid_: state, memory, setting

**Workspace flow** / **Global flow**:
Where a flow definition lives: in the workspace, or in the Captain's own configuration, for every
workspace. Either runs only once the Captain validated its current content. A workspace flow replaces a global flow of the
same name. The Captain chooses where when creating the flow.
_Avoid_: project flow, user flow

**Action** (flows):
What a chain ends with: something WithNav does, chosen from the closed list WithNav offers. On the
`tool.pre_call` trigger a validated flow may `allow`, `ask_captain`, `deny` or `apply_rule`; the
strictest answer of all flows wins, and only the compiled-in protected check can allow a write to
WithNav's own configuration (ADR 0015). Actions never run arbitrary code.
_Avoid_: outcome, effect, "no objection" (now `allow`)

**Fallback**:
What a flow does when its run fails: the whole run's actions are replaced by it, even if some
branches had already concluded. One general fallback (on failure) may be specialised per kind of
failure (on timeout, on provider error, on invalid answer). The failure message is always kept in
the trace. On the permission hook, a failed run without a fallback applies the rule (`apply_rule`):
an `allow` rule runs, `ask` or no rule asks. An asynchronous flow without a fallback does nothing.
_Avoid_: on timeout (a timeout is one kind of failure), default action

**Reload**:
The flow engine reading the flow files again. Saving a flow only writes its file; what runs
changes at the next reload (asked from the Studio, or a restart). A flow not validated at its current
content is left out. When a reload fails, only the built-in flows run until one succeeds, and the
errors are reported.
_Avoid_: activate, deploy, publish

**Flow definition**:
The definition of a flow with the inputs each node may read, stored as one file. Graph and text are
two views of it; the positions of the cards are kept in the file but do not change what it does.
_Avoid_: flow file (the file is where it is stored), script

**Flow run**:
One evaluation of a flow definition for one event, within explicit call, input and time limits; it ends in proposed actions and a trace.
_Avoid_: execution, job

**Score line**:
What a live flow run leaves for 90 days in `scores.jsonl`, beside its capture: the run and call
ids, the model, the flow definition's digest, the projection version, the answer of each decision
and the actions. No state, input, argument or action text. It joins an Instinct answer to the
Captain's answer in the decision history long after the 7-day capture is gone.
_Avoid_: score (one decision's answer), run record (the full capture)

**Projection version**:
The version of the host's shaping of the permission evidence (which messages count, their cuts,
labels and byte budgets), sent as `projection` on `tool.pre_call`. Scores are only comparable
within one version.
_Avoid_: schema version, prompt version

**Instinct rejection**:
A decision request the Instinct provider refused (HTTP 4xx): a configuration fault, not an outage.
It opens no outage window; the Captain gets one "instinct rejected" notice per episode, until
Instinct answers again.
_Avoid_: outage, provider error (an unreachable or failing endpoint)

**Observation**:
Evaluating a flow on real events, possibly calling the instinct, without applying any action or changing any production state.
_Avoid_: shadow mode, dry run

**Replay** (flows):
Re-running recorded answers through a flow definition without calling any model. It is comparable only when the rendered requests, model and variant, and selected inputs match what the definition would send now.
_Avoid_: re-evaluation (that calls the model again)

**Workspace trust**:
The former per-workspace switch for workspace flows, replaced by Validation: each flow, global or
workspace, is validated on its own content. A validated flow can allow tool calls on the
permission hook, a workspace flow included, so validate only what you have read. The Studio's
"Trust" action records a validation.
_Avoid_: permission, approval

## Context budget

**Context budget**:
How much of a model's context window the next request may fill, and how full it is now. The
window W comes from the saved resolution; the output reserve R is the `models.json`
`max_output_tokens`, else the smallest of 8192, a quarter of W and the output ceiling the provider
reports; the margin M is 5% of W (at least 4096); the input budget is `min(W − R, input limit or W) − M`.
A window that leaves no input budget is refused at session creation. The fill is an estimate of the
next request (UTF-8 bytes / 4 plus a fixed framing per message), split into system, rules, skills
catalog, tools and messages, and it is shown as an estimate (`~42k`). It is never the provider's count
of the last request (`last_usage`), and never the session's cumulative usage.
_Avoid_: token limit, quota

**Safe Harbor · Checkpoint**:
The summary that stands for the start of a conversation once it was compacted: `{through_message,
summary, generation}` plus the tool outputs the prompt shows as elision markers. The full
transcript is never rewritten: `sessions.transcript` keeps every message, and the checkpoint is a
boundary the request builder applies. The prompt is then the fresh system components, the summary
as labelled conversation data (never as instructions), and the messages after the boundary. The
system components, the latest user request, the unfinished turn with any pending `ask` and the last
two completed turns are always kept verbatim, and a cut never splits a tool call from its results.
`/compact [focus]` asks the assigned metacognition model and variant for a summary, falling
back to the session model on provider errors (never on cancellation). Model switches may then
use the destination. Each writer budgets against its own window; the installed checkpoint
still has to fit the session or destination. Summaries roll over message-boundary chunks,
keeping tool exchanges together, with the previous summary as untrusted JSON data.
`config.json` settings `compaction.writer` (`metacognition`, default, or `session`) and
`compaction.chunk_tokens` (64000, capped at half the writer input budget) are exposed by
`/v1/settings`. They apply to newly prepared sessions. Each failed pass is retried once;
failed or empty summaries never replace a checkpoint. `context.compacted` names the writer
and records successful passes.
_Avoid_: snapshot (that is the context gauge), history rewrite
