# The assistant runs on a generic engine: workflows are tools, tasks hold the waiting, code has levels

Date: 2026-12-02

Status: Accepted; in service since release 0.10.0 (2026-12-21). Later decisions changed some points: see
[What changed since](#what-changed-since). Specification:
[bosco-engine.md](../architecture/bosco-engine.md).

This record holds product decisions only. Technology choices (database, code sandbox, extension
isolation, API formats, crate layout) are made in the technical specification and recorded in
their own ADRs.

## Context

The first assistant milestone implements one hard-coded invoice runtime (removed since): it accepts exactly one step sequence and refuses any
other definition. The owner wants the assistant to cover every life-admin domain (bills,
calendar, reminders, news and price watches, digests, homelab monitoring, journaling...) and to let
agents extend it, so on 2026-12-02 he chose to generalize the engine before the first real
deployment.

Inputs to this decision: a survey of comparable systems (Home Assistant, n8n, Node-RED, Huginn,
Hermes, durable execution engines), a survey of embeddable code executors, two independent
adversarial reviews, and a design session with the owner on the board "WithNav Assistant". Findings
that shaped it:

- No surveyed automation tool survives a restart in the middle of a long wait with version
  guarantees; long waits, effects and rights must be engine features.
- A plugin's declared capabilities are not a sandbox: code loaded in the host process has all of
  the host's rights, including the database and every secret. Extension code must run outside the
  engine process.
- A fixed linear step list cannot express the real invoice journey (reissued invoices, late
  receipts); a richer composition is needed.

## Decision

1. **Sources converge at one admission boundary** as events with a common envelope (source, unique
   id, kind@version, dates, trust from the authenticated channel, validated payload, evidence).
   Source health (checked / couldn't check) is separate from events. Suspected injection in mail
   is rejected before admission. Only a reference, sanitized reason and limited header preview
   are kept for owner review or dismissal; no raw mail is persisted.
2. **A workflow is a tool composed of tools** (branches, loops, decision model, fixed-prompt LLM
   call with an optional bounded toolset, agent, N1 transform, actuators, other workflows, kanban
   task updates, authorization requests). It starts on an event or when a persona with the execute
   right calls it. **Like a tool call, it answers quickly**; it may pause only for an authorization
   request until its deadline, which may extend overnight during quiet hours. A synchronous
   call waits only in its calling task session, including through cards. Its definition is a data graph.
3. **Long waits are kanban tasks, not workflows.** A task waiting for something (an invoice's
   receipt) sits in a "waiting" state; a workflow started by the awaited event finds the task and
   updates it.
4. **Code has four trust levels**: N0 pure expressions; N1 sandboxed data-shaping code (no
   network, files or environment, bounded time and memory); N2 extensions written against the
   WithNav API, run in an isolated process, network only to declared domains, created (with their
   authorizations) only in the web app. Only the broker injects credentials and sends the exact
   guarded request. A goal-consistent read, or a write explicitly declared reversible in the
   approved definition and confirmed reversible and goal-consistent by the decision model, can
   pass without a card if the dispatch guard passes. Otherwise approval is needed where
   escalation is allowed; guard refusal is final. N3 is core engine code.
5. **Personas**: the coordinator holds the conversation with the owner and can do everything only
   on the owner's request, never on its own initiative; requests from other personas are resolved
   only through existing workflows and incident tools (notify, disable and drain a workflow, cancel
   a run, pause a persona, relaunch an agent). The dispatcher is deterministic code, not a model,
   with no rights of its own; it delivers kanban tasks to their assignees. Each task runs in its own
   persona session; coherence comes from the persona's memory. The system starts with these two;
   others are created with the coordinator. A persona has configurable tools, skills, a confined
   folder, a key-value store, a private memory and a daily budget.
6. **The shared kanban is the follow-up item and the single background wake mechanism** (the
   owner's own messages are a separate authenticated entry point). A stuck run or an interrupted
   task wakes the coordinator (watchdog); a repeatedly blocking workflow becomes invalid.
7. **Rights**: inputs are linked to workflows; personas hold execute / read-outputs rights on
   workflows; reading or modifying a definition is the coordinator's. **Executing a workflow
   never grants its inputs.** A workflow acts with its own validated rights, whoever starts it.
   Every structural change (workflow, persona, input, right, secret, N2 code) goes through an
   authorization request bound to the exact change shown. N2 creation and updates are web-only;
   other cards can be answered on Telegram or in the web app. Each card gets an absolute deadline
   at creation: one hour later, or one hour after quiet hours end for a non-urgent card created
   during quiet hours. No answer by that deadline counts as a non-permanent refusal. An approval
   before the deadline does not require the affected workflow to finish draining by it.
8. **The guard checks every effect at the moment it happens**: caller right, actuator declared by
   the running workflow, no revocation, fixed floor. Effects have sent / failed / unknown outcomes;
   unknown outcomes are never resent automatically; a call that only reads may be made again
   ([0037](0037-workflow-native-tools-and-text.md)). Deletions are idempotent by end state.
9. **Secrets** are referenced by name; no model sees a value; entered in the web app or through a
   one-time link, always in a paired browser; scoped to one persona, workflow or connector; with a lifetime; the vault key is
   kept outside the database.
10. **A workflow is modified only when none of its instances runs.** The coordinator can disable a
    workflow (no new runs) and wait for its runs to end before modifying it.

## Consequences

- The invoice runtime becomes workflow definitions (one per event: new invoice, receipt) plus
  kanban tasks in "waiting"; its safety tests become engine tests.
- New domains need definitions, personas and possibly N2 extensions, not engine code. New engine
  code is needed only for a new node type or a new guard rule.
- Every workflow declares an output schema; current facts and journals are output history, so the
  storage has no separate fact or journal types.
- The vocabulary of the first screen design changes: work item → kanban task,
  decision → authorization request, reminder → scheduled event (see the engine specification).
- N1 and N2 depend on sandbox and isolation mechanisms chosen and verified in the technical
  specification; N2 stays disabled until its isolation is verified on the target host.
- Payments, several owners and workflow-provided web UIs are out of scope for now.

## Alternatives considered

- **Keep a closed linear step list plus one agent step**: rejected; it cannot express real
  journeys and pushes deterministic work into slow, costly agent steps.
- **Run extension code inside the engine process**: rejected; it would hold every right of the
  engine.
- **Long-running workflows that wait for days**: rejected; long waits live in kanban tasks, so a
  workflow stays a quick tool call, restarts are simple and a workflow can be modified within an
  hour.
- **Whole workflows written as scripts**: rejected; harder to read, review and resume than a data
  graph.
- **Code only in tools (no N1 in workflows)**: rejected by the owner; inputs and outputs always
  need shaping no fixed node set anticipates.

## What changed since

Note of 2026-12-22, brought up to date on 2026-12-30. The decision above is kept as it was written.

| Point | Now |
| --- | --- |
| 1, injection filter on mail | removed on 2026-12-22 with the built-in mail reader: mail is an ordinary use of workflows and MCP servers |
| 1, trust and evidence of an event | not kept: Bosco raises its events itself |
| 2, fixed-prompt LLM call | not built; an `agent` step without tools covers it |
| 4, N2 | postponed by the owner on 2026-12-21; nothing is built |
| 5, starting personas | Budget, Ops and Shopper ship beside the Coordinator; a new home starts with the Coordinator alone, and the page adds each of them |
| 5, private memory of a persona | removed on 2026-12-27 |
| 5, key-value store of a persona | not built |
| 5, daily budget | postponed by the owner on 2026-12-21; the model gateway handles it |
| 5 and 6, incidents that wake the Coordinator, with tools to act | planned; incidents are recorded and told to the owner |
| 6, a repeatedly failing workflow becomes invalid | in service, after three failures in a row |
| 7, approval of a change on Telegram | not built: a change is a proposal, accepted on the page. Questions and permission requests are answered on Telegram |
| 2 and 7, deadline of one hour, extended by quiet hours | a question of a workflow waits one day; a proposal does not expire; there are no quiet hours |
| 7, a card for a persona, a right or a secret | a persona is a proposal, and a persona can ask for a secret, typed on the page; the owner can also change all three himself there |
| 9, one-time link for secrets | not built; the owner types them in Administration ([0031](0031-named-secrets.md), [0033](0033-encrypted-secrets-vault.md)) |
| 10, waiting for the runs to end | replaced by versions ([0024](0024-workflow-modification.md)) |
