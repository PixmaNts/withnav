# The assistant runs on a generic engine: workflows are tools, rights live in Rust, code has levels

Date: 2026-12-02

Status: Proposed. Specification: [assistant-engine.md](../architecture/assistant-engine.md).

## Context

The first assistant milestone implements one hard-coded invoice runtime
(`crates/assistant/src/workflow/mod.rs`): it accepts exactly one step sequence and refuses any
other definition. The owner wants the assistant to cover every life-admin domain (bills,
calendar, reminders, news and price watches, digests, homelab monitoring, journaling...) and to let
agents extend it, so on 2026-12-02 he chose to generalize the engine before the first real
deployment.

Inputs to this decision: a survey of comparable systems (Home Assistant, n8n, Node-RED, Huginn,
Hermes, durable execution engines), a survey of embeddable code executors, two independent
adversarial reviews, and a design session with the owner on the board "WithNav Assistant". Findings
that shaped it:

- No surveyed automation tool survives a restart in the middle of a long wait with version
  guarantees; waits, effects and rights must be engine features.
- A plugin's declared capabilities are not a sandbox: code loaded in the host process has all of
  the host's rights. In-process Python (e.g. embedding CPython) would read the database and every
  secret, so plugin code must run outside the engine process.
- A fixed linear step list cannot express the real invoice journey (reissued invoices, late
  receipts); a richer composition is needed.

## Decision

1. **Everything enters through one input API** as events with a common envelope (source, unique
   id, kind@version, dates, trust from the authenticated channel, validated payload, evidence).
   Source health (checked / couldn't check) is separate from events. Suspected injection in mail
   is rejected by a decision flow and kept for owner review.
2. **A workflow is a tool composed of tools** (branches, loops, decision model, fixed-prompt LLM
   call with an optional bounded toolset (specific tools, max turns, budget), agent, N1 transform, actuators, other workflows, waits, authorization requests). It
   starts on an event or when a persona with the execute right calls it. Its definition is a data
   graph; the syntax is decided at implementation time.
3. **Code has four trust levels**: N0 pure expressions; N1 sandboxed Python data shaping run by
   Monty (no network, files or env); N2 extensions written against the WithNav API, run in an
   isolated process, network only to declared domains, created (with its authorizations) only in
   the web app, each run-time command reviewed by the decision model (read-only, reversible,
   consistent with the goal) and escalated to the owner when it fails a rule; N3 core Rust.
4. **Personas**: the coordinator holds the conversation with the owner and can do everything only
   on the owner's request, never on its own initiative; requests from other personas are resolved
   only through existing workflows and incident tools (notify, disable and drain a workflow,
   cancel a run, pause a persona, relaunch an agent). The dispatcher is deterministic Rust code
   with no rights of its own that delivers kanban tasks to their assignees. Each task runs in its
   own persona session; coherence comes from the persona's memory. The system starts with these two; others are created
   with the coordinator. A persona has configurable tools, skills, a confined folder, a key-value
   store and a private memory.
5. **The shared kanban is the follow-up item and the single background wake mechanism** (the
   owner's own messages are a separate authenticated entry point). A stuck run wakes the
   coordinator (watchdog); a repeatedly blocking workflow becomes invalid.
6. **Rights**: inputs are linked to workflows; personas hold execute / read-outputs rights on
   workflows; reading or modifying a definition is the coordinator's. **Executing a workflow
   never grants its inputs.** Every structural change (workflow, persona, input, right, secret,
   N2 code) goes through an authorization request showing the exact change, answerable on
   Telegram or in the web app; no answer within one hour counts as a non-permanent refusal.
7. **The guard (Rust) checks every effect at the moment it happens**: caller right, actuator
   declared by the running version, no revocation, fixed floor. Effects go through an outbox with
   sent / failed / unknown outcomes; unknown outcomes are never resent automatically. Tools are
   idempotent by end state.
8. **Secrets** are referenced by name; no model sees a value; entered in the web app or through a
   one-time link; scoped to one persona, workflow or connector; with a lifetime.
9. **A workflow is modified only when none of its instances runs.** The coordinator can disable a
   workflow (no new runs) and wait for its runs to end before modifying it.

## Consequences

- The invoice runtime becomes one workflow definition plus its linked persona; its safety tests
  become engine tests.
- New domains need definitions, personas and possibly N2 extensions, not engine Rust. New engine
  Rust is needed only for a new node type or a new guard rule.
- Every workflow declares an output schema; current facts and journals are output history, so the
  storage has no separate fact or journal types.
- The vocabulary of [ASSISTANT.md](../design/ASSISTANT.md) changes: work item → kanban task,
  decision → authorization request, reminder → scheduled event (see the engine specification).
- Monty must be validated on real workflow code (subset coverage, limits); CPython in a
  network-less subprocess is the fallback for N1. The N2 isolation must be verified on the target
  host; without it N2 stays disabled.
- Payments, several owners and workflow-provided web UIs are out of scope for now.

## Alternatives considered

- **Keep a closed linear step list plus one agent step**: rejected; it cannot express real
  journeys and pushes deterministic work into slow, costly agent steps.
- **Embed CPython (PyO3) for plugins**: rejected as a trust boundary; PyO3 may still serve a
  client SDK.
- **Whole workflows as suspended Monty scripts**: rejected; harder to read, review and resume than
  a data graph.
- **Code only in tools (no N1 in workflows)**: rejected by the owner; inputs and outputs always
  need shaping no fixed node set anticipates.
