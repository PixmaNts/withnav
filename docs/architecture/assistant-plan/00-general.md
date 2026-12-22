# Assistant engine: general implementation plan

> **Historical plan, 2026-12-08; not kept up to date.** The branches, files and test names it gives were
> planned, and many do not exist. Where to look now: [the product specification](../assistant-engine.md) for what is in service, [the technical index](../assistant-tech/README.md) for each chapter, [ARCHITECTURE.md](../../../ARCHITECTURE.md) for the code.

Status: **Proposed**, 2026-12-08. Reworked after one independent review
([section 12](#12-independent-review)); the reworked text was not reviewed again.

This plan says in which order the assistant engine is built, what can be built in parallel, how each
step is proven, and what must be settled first. It does not repeat the design.

| Input | Role |
| --- | --- |
| [assistant-engine.md](../assistant-engine.md), [ADR 0017](../../adr/0017-assistant-generic-engine.md) | what the product needs |
| [assistant-tech/](../assistant-tech/README.md) (ten chapters), [ADR 0018](../../adr/0018-assistant-sqlite-storage.md) | how it is built; each chapter ends with a table of contracts ("Checks") |
| `crates/assistant`, `crates/withnav-harness` | the code that exists today |

**What comes after this document.** One detailed plan per chapter,
`docs/architecture/assistant-plan/NN-<zoom>.md`, written by a later session.
[Section 10](#10-one-section-per-zoom) names each file and says what it must contain.

## Words used in this plan

Planning words:

| Word | Meaning |
| --- | --- |
| **Zoom** | One chapter of the technical specification (zoom 1 = execution core, ... zoom 10 = surfaces). |
| **Work package** | A piece of one zoom with one write scope and one milestone, named `Z<zoom>.<n>` (`Z1.2` = admission). `V.<n>` names verification work that no single zoom owns. |
| **Milestone** | A state of the product the owner can see working, named `M0` to `M9`. |
| **Lane** | One agent or developer working in its own git worktree on its own branch, on files no other lane writes. |
| **Gate** | A set of checks that must pass before a merge or before a milestone closes. |
| **Spike** | A short throwaway experiment that answers one question before code depends on the answer, named `S1` to `S5`. |
| **Contract row** | One line of a "Checks" table of the technical specification: a property and the test that proves it. There are 244. |
| **Proof of concept** | Today's `crates/assistant`: a fixed invoice workflow on `work.db`, never run on real data. |
| **Assistant line** | Branch `feat/assistant`: 188 commits ahead of `develop`. It holds the move of WithNav's session code into `crates/withnav-harness`, the proof of concept, and several changes to WithNav's own behaviour. None of it is on `develop` today. |

Product words, as the specification defines them:

| Word | Meaning |
| --- | --- |
| **Harness** | `crates/withnav-harness`: the session library (agent loop, tools, permissions, session store) that both WithNav's `nav` and the assistant run on. |
| **Seam** | An optional hook added to the harness for the assistant, off for WithNav. Two are planned: the **tool gate** (the assistant's rights check before every tool call of a persona) and the **provider credential source** (a model provider key supplied by the host). |
| **Workflow** | A tool composed of steps (conditions, loops, model calls, effects), stored as data, started by an event or by a persona. |
| **Persona** | An agent with a role, tools, a private folder and memory. The **coordinator** is the built-in persona that talks with the owner and prepares every change to the system. |
| **Kanban task** | The follow-up item shared by the owner and the personas; creating one is the only way to wake a persona in the background. |
| **Card** | An authorization request shown to the owner with up to four buttons, on Telegram and in the web app, answered once. |
| **Effect, actuator, guard** | An effect is anything that leaves the assistant (a mail, a Telegram message). An actuator is the tool that performs it. The guard is the core function that checks rights at the moment of each effect. |
| **N0, N1, N2** | Three levels of generated code: N0 expressions (conditions), N1 sandboxed data-shaping code, N2 extensions that reach outside services from an isolated process. |
| **Drain** | Before a workflow changes version, its running instances finish and new events are kept aside. |

These names are for planning documents only. Code comments, docstrings and commit messages never
cite a milestone, work package or spike id: they describe the behaviour, the evidence and the
consequence in their own words.

## 1. The plan on one page

Ten milestones. Each ends with something the owner can watch, not with a list of merged code.

| Milestone | What the owner can see at the end |
| --- | --- |
| **M0 Ground and spikes** | WithNav's behaviour is recorded as it is on `develop` today, and the assistant line has landed without moving it. CI refuses a forbidden dependency between crates. Each spike has a written result against thresholds fixed before it ran. |
| **M1 Headless engine** | From the command line: an event is admitted, a workflow definition runs to an outside effect on a fake actuator; the engine process is killed at every commit point; after restart the run resumes, or stops with exactly one incident. No surface, no model. |
| **M2 Tasks and personas** | A workflow creates a task; the dispatcher delivers it to a persona session driven by a scripted model; the persona calls a workflow, waits through a card and finishes the task. Revoking a right refuses the persona's next call. |
| **M3 Mail to kanban** | In a virtual machine: an invoice mail in Thunderbird becomes a waiting task in the web kanban; the receipt mail closes it; a suspicious mail is set aside. Read-only surfaces, definitions installed by a test-only loader. |
| **M4 Approval on two surfaces** | The same workflows are imported and approved by cards showing exactly what they are allowed to do. One card is answered on Telegram, one on the web, each once. Killing the engine during a Telegram send sends nothing twice. The invoice-only runtime is deleted. |
| **M5 Secrets, real models, sandboxed code** | A provider key is typed on the one-time page and appears nowhere else; the first call to a real model goes through it. A workflow runs sandboxed data-shaping code within its limits. |
| **M6 The owner changes the system** | The owner asks the coordinator for a workflow, reads its simulation on recent events, approves the exact diff; the workflow drains and switches version. A persona is created with its topic. A rollback is a new version. |
| **M7 Runs unattended** | Reminders and the 08:00 digest arrive; a runaway persona is paused; a stuck run produces one incident; a script posts a signed event; the settings page works; a backup is restored and resends nothing. |
| **M8 First real deployment** | The assistant runs on the owner's host from the NixOS module, with real mail and Telegram. N2 is disabled and says why. Seven days observed without a duplicate send or a silent failure. |
| **M9 N2 extensions** | On the owner's host the isolation probe passes. The coordinator writes an extension; the owner runs its tests and approves it in the web app; a read passes after review, a write asks a card, a source emits events. |

**Critical path**: M0 → M1 → M2 → M3 → M4 → M6 → M7 → M8. M5 depends only on M1 and M4's cards, so
its two lanes (vault, N1) start early and close before M6, which needs a real model for the
coordinator. The N2 work (M9) runs beside everything from M1 onward and closes last.

```mermaid
gantt
    title Indicative timeline: low end of each range, working days, not a commitment
    dateFormat YYYY-MM-DD
    axisFormat %d %b
    excludes weekends
    section Critical path
    M0 Ground and spikes          :m0, 2026-12-09, 6d
    M1 Headless engine            :m1, after m0, 5d
    M2 Tasks and personas         :m2, after m1, 5d
    M3 Mail to kanban             :m3, after m2, 4d
    M4 Approval on two surfaces   :m4, after m3, 4d
    M5 gate (lanes started early) :m5, after m4, 2d
    M6 Owner changes the system   :m6, after m5, 5d
    M7 Runs unattended            :m7, after m6, 5d
    M8 Deployment                 :m8a, after m7, 2d
    M8 Seven-day observation      :m8b, after m8a, 5d
    section Early lanes of M5
    Vault and credential seam     :v1, after m1, 8d
    N1 worker pool                :v2, after m1, 6d
    section N2 track (M9)
    S2 isolation trial on the host :s2, 2026-12-09, 5d
    Format, frames, SDK           :n2a, after m1, 6d
    Launcher and sandbox          :n2b, after n2a, 6d
    Broker and outside requests   :n2c, after m5, 8d
    Sources, creation page, probe :n2d, after m7, 5d
```

**How long.** Agents write the code; what sets the pace is review, owner decisions and everything
that touches a real host, mailbox or Telegram. The ranges are **provisional**: they are re-estimated
when M0 closes (the cost of separating the assistant line is then known) and when M3 closes (the
first run with a real Thunderbird is then known).

| Milestone | Elapsed working days | Mostly agent writing | Mostly review and owner | Mostly host and calendar |
| --- | --- | --- | --- | --- |
| M0 | 6 to 10 | scaffold, baseline recordings | separating and reviewing the assistant line | trials on the owner's host |
| M1 | 5 to 8 | engine, crash tests | interface review | |
| M2 | 5 to 8 | kanban, persona adapters | harness seam, as a WithNav change | |
| M3 | 4 to 6 | connector, API, screens | first owner look at screens | virtual machine with Thunderbird |
| M4 | 4 to 6 | cards, Telegram | card texts, deletion of old code | real Telegram test group |
| M5 | 2 to 6 at its gate | vault, N1 (written earlier) | second harness seam | real provider key |
| M6 | 5 to 7 | lifecycle, simulation | owner reads diffs and simulations | |
| M7 | 5 to 7 | clock, purge, backup, settings | | restore drill, clock cases |
| M8 | 2 to 3, then 7 calendar days | | acceptance | the calendar |
| M9 | 6 to 10 after its parallel work | launcher, broker | creation page | isolation on the host |

Critical path to a deployed assistant without N2: **about 9 to 13 weeks**, observation included. A
failed spike moves the milestones it gates ([section 8.1](#81-spikes)).

## 2. Ground rules

1. **The specification decides, the plan orders.** A detailed plan never settles a design question
   silently. A gap found while planning or coding becomes a pull request on the specification
   ([section 8.3](#83-open-points-to-settle-before-the-work-that-needs-them) lists the gaps known
   today).
2. **Branches follow `AGENTS.md`**: one topic per branch off `develop`, with its usual prefixes
   (`feat/`, `test/`, `docs/`), merged by pull request with the four `cargo` checks green.
3. **Shared code changes travel alone.** A change in `withnav-harness`, `withnav-provider`,
   `instinct-flow`, `withnav-client-api` or the workspace `Cargo.toml` is its own pull request,
   reviewed as a WithNav change, and passes the WithNav parity gate
   ([section 7.2](#72-g2-withnav-parity)). An engine lane never edits these crates.
4. **Library crates first, switch once.** The new crates grow beside the proof of concept without
   changing the running binary (M1, M2). The host switches to the engine in M3; the proof of concept
   is deleted in M4, **after** its safety tests and replay fixtures have been carried to the engine
   ([section 7.4](#74-what-parity-with-the-proof-of-concept-means)). Nothing runs both ways at once.
5. **A milestone closes on evidence**: its demonstration ran, and every contract row assigned to it
   has a test that **ran and passed** ([section 6.3](#63-the-contract-matrix-v1)).
6. **Generated code never runs in the engine process**, from the first commit: N1 arrives with its
   worker process, N2 with its launcher, never as a temporary in-process shortcut.
7. **No definition becomes active without an approval in a release build.** Until the approval path
   exists (M4), tests install definitions through a loader compiled only with the engine's
   `test-support` feature. Validation refuses every step kind the engine cannot run yet, so the
   accepted language grows with the milestones and never runs ahead of them.
8. **No valuable credential before the vault.** Until M5 closes, model calls go to a fake provider
   or to a local endpoint that needs no key worth stealing. No paid model call is made before cost
   counting and the refusal of unpriced models exist (M3). The Telegram bot token is a service
   credential outside the vault by design, so a dedicated test bot may be used from M4.
9. **The schema grows by milestone and is squashed once.** Each work package ships the migration
   for its own tables. Because every database before M8 is disposable, migrations are squashed into
   one initial schema just before the first deployment; the migration-failure, newer-database and
   restore tests of zoom 2 are run again on that exact schema. From then on migrations are
   forward-only. *(plan default)*

## 3. Milestones in detail

For each milestone: its work packages (defined per zoom in [section 10](#10-one-section-per-zoom)),
its demonstration, and what it deliberately leaves out.

### M0 Ground and spikes

| Item | Content |
| --- | --- |
| Work packages | `Z9.1` to `Z9.3`, `V.1`, `V.3`, `V.5`, spikes `S1` to `S5` |
| Demonstration | the parity report of the assistant line against today's `develop`; a deliberately wrong dependency (the engine importing the harness) failing CI; spike reports; the virtual machine booting today's assistant with Thunderbird, an agent pairing a browser by reading the screen |
| Leaves out | any engine behaviour |

### M1 Headless engine

| Item | Content |
| --- | --- |
| Work packages | `Z1.1` to `Z1.6`, `Z2.1`, `Z2.2`, `Z2.5`, `Z3.1`, `Z3.2`, `Z4.1`, `Z5.1`, `Z6.1`, `Z6.2`, `Z7.1`, `Z9.4`, `V.2` |
| Demonstration | a test starts the engine as a real process on a temporary `engine.db`, admits events, runs a definition, sends `SIGKILL` after each commit and shows the state after restart: resumed, retried, or stopped with one incident, per effect class |
| Leaves out | personas, models, cards, every surface; definitions come from the test-only loader |

### M2 Tasks and personas

| Item | Content |
| --- | --- |
| Work packages | `Z1.7`, `Z1.8`, `Z3.6`, `Z4.2` to `Z4.4`, `Z6.3`, `Z7.7`, `Z9.5`, `Z9.6` |
| Demonstration | scripted model sessions over the real harness: a task delivered once; a synchronous workflow call kept open through a card; the session killed mid-call and the result attached to the task; a lock expiry leading to *blocked: interrupted*; a revoked right refusing the next call; the parity report of the tool gate seam |
| Leaves out | real models, Telegram, the web app; cards are answered by a test surface; `llm` and `agent` steps and their sessions come in M6 |

### M3 Mail to kanban

| Item | Content |
| --- | --- |
| Work packages | `Z1.9`, `Z4.5`, `Z7.2` to `Z7.5`, `Z9.7`, `Z10.1`, `Z10.2`, `Z10.6`, `Z10.8`, `Z10.9`, `V.4` |
| Demonstration | first full run in the virtual machine, on a `test-support` build: an invoice mail, then its receipt, seen in the web kanban and the run history; a suspicious mail set aside and dismissed; Thunderbird restarted between two polls; a source that cannot be checked shown as such; the engine killed during a mail batch |
| Leaves out | cards, Telegram, conversations, any approval path (ground rule 7); reminders for the invoice's due date (M7); real models (ground rule 8) |

### M4 Approval on two surfaces

| Item | Content |
| --- | --- |
| Work packages | `Z3.3`, `Z4.6`, `Z6.4`, `Z9.8`, `Z10.3` to `Z10.5`, `Z10.10` |
| Demonstration | in the virtual machine, on a release build: the mail input, its event kind and the two invoice workflows imported, each approved by a card showing its rights; a receipt matching two invoices asks "which one?"; one card answered on each surface, a second answer refused; the engine killed while an outbox row is *sending*, nothing resent, one incident; a short run against a real Telegram test group |
| Leaves out | modifying a definition (creation only), so no editing from the web app until M6; secrets; schedules |

### M5 Secrets, real models, sandboxed code

| Item | Content |
| --- | --- |
| Work packages | `Z1.10`, `Z5.2`, `Z5.3`, `Z6.5`, `Z6.7`, `Z9.9`, `Z10.7` |
| Demonstration | a provider key typed on the entry page; the first real model call; the known key searched in every store, log, trace and backup and found nowhere; a start without the vault key pausing model calls and telling the owner; a transform step breaching each limit; an N1 worker killed while another run progresses |
| Leaves out | the coordinator's tools; temporary rights |

### M6 The owner changes the system

| Item | Content |
| --- | --- |
| Work packages | `Z1.11`, `Z3.4`, `Z3.5`, `Z3.7` to `Z3.9`, `Z6.6`, `Z9.10`, `Z10.11` |
| Demonstration | stories 2, 3, 4 and 6 of the product specification played by the owner in the virtual machine: a workflow described in words, simulated, approved from its diff, drained and activated; a draft edited after its card was sent withdraws the card; a rollback creates a new version; a persona created with its topic |
| Leaves out | schedules, inputs over HTTP, backups |

### M7 Runs unattended

| Item | Content |
| --- | --- |
| Work packages | `Z1.12`, `Z2.3`, `Z2.4`, `Z4.7`, `Z4.8`, `Z7.6`, `Z7.8`, `Z9.11`, `Z10.12`, `Z10.13` |
| Demonstration | in the virtual machine built from the NixOS module: the clock moved across a missed digest and a daylight-saving change; a persona exceeding its budget paused and the owner told once; a stuck run giving one incident; a new input connected by asking the coordinator, then `curl` posting a signed event to it; a backup taken before a send restored, nothing resent; disk below the floor stopping admission |
| Leaves out | N2 |

### M8 First real deployment

| Item | Content |
| --- | --- |
| Work packages | `V.6`, the migration squash of ground rule 9, the deployment of the NixOS module on the host |
| Demonstration | the assistant on the owner's host, real mailbox, real Telegram group; no extension can run and the isolation status says why; seven days observed with the checks of [section 7.5](#75-g4-host-gate) |
| Leaves out | N2 |

### M9 N2 extensions

| Item | Content |
| --- | --- |
| Work packages | `Z8.1` to `Z8.10` |
| Demonstration | on the owner's host: probe passed for the current fingerprint; a tracking extension (read) and a homelab extension (write) written by the coordinator, tested by the owner's gesture, approved in the web app; killing the engine during an invocation leaves no process behind |
| Leaves out | third-party packages, long-lived extension processes, local persona programs (all out of the first version by owner decision) |

**Order of M8 and M9.** The plan deploys without N2 first: ADR 0017 keeps N2 disabled until it is
verified on the host, and real use finds problems no test does. This is an explicitly partial
deployment; its gate proves that no extension can execute. If the owner prefers to wait for N2, M8
and M9 swap and nothing else changes. *(owner decision, section 8.3)*

## 4. Dependencies

The "Depends on" columns of [section 10](#10-one-section-per-zoom) are the source of truth. The four
graphs below were generated from them when this plan was written; at the same time a script checked
that the dependencies have no cycle and that no work package belongs to an earlier milestone than
something it depends on. `V.1` puts that check in CI, so the detailed plans cannot drift from it.

How to read them: an arrow means "must be merged before". Arrows implied by others are not drawn.
Hexagons are spikes. A rounded node is a work package of another milestone, drawn only as the
origin of an arrow.

**M0 to M2: ground, headless engine, tasks and personas**

```mermaid
flowchart LR
    subgraph M0["M0 Ground and spikes"]
        direction TB
        Z9_1["Z9.1<br/>WithNav baseline"]
        Z9_2["Z9.2<br/>Landing the assistant<br/>line"]
        Z9_3["Z9.3<br/>Crates and boundary<br/>checks"]
        V_1["V.1<br/>Contract matrix"]
        V_5["V.5<br/>Parity command"]
        V_3["V.3<br/>Virtual machine"]
        S1{{"S1 N0 / N1 trial"}}
        S2{{"S2 N2 isolation trial"}}
        S3{{"S3 Harness seam checks"}}
        S4{{"S4 Virtual machine rig"}}
        S5{{"S5 Mail sending"}}
    end
    subgraph M1["M1 Headless engine"]
        direction TB
        Z1_1["Z1.1<br/>Run and effect rules"]
        Z1_2["Z1.2<br/>Admission"]
        Z1_3["Z1.3<br/>Workers"]
        Z1_4["Z1.4<br/>Effects"]
        Z1_5["Z1.5<br/>Programmed steps"]
        Z1_6["Z1.6<br/>Failure streak,<br/>history, measurements"]
        Z2_1["Z2.1<br/>Writer and connections"]
        Z2_2["Z2.2<br/>Core schema"]
        Z2_5["Z2.5<br/>Disk floor"]
        Z3_1["Z3.1<br/>Format and hash"]
        Z3_2["Z3.2<br/>Validation"]
        Z4_1["Z4.1<br/>Task model"]
        Z5_1["Z5.1<br/>N0"]
        Z6_1["Z6.1<br/>Guard decision"]
        Z6_2["Z6.2<br/>Guard transaction"]
        Z7_1["Z7.1<br/>Envelope"]
        Z9_4["Z9.4<br/>Ports for the headless<br/>engine"]
        V_2["V.2<br/>Engine test kit"]
    end
    subgraph M2["M2 Tasks and personas"]
        direction TB
        Z1_7["Z1.7<br/>Calls"]
        Z1_8["Z1.8<br/>Waits and the card<br/>record"]
        Z3_6["Z3.6<br/>Persona definitions"]
        Z4_2["Z4.2<br/>Waiting tasks"]
        Z4_3["Z4.3<br/>Dispatcher"]
        Z4_4["Z4.4<br/>Locks and finishing,<br/>engine side"]
        Z6_3["Z6.3<br/>Tool gate policy"]
        Z7_7["Z7.7<br/>Time rules"]
        Z9_5["Z9.5<br/>Tool gate seam"]
        Z9_6["Z9.6<br/>Personas over the<br/>harness"]
    end
    Z9_3 --> Z1_1
    Z1_1 --> Z1_2
    Z2_2 --> Z1_2
    Z3_1 --> Z1_2
    Z7_1 --> Z1_2
    Z1_2 --> Z1_3
    Z9_4 --> Z1_3
    Z1_3 --> Z1_4
    Z2_5 --> Z1_4
    Z4_1 --> Z1_4
    Z6_2 --> Z1_4
    Z1_3 --> Z1_5
    Z3_2 --> Z1_5
    Z4_1 --> Z1_5
    Z1_4 --> Z1_6
    Z1_4 --> Z1_7
    Z1_7 --> Z1_8
    Z7_7 --> Z1_8
    Z9_3 --> Z2_1
    Z2_1 --> Z2_2
    Z2_1 --> Z2_5
    Z9_3 --> Z3_1
    Z5_1 --> Z3_2
    Z3_1 --> Z3_6
    Z6_2 --> Z3_6
    Z1_1 --> Z4_1
    Z2_2 --> Z4_1
    Z1_5 --> Z4_2
    Z1_4 --> Z4_3
    Z4_3 --> Z4_4
    S1 --> Z5_1
    Z3_1 --> Z5_1
    Z9_3 --> Z6_1
    Z2_2 --> Z6_2
    Z6_1 --> Z6_2
    Z6_2 --> Z6_3
    Z9_5 --> Z6_3
    Z9_3 --> Z7_1
    Z9_3 --> Z7_7
    Z9_1 --> Z9_2
    Z9_2 --> Z9_3
    Z9_3 --> Z9_4
    S3 --> Z9_5
    Z9_2 --> Z9_5
    Z1_8 --> Z9_6
    Z3_6 --> Z9_6
    Z4_4 --> Z9_6
    Z6_3 --> Z9_6
    Z9_1 --> V_5
    S4 --> V_3
    Z9_4 --> V_2
```

**M3 and M4: mail to kanban, approval on two surfaces**

```mermaid
flowchart LR
    V_3(["M0: V.3<br/>Virtual machine"])
    Z1_2(["M1: Z1.2<br/>Admission"])
    Z1_4(["M1: Z1.4<br/>Effects"])
    Z2_2(["M1: Z2.2<br/>Core schema"])
    Z3_2(["M1: Z3.2<br/>Validation"])
    Z1_8(["M2: Z1.8<br/>Waits and the card<br/>record"])
    Z3_6(["M2: Z3.6<br/>Persona definitions"])
    Z4_4(["M2: Z4.4<br/>Locks and finishing,<br/>engine side"])
    Z9_6(["M2: Z9.6<br/>Personas over the<br/>harness"])
    subgraph M3["M3 Mail to kanban"]
        direction TB
        Z1_9["Z1.9<br/>Decision and model<br/>steps"]
        Z4_5["Z4.5<br/>Cost and limits"]
        Z7_2["Z7.2<br/>Mail connector and<br/>source health"]
        Z7_3["Z7.3<br/>Injection filter and<br/>extraction"]
        Z7_4["Z7.4<br/>Typed web bodies"]
        Z7_5["Z7.5<br/>Change log and stream"]
        Z9_7["Z9.7<br/>Host on the engine"]
        Z10_1["Z10.1<br/>Web API frame"]
        Z10_2["Z10.2<br/>Routes: tasks, runs,<br/>inputs"]
        Z10_6["Z10.6<br/>Settings, first part"]
        Z10_9["Z10.9<br/>Rejected mail"]
        Z10_8["Z10.8<br/>Screens: kanban, runs,<br/>inputs, rejected mail"]
        V_4["V.4<br/>Scenarios"]
    end
    subgraph M4["M4 Approval on two surfaces"]
        direction TB
        Z3_3["Z3.3<br/>Creation with a card"]
        Z4_6["Z4.6<br/>Pause notices"]
        Z6_4["Z6.4<br/>Owner identity and<br/>exposure"]
        Z9_8["Z9.8<br/>Deletion of the proof<br/>of concept"]
        Z10_4["Z10.4<br/>Telegram gateway on<br/>the engine"]
        Z10_3["Z10.3<br/>Cards on both surfaces"]
        Z10_5["Z10.5<br/>Conversations"]
        Z10_10["Z10.10<br/>Screens: cards,<br/>conversation"]
    end
    Z4_5 --> Z1_9
    Z1_8 --> Z3_3
    Z3_2 --> Z3_3
    Z3_6 --> Z3_3
    Z10_6 --> Z4_5
    Z9_6 --> Z4_5
    Z10_4 --> Z4_6
    Z4_5 --> Z4_6
    Z1_8 --> Z6_4
    Z10_1 --> Z6_4
    Z1_2 --> Z7_2
    Z7_2 --> Z7_3
    Z9_6 --> Z7_3
    Z10_1 --> Z7_4
    Z10_1 --> Z7_5
    Z10_2 --> Z9_7
    Z7_3 --> Z9_7
    Z7_5 --> Z9_7
    Z10_3 --> Z9_8
    Z10_5 --> Z9_8
    Z1_4 --> Z10_1
    Z10_1 --> Z10_2
    Z4_4 --> Z10_2
    Z7_2 --> Z10_2
    Z2_2 --> Z10_6
    Z10_1 --> Z10_9
    Z7_3 --> Z10_9
    Z10_2 --> Z10_8
    Z10_9 --> Z10_8
    Z7_4 --> Z10_8
    Z9_7 --> Z10_4
    Z10_4 --> Z10_3
    Z3_3 --> Z10_3
    Z6_4 --> Z10_3
    Z10_4 --> Z10_5
    Z10_3 --> Z10_10
    Z10_5 --> Z10_10
    V_3 --> V_4
    Z9_7 --> V_4
```

**M5 to M8: secrets and code, owner changes, unattended, deployment**

```mermaid
flowchart LR
    S1{{"S1 N0 / N1 trial"}}
    S3{{"S3 Harness seam checks"}}
    Z9_3(["M0: Z9.3<br/>Crates and boundary<br/>checks"])
    Z1_2(["M1: Z1.2<br/>Admission"])
    Z1_6(["M1: Z1.6<br/>Failure streak,<br/>history, measurements"])
    Z2_2(["M1: Z2.2<br/>Core schema"])
    Z3_2(["M1: Z3.2<br/>Validation"])
    Z7_7(["M2: Z7.7<br/>Time rules"])
    Z9_6(["M2: Z9.6<br/>Personas over the<br/>harness"])
    V_4(["M3: V.4<br/>Scenarios"])
    Z1_9(["M3: Z1.9<br/>Decision and model<br/>steps"])
    Z10_6(["M3: Z10.6<br/>Settings, first part"])
    Z4_5(["M3: Z4.5<br/>Cost and limits"])
    Z10_10(["M4: Z10.10<br/>Screens: cards,<br/>conversation"])
    Z10_4(["M4: Z10.4<br/>Telegram gateway on<br/>the engine"])
    Z10_5(["M4: Z10.5<br/>Conversations"])
    Z3_3(["M4: Z3.3<br/>Creation with a card"])
    Z4_6(["M4: Z4.6<br/>Pause notices"])
    subgraph M5["M5 Secrets, real models, sandboxed code"]
        direction TB
        Z1_10["Z1.10<br/>Transform step"]
        Z5_2["Z5.2<br/>N1 worker pool"]
        Z5_3["Z5.3<br/>N1 examples"]
        Z6_5["Z6.5<br/>Vault and masking"]
        Z6_7["Z6.7<br/>Secret entry token"]
        Z9_9["Z9.9<br/>Provider credential<br/>seam"]
        Z10_7["Z10.7<br/>Secret entry page"]
    end
    subgraph M6["M6 Owner changes the system"]
        direction TB
        Z1_11["Z1.11<br/>Steps with sessions"]
        Z3_4["Z3.4<br/>Modification"]
        Z3_5["Z3.5<br/>Diff"]
        Z3_7["Z3.7<br/>Simulation"]
        Z3_8["Z3.8<br/>Coordinator's<br/>structural tools"]
        Z3_9["Z3.9<br/>Export and import"]
        Z6_6["Z6.6<br/>Temporary rights and<br/>revocation"]
        Z9_10["Z9.10<br/>Step sessions"]
        Z10_11["Z10.11<br/>Routes and screens:<br/>workflows,<br/>simulations, personas,<br/>rights"]
    end
    subgraph M7["M7 Runs unattended"]
        direction TB
        Z1_12["Z1.12<br/>Schedule step"]
        Z2_3["Z2.3<br/>Purge"]
        Z2_4["Z2.4<br/>Backup and restore"]
        Z4_7["Z4.7<br/>Suggestions and<br/>reminders"]
        Z4_8["Z4.8<br/>Watchdog and incident<br/>tools"]
        Z7_8["Z7.8<br/>Clock and schedules"]
        Z7_6["Z7.6<br/>Input API"]
        Z9_11["Z9.11<br/>NixOS module"]
        Z10_12["Z10.12<br/>Settings, second part"]
        Z10_13["Z10.13<br/>Digest"]
    end
    subgraph M8["M8 First real deployment"]
        direction TB
        V_6["V.6<br/>First deployment"]
    end
    Z5_3 --> Z1_10
    Z9_10 --> Z1_11
    Z7_8 --> Z1_12
    Z9_10 --> Z2_3
    Z2_2 --> Z2_4
    Z3_3 --> Z3_4
    Z3_4 --> Z3_5
    Z3_4 --> Z3_7
    Z4_5 --> Z3_7
    Z3_4 --> Z3_8
    Z9_6 --> Z3_8
    Z3_4 --> Z3_9
    Z10_4 --> Z4_7
    Z7_8 --> Z4_7
    Z1_6 --> Z4_8
    Z3_4 --> Z4_8
    Z4_6 --> Z4_8
    S1 --> Z5_2
    Z9_3 --> Z5_2
    Z3_2 --> Z5_3
    Z5_2 --> Z5_3
    Z2_2 --> Z6_5
    Z6_5 --> Z6_7
    Z3_4 --> Z6_6
    Z1_2 --> Z7_8
    Z7_7 --> Z7_8
    Z3_8 --> Z7_6
    Z6_5 --> Z7_6
    S3 --> Z9_9
    Z6_5 --> Z9_9
    Z9_6 --> Z9_10
    Z2_4 --> Z9_11
    Z10_5 --> Z10_7
    Z6_7 --> Z10_7
    Z3_5 --> Z10_11
    Z3_7 --> Z10_11
    Z3_8 --> Z10_11
    Z6_6 --> Z10_11
    Z10_10 --> Z10_12
    Z10_6 --> Z10_12
    Z1_9 --> Z10_13
    Z4_7 --> Z10_13
    V_4 --> V_6
    Z9_11 --> V_6
```

**M9: N2 extensions**

```mermaid
flowchart LR
    S2{{"S2 N2 isolation trial"}}
    Z1_4(["M1: Z1.4<br/>Effects"])
    Z3_1(["M1: Z3.1<br/>Format and hash"])
    Z10_3(["M4: Z10.3<br/>Cards on both surfaces"])
    Z6_5(["M5: Z6.5<br/>Vault and masking"])
    Z10_11(["M6: Z10.11<br/>Routes and screens:<br/>workflows,<br/>simulations, personas,<br/>rights"])
    Z2_4(["M7: Z2.4<br/>Backup and restore"])
    Z7_8(["M7: Z7.8<br/>Clock and schedules"])
    Z9_11(["M7: Z9.11<br/>NixOS module"])
    subgraph M9["M9 N2 extensions"]
        direction TB
        Z8_1["Z8.1<br/>Format"]
        Z8_5["Z8.5<br/>SDK and probe<br/>extension"]
        Z8_2["Z8.2<br/>Launcher"]
        Z8_3["Z8.3<br/>Broker"]
        Z8_4["Z8.4<br/>Outside requests"]
        Z8_6["Z8.6<br/>Probe gate"]
        Z8_9["Z8.9<br/>Launcher deployment"]
        Z8_7["Z8.7<br/>Sources"]
        Z8_8["Z8.8<br/>Creation page"]
        Z8_10["Z8.10<br/>Upgrades and restore"]
    end
    Z3_1 --> Z8_1
    Z8_1 --> Z8_5
    S2 --> Z8_2
    Z8_1 --> Z8_2
    Z1_4 --> Z8_3
    Z8_1 --> Z8_3
    Z10_3 --> Z8_4
    Z6_5 --> Z8_4
    Z8_2 --> Z8_4
    Z8_3 --> Z8_4
    Z8_2 --> Z8_6
    Z8_5 --> Z8_6
    Z8_2 --> Z8_9
    Z9_11 --> Z8_9
    Z7_8 --> Z8_7
    Z8_4 --> Z8_7
    Z10_11 --> Z8_8
    Z8_6 --> Z8_8
    Z2_4 --> Z8_10
    Z8_8 --> Z8_10
```

What the graphs say in words:

- **Two things block everything**: WithNav's baseline and the landing of the assistant line
  (`Z9.1`, `Z9.2`), and the N0 trial (`S1`), because conditions are in every definition and
  validation needs them.
- **The tool gate seam (`Z9.5`) blocks only personas**, not the engine: M1 does not wait for it.
- **Surfaces wait for effects and the guard**, because the Telegram outbox row *is* the effect
  record and a card answer is a guarded transaction.
- **M8 needs every work package of M1 to M7**; the graph draws only the last ones.
- **N2 is built before it is enabled**: its code can be tested with a fake launcher and a fake
  broker, but the creation page's tests and every real invocation wait for a passing probe on the
  owner's host.

## 5. What runs in parallel

### 5.1 Lanes per milestone

Each lane is one git worktree on one branch. Three to four writer lanes at once is the practical
limit: every lane ends in the same review queue.

| Milestone | Lane | Branch | Write scope |
| --- | --- | --- | --- |
| M0 | baseline | `test/withnav-baseline` | recordings and fixtures of WithNav's tests, written on `develop` |
| M0 | landing | one branch per separated change | as each change needs; no two at once on the same files |
| M0 | scaffold (after landing) | `feat/assistant-scaffold` | new crate manifests, `scripts/ci/`, `.github/workflows/ci.yml` |
| M0 | spikes | none (throwaway, outside the repository) | reports, not kept in the repository |
| M0 | rig | `test/assistant-vm-rig` | `nix/vm/`, `tests/vm/` |
| M1 | rules | `feat/assistant-core-rules` | `crates/assistant-core/src/` except `n0/`; `crates/assistant-api/src/input/` |
| M1 | expressions | `feat/assistant-n0` | `crates/assistant-core/src/n0/` |
| M1 | store | `feat/assistant-store` | `crates/assistant-engine/src/store/` |
| M1 | runtime (after the three above) | `feat/assistant-runtime` | the rest of `crates/assistant-engine/src/` |
| M2 | seam | `feat/harness-tool-gate` | `crates/withnav-harness/` |
| M2 | kanban | `feat/assistant-kanban` | engine `kanban/` |
| M2 | personas (after seam and kanban) | `feat/assistant-personas` | host `personas/`, `models.rs` |
| M3 | web API | `feat/assistant-web-api` | host `web/`, `crates/assistant-api/src/web/` |
| M3 | mail | `feat/assistant-mail` | host `mail/` |
| M3 | screens | `feat/assistant-web-screens` | `crates/assistant/web/src/` |
| M4 | cards | `feat/assistant-cards` | engine `cards/`, `lifecycle/` (creation), host `web/cards` |
| M4 | Telegram | `feat/assistant-telegram` | host `telegram/` |
| M5 | secrets | `feat/assistant-vault` | engine `vault/`, core `masking/`, host secret entry routes |
| M5 | N1 | `feat/assistant-n1` | `crates/assistant-n1-worker/`, engine `n1/` |
| M5 | seam | `feat/harness-credential-source` | `crates/withnav-harness/`, `crates/withnav-provider/` |
| M6 | definitions | `feat/assistant-definitions` | core `definitions/`, engine `lifecycle/`, `simulation/` |
| M6 | steps | `feat/assistant-step-sessions` | host `personas/steps`, engine step executors for `llm` and `agent` |
| M7 | time | `feat/assistant-clock` | engine `scheduler/` |
| M7 | inputs | `feat/assistant-input-api` | host `web/input/`, engine source credentials |
| M7 | operations | `feat/assistant-maintenance` | engine `store/maintenance/`, `nix/` |
| M9 | format | `feat/assistant-extension-format` | core `extension/`, `crates/assistant-api/src/extension/`, the Python SDK |
| M9 | launcher | `feat/assistant-launcher` | `crates/assistant-launcher/` |
| M9 | broker | `feat/assistant-broker` | engine `broker/`, `egress/` |

Module names are indicative; the detailed plans fix them.

### 5.2 One integrator per milestone

Disjoint folders are not enough: some files are touched by every feature. Each milestone names **one
integrator lane**, the only writer of:

| Shared place | Why lanes would collide |
| --- | --- |
| module roots (`lib.rs`, `mod.rs`) and the step dispatch table | every new module and step kind registers there |
| the order of `store/` migrations | two lanes would take the next number |
| `Cargo.lock`, workspace `Cargo.toml`, `flake.nix` | every new dependency rewrites them |
| generated TypeScript and OpenAPI | regenerated by any change in `assistant-api` |
| host `main.rs`, `wiring.rs` | every feature needs wiring |
| transactions that span two domains (an approval that activates a definition and derives grants; a delivery that charges usage) | their ownership is a design decision, not a file boundary |

Feature lanes add files in their own folders and hand the registration lines to the integrator, who
merges them in dependency order. `crates/withnav-harness` has no integrator: only the two seam lanes
write there, each as one pull request (ground rule 3).

### 5.3 Interfaces fixed before lanes start

Each milestone starts with one small pull request by its integrator that fixes the shared shapes,
with types and empty bodies. It also names, for each cross-domain transaction, the module that owns
it.

| Before | Fixed first |
| --- | --- |
| M1 | transition function signatures; the store's public functions for admission, claims and effects; the `Permit` type; the envelope; the ports M1 uses (actuator, decision and model calls, clock); migration numbers per zoom |
| M2 | the session ports; the tool gate trait in the harness; the schemas of persona-facing tools; the card record |
| M3 | the route table with its classes; list-item bodies; the change-log row |
| M4 | the card binding; the change record; the Telegram tables kept from today's code |
| M5 | the N1 frames; the vault's functions; the credential source trait |
| M6 | the definition schemas of every kind; the step-session port |
| M9 | the extension frames, the launcher messages, the operation description |

## 6. Test strategy

### 6.1 Five layers

| Layer | What it runs against | What only it can prove | Runs |
| --- | --- | --- | --- |
| **Unit** | pure functions of `assistant-core` | every transition, guard and validation rule over its whole input table; N0 against CPython | every pull request |
| **Engine integration** | the real engine on a temporary `engine.db`, fake ports, controlled clock, crash points and real process kills | atomicity and restart: what the state is after a kill at each commit | every pull request |
| **API** | the host's router in process, fake Telegram, fake Thunderbird extension, fake provider | wire shapes, status codes, credentials per route class, stream replay | every pull request |
| **Virtual machine** | the built binaries under systemd in a NixOS machine, real Thunderbird and browser | what the owner sees and does; behaviour across power cuts and clock changes | at each milestone gate from M3, on demand |
| **Owner's host** | the deployed services | isolation, credential delivery, backups, real Telegram and mailbox | M8 and M9 gates |

The first three follow existing practice: `tests/api.rs` already drives the router in process, the
gateway tests use fake HTTP servers, and the harness's `test-support` feature provides scripted
model streams and park points.

### 6.2 The engine test kit (`V.2`)

Written once in M1, used by every later milestone:

- **Crash points**: a named point after each commit, behind the engine's `test-support` feature
  (no-ops without it, like the harness's `session/test_points.rs`). A test stops the engine at a
  point, opens the same database again and asserts the state.
- **Process kills**: the same cases run against the engine started as a separate process and ended
  with `SIGKILL`, so durability is proven on a real process from M1, not first in the virtual
  machine.
- **Fake ports**: scripted persona sessions, a decision model with fixed answers and a call counter,
  a recording actuator with success, definite failure, timeout and "accepted then timed out" modes,
  a controlled clock.
- **Fake outside services**: Telegram Bot API, the Thunderbird extension's JSON-RPC, a model
  provider, a decision server reporting tokens. Each fake **records what it received**, so a test
  can count messages on the receiving side. The same fakes serve the API layer and the virtual
  machine.

### 6.3 The contract matrix (`V.1`)

The ten "Checks" tables hold 244 contract rows:

| Zoom | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 | 10 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Rows | 20 | 14 | 16 | 16 | 13 | 15 | 14 | 45 | 39 | 52 |

One file, `docs/architecture/assistant-plan/contracts.md`, lists every row with its zoom, its test
layer, the name of its test, and its milestone. Rules:

- **A row belongs to the first milestone where everything it exercises exists**, which is not
  always the milestone of its zoom's main work. Examples: "a card is answered and applied at most
  once" (zoom 1) is proven on the engine side in M2 and on both surfaces in M4; "a committed model
  result is never requested again" (zoom 1) in M3; the tool gate rows F1 to F7 and F9 (zoom 9) in
  M2, but F8, which is about `llm` and `agent` step sessions, in M6; "a verifiable mail is resent
  only on confirmed not sent" only if `S5` shows the connector can verify.
- **CI reads test results, not test names.** A row counts as proven when its named test was executed
  and passed in the CI run; a test that is ignored, filtered out or missing fails the check for
  every row due at a closed milestone.
- Rows of zoom 9 marked *build* are listed with the CI step that enforces them.
- The same script checks the dependency tables of section 10 (no cycle, no package earlier than its
  prerequisites).

### 6.4 Tests per milestone

| Milestone | Unit | Engine integration | API | Virtual machine and host |
| --- | --- | --- | --- | --- |
| M0 | none | none | none | rig proven on today's assistant; N2 isolation trial on the host (throwaway) |
| M1 | transitions, guard decision, canonical form and hash, validation rules, N0 differential test | zoom 1 rows that need no card, model or persona, on the real schema; zoom 2 rows on connections, claims, constraints and the disk floor; process kills | none | none |
| M2 | task transitions per actor, gate decision, card deadline arithmetic | delivery once, reservation recovery, lock fencing, calls and request ids, card answered once | harness tests of the tool gate (F1 to F7, F9); host tests over every composition | none |
| M3 | cost arithmetic | mail batch atomicity, dispositions, source health, committed model results | route classes and error codes, stream replay and resync, generated types drift | mail to kanban; suspicious mail; Thunderbird restart; kill during a batch |
| M4 | card binding, Telegram formatting and splitting | approval transaction, outbox as effect record, doubt | card answers on both surfaces, owner-only routes, conversations | import and approve; one card, two surfaces; kill during a send; real Telegram smoke |
| M5 | masking forms, encryption binding | vault rotation, missing and wrong key, N1 limits and worker death | secret entry routes | secret entry; secret scan of every artifact; first real model call |
| M6 | diff by step id, every validation rule with its counter-example | approval and draining, simulation isolation, step sessions (F8), caller revalidation | drafts, simulations, estimate changed | owner creates, simulates, approves, rolls back; persona with topic |
| M7 | schedule arithmetic, budget boundaries across clock changes | purge, backup and restore, watchdog, catch-up | input API acknowledgement table, HMAC, settings writes | clock jumps, power cut, restore drill, digest, new input |
| M8 | none new | migration tests on the squashed schema | none new | full acceptance run on the release candidate; host checks; seven-day observation |
| M9 | bundle format, network rules, operation description | broker with a fake launcher: latch, limits, staged writes, doubt per class | extension proposal routes | creation page in the machine; probe, lease lapse and real limits on the host |

### 6.5 Real tests in a virtual machine driven by computer use

**Why.** The lower layers prove the engine against fakes. They cannot prove that the owner can pair
his phone, read a diff and press the right button, or that the service survives a power cut with a
real Thunderbird beside it. Nothing of this kind exists in the repository today; the rig is new work
(`S4`, `V.3`, `V.4`).

**The machine.** A NixOS virtual machine defined in the repository's flake, run with QEMU and KVM on
the workstation:

- the assistant binaries as systemd services (a plain unit until M7, then the real NixOS module, so
  the module is itself under test);
- a desktop session with a browser and Thunderbird; the Thunderbird extension and a prepared profile
  are **pinned and packaged** in the flake, and a local mail server holds a test mailbox that a
  fixture script fills;
- the fakes of the test kit as services, for repeatable runs;
- **time under control**: guest time synchronisation is disabled; scenarios move the wall clock and
  say whether the monotonic clock moved too (a clock jump and a suspend are different cases);
- a **real mode** for short smoke runs only: a dedicated Telegram test bot and group from M4, a real
  provider from M5, with credentials kept apart from the owner's and evidence redacted before it is
  stored.

**Two drivers, two jobs.**

| Driver | Does | Example |
| --- | --- | --- |
| A script (the NixOS test driver, plus a browser automation that reads the page) | everything a machine can do exactly: start, wait for a unit, kill a process, cut power, move the clock, drop a mail in the mailbox, query `engine.db` and the web API, read the text a page displays | "kill the engine while the outbox row is *sending*, restart, read the row: it must be *ambiguous*" |
| An agent using computer use on the machine's screen | what the owner does with his eyes and hands | "open the pairing link, find the card for workflow Receipt, say what it will be allowed to do, press Approve" |

**Three kinds of evidence decide a step; the agent's reading is never one of them.**

| Evidence | Proves | Read by |
| --- | --- | --- |
| Engine state (a web API read or an SQL query) | the engine accepted what was done | script |
| What the surface displayed (the page's text, the fake Telegram's received messages) | the owner was shown the right content: the diff on the card is the diff of the proposed version, not merely "a diff" | script |
| What the outside received (the fake Telegram's message count, the mail server's sent folder) | exactly one message left, not zero, not two | script |

The agent performs the gesture and reports what it saw. Its report is kept and compared with the
three: a mismatch (the agent says "Approved" while the card is pending, or cannot find a button the
page contains) is a finding about the screen. A model misreading a screenshot can therefore cause a
false alarm, never a false pass.

**Scenarios** are files under `tests/vm/scenarios/`, one per owner story, in a fixed shape: starting
state, steps (gesture, expected display, state query, outside record), evidence to keep. A run
produces a folder with a verdict table, screenshots, API snapshots, a copy of `engine.db` and the
service journal.

| Scenario | First needed | Product stories |
| --- | --- | --- |
| Pair a browser from the command-line link | M0 (today's code), M3 | groundwork for 6 |
| Invoice then receipt, seen in the kanban and the run history | M3 | 5, 9, 14 |
| Suspicious mail set aside; source that cannot be checked | M3 | 8, 12 |
| Import and approve; one card, two surfaces, one answer | M4 | 6 |
| Kill during a Telegram send | M4 | 11 |
| Enter a secret on the one-time page | M5 | 7 |
| Create, simulate, approve, roll back a workflow | M6 | 2, 3 |
| Create a persona with its topic | M6 | 4 |
| Connect a new input by asking the coordinator | M7 | 1 |
| Missed digest, quiet hours, clock change | M7 | 10 |
| Settings without editing files | M7 | 15 |
| Restore a backup taken before a send | M7 | 11 |
| Extension created, tested, approved, called | M9 (screens in the machine, isolation on the host) | 13 |

**Limits, stated.** Computer-use runs are slow and cost model calls, so they run at milestone gates
and on demand, never per pull request. The fake Telegram differs from the real one; the real-mode
smoke run exists to catch that. The virtual machine does not prove N2 isolation: the fingerprint of
zoom 8 is the owner's host, and only a probe there counts.

## 7. Verification gates

```mermaid
flowchart LR
    pr["Pull request"] --> g1{"G1 Repository checks"}
    g1 -- "touches shared crates" --> g2{"G2 WithNav parity"}
    g1 -- "assistant only" --> merge["Merged in develop"]
    g2 --> merge
    merge --> more{"Milestone scope<br/>complete?"}
    more -- no --> pr
    more -- yes --> g3{"G3 Milestone gate:<br/>contract rows + scenarios"}
    g3 --> closed["Milestone closed"]
    closed --> g4{"G4 Host gate<br/>(M8, M9 only)"}
    g4 --> live["In use on the owner's host"]
```

### 7.1 G1: repository checks (every pull request)

The list of `AGENTS.md`: `cargo build --workspace --bins`, `cargo test --workspace --features
test-support`, `cargo clippy --workspace --all-targets --features test-support -- -D warnings`,
`cargo fmt --check`, and `npm run compile` in `vscode-withnav/` when the extension changed. Added by
`Z9.3`:

- the boundary script over `cargo tree` and `cargo metadata` (zoom 9 checks A1 to A3, C1 to C3);
- the feature comparison for WithNav built alone and in the workspace (B1);
- the engine's `clippy.toml` refusing `rusqlite` types outside `store/` (D1);
- the assistant web app's `typecheck` and `test` (today CI runs these for `webui/` only);
- regeneration of TypeScript and OpenAPI with failure on a difference (W3), from M3;
- the Windows job staying green with the Linux-only crates stubbed (W1);
- the contract matrix check of section 6.3.

### 7.2 G2: WithNav parity

"WithNav behaviour unchanged" is a product requirement
([product specification, section 12](../assistant-engine.md#12-technical-specification-workstreams)).
It is checked against a baseline taken **before** the change, never assumed.

**The baseline (`Z9.1`)** is recorded on `develop` as it is today, where WithNav's session code
still lives in the root crate. Because the root library re-exports every harness module under its
old path, the same fixtures run before and after the move.

| Recorded | How |
| --- | --- |
| Order of events of the agent loop, the permission decision and the bus | full-order recordings added to the existing loop, permission and bus tests, which assert events today but keep no full recording; the workspace already uses `insta` for the terminal client |
| Command line, HTTP and SSE | scripted-model sessions through `nav` and its server, outputs recorded |
| Session resume and permission answers across a restart | recorded session files resumed |
| Provider selection and authentication | fake provider recording the headers it received |
| Clients | the terminal client's existing snapshots; the editor extension's tests |
| Release contents | the list of files in the Linux, Windows and VSIX packages (the release builds `--bin nav` only; no assistant binary may appear) |

**Case (a): landing the assistant line (`Z9.2`).** A reading on 2026-12-08 shows that the line is
not only a move of code: its `CHANGELOG.md` gained "Unreleased" entries that change WithNav's
behaviour (how watchdogs judge a stuck agent, the goal check, compaction, the size of permission
history). A recording taken after the merge could not see those. The line therefore lands as
separate reviewed changes:

1. the move of session code into `crates/withnav-harness`, which must reproduce the baseline
   exactly;
2. each intentional change of WithNav's behaviour, as its own topic with its changelog entry and
   its own review, each one updating the baseline deliberately;
3. the proof-of-concept `assistant` crate, which touches no WithNav code.

**Case (b): each harness seam (`Z9.5`, `Z9.9`).** Two proofs, both required:

| Proof | Tool gate | Provider credential source |
| --- | --- | --- |
| Off, nothing moves | every baseline recording identical with the gate absent (zoom 9 check F9); the pin of every field of `HostComposition::withnav()` extended with the new field at its "off" value | provider selection and authentication recordings identical with the source absent |
| On, it does its job | F1 to F7 at the four consultation points (F8 in M6) | H1 and H2: the key appears only in the transport's outgoing authentication header |

Also required for both cases: `cargo check --workspace --release` and the `test-support` release
check (no test seam in a release build), the Windows job, the boundary script and feature
comparison. The WithNav acceptance self-test on the built `nav` and the absence of a needed
changelog entry are run as additional signals; they do not replace the recordings.

### 7.3 G3: milestone gate

A milestone closes when:

1. every contract row assigned to it ran and passed on `develop` (section 6.3);
2. its scenarios (section 6.5) ran on the merged code, with their evidence folder kept;
3. its demonstration (section 3) was shown to the owner;
4. the codebase map (`ARCHITECTURE.md`) and the glossary (`CONTEXT.md`) describe what now exists;
5. no open point of section 8.3 that the milestone depends on is still open.

### 7.4 What parity with the proof of concept means

The proof of concept is deleted in M4. Before that, its test suite (about 166 tests) is sorted in
the zoom plans into: carried over as an engine or host test, already covered by a contract row, or
obsolete with the code it tested. Its replay fixtures (recorded facts used to test edits) are kept
as fixtures for M6's simulation. The properties that must exist as passing engine tests before the
deletion:

- only an authenticated owner action approves; an approval covers one exact version and applies
  once;
- a stale or invalid draft changes neither the active version nor any right;
- an ambiguous send is never resent after a crash; an effectful turn of uncertain outcome is not
  rerun;
- the mail cursor, the dispositions and the health checkpoint advance together (today written as
  one transaction but without a fault-injection test: the engine adds it);
- Telegram: owner, group and topic checks; a card token bound to one card and one answer; no silent
  rerouting;
- pairing codes are single-use; cookie, CSRF and origin checks hold;
- the assistant's directories never overlap WithNav's.

Between M4 and M6 the owner cannot edit a workflow from the web app, which the proof of concept
allowed. This is accepted because nothing is deployed before M8; keeping the old editor alive on the
new engine would be code written to be deleted.

### 7.5 G4: host gate

| Before | Checks on the owner's host |
| --- | --- |
| M8 | vault key delivered by systemd credentials, and a start without it tells the owner; nightly backup lands in the backed-up space without the key; restore drill; a known secret value searched in every store, log, trace and backup; real Telegram rights check; a real Thunderbird restart survived; **no extension can execute**: tool calls, polls, test runs and the creation page past its draft are refused, and the isolation status says N2 is unverified |
| During M8 | each day: no duplicate send, no run left `dispatching`, every incident told once, writer queue delay and WAL size within what M7 measured |
| M9 | the isolation probe passes for the current fingerprint; a lapsed lease kills every invocation; N2 goes back to disabled on a fingerprint change or a launcher restart until a new probe passes |

## 8. Spikes, risks and open points

### 8.1 Spikes

Each spike is throwaway work outside the repository, with thresholds fixed before it runs and a
written result. A spike that fails changes the plan as shown.

| Spike | Question | Method and threshold | Gates | If it fails |
| --- | --- | --- | --- | --- |
| **S1** N0 and N1 | Can a model write the typed Python subset reliably, can it be checked, does Monty run the transforms within limits? | the trial of [zoom 5, section 6](../assistant-tech/05-code-n0-n1.md#6-trial-before-the-choice-is-recorded): 27 of 30 conditions, 13 of 15 transforms, no false accept, every limit enforced | `Z5.1` (M1), `Z5.2` (M5); produces the ADR | **N0 part**: N0 switches to CEL; M1 slips by the trial's length. **N1 part**: the fallback is CPython, which may start only under the launcher after a passing probe on the owner's host (zoom 9, check J4). `Z5.2` then depends on `S2`, `Z8.2`, `Z8.9` and the host probe; until they pass, validation refuses `transform` steps, and the owner decides whether M8 ships without them or waits |
| **S2** N2 isolation | Does the sandbox profile hold on the owner's NixOS host, at acceptable start cost? | the trial of [zoom 8, section 6.3](../assistant-tech/08-n2-extensions.md#63-trial-before-an-adr): every probe contract, cold start p95 under 300 ms, review p95 under 2 s | `Z8.2` and later; produces the ADR | isolation: Wasm components become the lead and zoom 8 is revised; latency: long-lived processes for read tools are reopened. M1 to M8 are untouched **unless** `S1`'s N1 part also failed, in which case N1 waits with N2 |
| **S3** Harness seams | Are the assumptions of [zoom 9, section 5.6](../assistant-tech/09-software-architecture.md#56-points-to-verify-in-the-harness) true, and is each seam additive? | tests on the current harness, listed below | `Z9.5` (M2), `Z9.9` (M5) | the seam's design is revised in zoom 9 before any harness pull request |
| **S4** Virtual machine rig | Can a NixOS machine run the assistant with a real Thunderbird and a browser, under script and agent control? | all of: KVM available on the workstation; the packaged Thunderbird extension answers the connector, and again after a Thunderbird restart; a fixture mail dropped in the mailbox is listed by the connector; a power cut and a clock jump are applied and observed; the pairing scenario passes three times in a row with the script's evidence deciding | `V.3`, the M3 gate | the script driver alone still covers state and outside records. Gestures are then performed by a person following the scenario file, and the gate records that run as manual: the computer-use part of the strategy is reported as not delivered, not as passed |
| **S5** Mail sending | Can the Thunderbird connector send, and settle afterwards whether a mail was sent? | read the extension's interface; on a test account, check a found copy, a missing copy, a rewritten `Message-ID` and an unreadable Sent folder | whether mail sending is *verifiable* or stays *non-idempotent* (zoom 1, 6.2) | no change of plan: sending stays non-idempotent. Finding a sent copy proves "sent"; only a reliable negative would allow a retry, and without one a doubt stays *unknown* and is never resent |

What `S3` must establish, starting from what a reading of the code on 2026-12-08 shows (the
independent review confirmed these readings):

| Point | Read in the code | Still to prove by a test |
| --- | --- | --- |
| No generic deadline on native tools | `tools/mod.rs` awaits the tool directly; only MCP calls have `call_timeout_ms` | a synchronous workflow call held 50 minutes under a controlled clock |
| The root watchdog and a long call | interval from settings (`agent.watchdog_interval_secs`, zero disables); a "stuck" verdict stops at a boundary and counts in-flight calls | that verdict is not reached during a card wait, or the host's setting is what prevents it |
| Engine tools reinstalled on resume | `configure_session_actor` runs on the path shared by fresh and resumed actors | a resumed persona session really has its engine tools and its gate; the shared path alone does not prove it |
| One place to consult the gate at dispatch | `execute_call` has one production caller; the decided, control, yolo and resumed paths all reach it | the gate count equals the dispatch count on every path (check F1) |
| Sub-agents inherit the gate | one composition per service | a sub-agent's call is refused by the parent's gate |
| A cut turn leaves no partial assistant message | not established | kill a turn mid-stream and read the conversation store |
| Host-supplied provider key | not present: the service resolves the key itself from `auth.json` or the environment; the provider client accepts a key as an argument | a design for the smallest additive hook, with WithNav's path untouched |

### 8.2 Risks

| Risk | Consequence | Mitigation |
| --- | --- | --- |
| The assistant line carries WithNav behaviour changes mixed with the code move | parity cannot be shown; a regression reaches the released product unnoticed | baseline on today's `develop`; the line lands as separated changes (section 7.2) |
| Separating 188 commits costs more than planned | M0 slips, and everything behind it | inventory first (`Z9.2`'s first step); M0 is re-estimated on it; spikes and the rig do not wait for it |
| A harness seam changes WithNav | a regression in the released product | off-path recordings and on-path checks both required; one pull request per seam |
| The N0 checker costs more than planned | M1 slips | effort budget fixed before `S1`; CEL is the pre-agreed switch |
| Monty does not cover real transforms | N1 needs CPython, therefore the launcher and a passing host probe | `transform` steps refused until then; the owner decides at that branch (section 8.1) |
| Isolation cannot be verified on the host | no N2, and no CPython fallback for N1 | N2 is the last milestone and the product is usable without it; Wasm fallback |
| Lanes collide in shared files | merge conflicts, broken migrations | one integrator per milestone (section 5.2) |
| Thunderbird's interface is unstable (port and token per start, listing is not a snapshot) | missed or repeated mail | fake extension tests for each failure; real Thunderbird in the virtual machine; "couldn't check" instead of guessing |
| The fake Telegram hides a real behaviour | a doubt or a format error in production | real-mode smoke runs from M4; outbox states already proven by the current gateway |
| A computer-use agent misreads the screen | noise in the gates | script-read evidence decides; a misreading can raise a false alarm, never pass a step |
| The specification has gaps (8.3) | a lane invents a rule | ground rule 1; each detailed plan lists its gaps and who decides |
| Contract rows drift from the tests | a milestone closes with an unproven property | the matrix reads test results in CI |
| The single writer delays claim renewals | reclaimed runs, false doubts | writer queue delay measured from M1; load test with purge and backup in M7 |
| A test-only loader or a temporary credential path survives into a release | definitions active without approval; a key outside the vault | ground rules 7 and 8; the release check proves no test seam is compiled; M4 and M5 gates remove each exception |
| Review throughput, not writing, limits the pace | the ranges of section 1 are wrong | at most four writer lanes; ranges re-estimated at M0 and M3 on measured review time |
| The web app is built on the proof-of-concept API and a mock server | screens lag the API | generated types from M3; screens are their own lane |

### 8.3 Open points to settle before the work that needs them

| Open point | Where it comes from | Who | Needed before |
| --- | --- | --- | --- |
| How the assistant line is cut into separate changes, and which of its WithNav changes the owner wants released | this plan (`Z9.2`) | owner, with the zoom 9 plan | M0 closes |
| Deploy without N2 first (M8 before M9) | this plan | owner | M7 closes |
| N0 language and N1 runtime (ADR) | zoom 5, trial pending | `S1`, then owner | M1, M5 |
| Tool gate and provider credential seams | zoom 9, proposed and unverified | `S3` | M2, M5 |
| Active-time accounting and lock renewal while a synchronous call waits on a card | zooms 4 and 9 | `S3`, zoom 4 plan | M2 |
| How built-in definitions (the coordinator persona, the digest workflow) are installed and upgraded with a release, since every other definition needs a card | not stated in zoom 3 | specification amendment | M2 (coordinator), M7 (digest) |
| What a mail event carries (`mail.received@1` fields) and which code extracts them before admission; today's extraction is invoice-shaped | zoom 7, section 5; zoom 9, section 8 | specification amendment | M3 |
| Change-log retention (24 hours proposed) | zooms 2 and 10 | zoom 2 plan | M3 |
| Identity of the N1 runtime closure | zoom 9, section 3 | specification amendment | M5 |
| Revoke button without a card | zoom 6, section 7 | owner | M6 |
| `web_fetch` for personas: authorization and egress policy. Until settled the tool does not exist: it is absent from the allow-list | zoom 9, section 5.4 | specification amendment | whenever the owner wants the tool |
| Wait and resume contract for a persona calling an N2 tool directly; authorization of coordinator-mediated reads | zoom 8, section 10 | specification amendment | M9 |
| Coordinated backup and restore of extension bundles | zooms 8 and 9; ADR 0018 | specification amendment | M9 |
| N2 isolation (ADR) | zoom 8, probe pending | `S2`, then owner | M9 |
| Payments | out of scope of the product specification | owner, later | not in this plan |

## 9. Reuse and replacement

What happens to the code that exists. "Carried" means the logic and its tests move; "pattern" means
the idea is rebuilt in the new place without sharing the code.

| Today | Fate | Goes to | When |
| --- | --- | --- | --- |
| `workflow/runtime.rs`, `model.rs`, `definition.rs`, `bridge.rs`, `setup.rs` (fixed invoice step sequence) | replaced | engine workers and step executors; the journey becomes two definitions (new invoice, receipt) | no longer started from M3, deleted in M4 |
| `workflow/mandate.rs` (owner-only grants, exact-version approval) | carried | core guard decision (M1), engine approval transaction (M4) | deleted in M4 |
| `workflow/edit.rs`, `edit/replay.rs`, `authoring.rs`, `studio.rs`, `edit_tools.rs` (stale-base check, one pending edit, diagnostics, replay sandbox) | carried as rules and pattern | core validation and diagnostics (M1), engine lifecycle and simulation (M6); the scripted extraction and the run inside the writer transaction are not kept | deleted in M4; fixtures kept |
| `workflow/extraction.rs` | open (section 8.3) | host `mail/` if a generic extraction is specified | M3 |
| `store.rs`, `domain.rs` (`work.db`, three write connections) | replaced | `engine.db` behind one writer thread; the atomic mail cursor and the Telegram outbox states are carried into `store/` | M1, M3, M4 |
| `ask.rs` (durable queue, recovery assuming sessions die with the process) | carried as pattern | dispatcher wake loop, host `personas/` | M2 |
| `persona_host.rs`, `persona_mcp.rs`, `profile.rs`, `personas.rs` | adapted | host `personas/`; one service per persona version; the bearer no longer reaches owner messages; MCP servers with a `command` refused | M2 |
| `gateway/telegram.rs` (long polling, offset with inbox row, outbox, card tokens) | adapted | host `telegram/`; the outbox row becomes the effect record with the guard at *sending* | M4 |
| `mail/thunderbird.rs` | adapted | host `mail/`; one admission call per reconciled batch | M3 |
| `api.rs`, `api/`, `channels.rs`, `assets.rs` (`/v1/` routes with untyped JSON) | replaced route by route | host `web/` under `/api/v1/` with route classes and explicit bodies | M3, M4 |
| `pairing.rs`, `auth.rs` (`browser.db`) | kept | host `web/`; base of the secret entry link; the origin check stops accepting a missing `Origin` | M3, M5 |
| `settings.rs` (`assistant.json`) | read once | seeds the `setting` table | M3 |
| `routine.rs`, `facts.rs`, `host.rs` (digest, observation analysis) | replaced or deleted | the digest becomes a scheduled workflow | no longer started from M3; digest back in M7 |
| `decision_flows.rs` | adapted | host `models.rs` (decision-model adapter reporting tokens) | M2 |
| `mailbox.rs`, `seed.rs` | kept for tests | fixtures | M3 |
| `dirs.rs` | kept | host | unchanged |
| `web/` (React app, mock server, flow canvas, decision card) | adapted screen by screen | same place, on generated types | M3 to M9 |
| Harness: session service, agent loop, bus next-turn delivery, session store, permission decision, MCP manager, skills, redaction, `test-support` | reused unchanged | through the ports | M2 onward |
| Harness: `HostComposition` | extended by two optional seams | tool gate (M2), provider credential source (M5) | own pull requests |
| Harness: secret store and `request_secret`, `bash`, `fetch`, editor and memory-register tools, permission questions, yolo and bypass | not used by the assistant | refused by the allow-list and the gate | M2 |
| Harness MCP child supervision (cleared environment, process group, kill on drop) | pattern | reimplemented in the engine for N1 workers and the launcher client | M5, M9 |
| InstinctFlow expression limits and diagnostic format | pattern | N0 | M1 |

## 10. One section per zoom

Every detailed plan `NN-<zoom>.md` contains, in this order:

1. the specification sections it implements, and its open points with who decides each;
2. the interfaces it fixes before parallel work (types, traits, bodies, migration numbers);
3. its steps, each one pull request: branch, write scope, what changes, tests added, "done when";
4. the fakes and fixtures it needs from the test kit, or adds to it;
5. its contract rows: each one with its test name, layer and milestone (the source of the matrix);
6. the existing code it carries, adapts or deletes, and the existing tests it carries;
7. what it needs from other zooms and what it gives them, by work package id.

In the tables below each work package has exactly one milestone, and "Depends on" lists what must be
merged first. A detailed plan may split a package into several pull requests; it may not move it to
an earlier milestone than something it depends on.

### Zoom 1: execution core → `01-execution-core.md`

Specification: [01-execution-core.md](../assistant-tech/01-execution-core.md). Contract rows: 20.

| Work package | Content | Depends on | Milestone |
| --- | --- | --- | --- |
| `Z1.1` | **Run and effect rules.** Pure transition functions of runs, claims and effects; effect classes | `Z9.3` | M1 |
| `Z1.2` | **Admission.** Authorization recheck, digest lookup, conflict record, one run per subscribed workflow, held runs | `Z1.1`, `Z2.2`, `Z3.1`, `Z7.1` | M1 |
| `Z1.3` | **Workers.** Pool, claims with generation, `parallel` and `queued` modes, one checkpoint per node, allowance, node timeouts, retries, failure branch, cancellation | `Z1.2`, `Z9.4` | M1 |
| `Z1.4` | **Effects.** Two commits around each effect, effect key, doubt at restart per class, one incident on an unknown outcome | `Z1.3`, `Z6.2`, `Z4.1`, `Z2.5` | M1 |
| `Z1.5` | **Programmed steps.** Condition, loop, tool, output, task create and update | `Z1.3`, `Z3.2`, `Z4.1` | M1 |
| `Z1.6` | **Failure streak, history, measurements.** Invalid workflow after three failures with its single incident; run history; spans and counters | `Z1.4` | M1 |
| `Z1.7` | **Calls.** Workflow to workflow (synchronous, depth 5, worker released); persona to workflow, synchronous or background, request id, result attached to the task | `Z1.4` | M2 |
| `Z1.8` | **Waits and the card record.** Runs waiting on a card or a child without holding a worker; a `queued` run keeps its turn; the `ask` step; the card's record, its absolute deadline and its single answer transaction | `Z1.7`, `Z7.7` | M2 |
| `Z1.9` | **Decision and model steps.** `decide`, and `llm` without tools; a committed result is never requested again | `Z4.5` | M3 |
| `Z1.10` | **Transform step.** N1 code as a step | `Z5.3` | M5 |
| `Z1.11` | **Steps with sessions.** `llm` with tools, `agent` | `Z9.10` | M6 |
| `Z1.12` | **Schedule step.** Emit an event at a date | `Z7.8` | M7 |

The detailed plan must settle: the exact store functions shared with zoom 2; how a step executor is
registered so that later packages add files without editing existing ones.

### Zoom 2: data and storage → `02-data-and-storage.md`

Specification: [02-data-and-storage.md](../assistant-tech/02-data-and-storage.md),
[ADR 0018](../../adr/0018-assistant-sqlite-storage.md). Contract rows: 14.

| Work package | Content | Depends on | Milestone |
| --- | --- | --- | --- |
| `Z2.1` | **Writer and connections.** One writer thread with acknowledged jobs, read-only connections, connection settings asserted at start, migration runner with a consistent copy first, timing of every transaction | `Z9.3` | M1 |
| `Z2.2` | **Core schema.** Sources, events, conflicts, runs, node results, effects, outputs, definitions, subscriptions, grants, key-value, settings. Later tables ship with the package that needs them, in migration numbers this zoom reserves and reviews | `Z2.1` | M1 |
| `Z2.5` | **Disk floor.** Admission and commit 1 refused below the free-space floor (a fake probe in tests) | `Z2.1` | M1 |
| `Z2.3` | **Purge.** Daily purge in batches, sensitive workflows and step histories sooner, held runs past retention reported once, WAL checkpoint, `secure_delete` | `Z2.2`, `Z9.10` | M7 |
| `Z2.4` | **Backup and restore.** Nightly consistent copy of `engine.db`, the persona conversation stores and the persona folders; a restore stops every unfinished run and tells the owner once | `Z2.2` | M7 |

The detailed plan must settle: the migration numbering reserved per zoom; the squash before M8;
the change-log retention; which tables of today's Telegram and pairing code are kept as they are.

### Zoom 3: definitions → `03-definitions.md`

Specification: [03-definitions.md](../assistant-tech/03-definitions.md). Contract rows: 16.

| Work package | Content | Depends on | Milestone |
| --- | --- | --- | --- |
| `Z3.1` | **Format and hash.** JSON Schema for the workflow, input and event-kind definitions; defaults filled; canonical form; hash | `Z9.3` | M1 |
| `Z3.2` | **Validation.** Every rule of zoom 3, section 3, for the step kinds the engine runs; any other step kind refused; diagnostics with code, path and step id | `Z3.1`, `Z5.1` | M1 |
| `Z3.6` | **Persona definitions.** Schema; grants derived at activation; a new version applies to new sessions; the built-in coordinator installed | `Z3.1`, `Z6.2` | M2 |
| `Z3.3` | **Creation with a card.** Import of a workflow, persona, input or event kind: persisted change, version and hash at proposal, card bound to the target, the proposed hash and the rights it grants, one approval transaction, activation | `Z3.2`, `Z3.6`, `Z1.8` | M4 |
| `Z3.4` | **Modification.** Stale-base check, one pending change per target, draining, activation with held runs released in order, rollback as a new version, owner edits, revalidation of callers when outputs change, refusal to delete a called workflow | `Z3.3` | M6 |
| `Z3.5` | **Diff.** By stable step id, with the rights delta and the affected readers; full on the web, summary on Telegram | `Z3.4` | M6 |
| `Z3.7` | **Simulation.** Recent events, snapshot reads, in-memory writes, fake actuators, real models, its own budget, the cost estimate and its recomputation at start | `Z3.4`, `Z4.5` | M6 |
| `Z3.8` | **Coordinator's structural tools.** Draft, propose, disable and wait, roll back, for workflows, personas, inputs, event kinds, rights and secrets, each ending in a card; a created persona gets its service at run time | `Z3.4`, `Z9.6` | M6 |
| `Z3.9` | **Export and import.** Canonical files; importing an unchanged definition does nothing | `Z3.4` | M6 |

The detailed plan must settle: the installation of built-in definitions (open point); the JSON
Schema and canonicalization crates; which diagnostics of today's editor are carried unchanged.

### Zoom 4: kanban and dispatcher → `04-kanban-and-dispatcher.md`

Specification: [04-kanban-and-dispatcher.md](../assistant-tech/04-kanban-and-dispatcher.md).
Contract rows: 16.

| Work package | Content | Depends on | Milestone |
| --- | --- | --- | --- |
| `Z4.1` | **Task model.** Fields, transition table per actor, who may create for whom, revision compare-and-set, incident tasks | `Z1.1`, `Z2.2` | M1 |
| `Z4.2` | **Waiting tasks.** Waiting keys, the find-tasks step, update by revision | `Z4.1`, `Z1.5` | M2 |
| `Z4.3` | **Dispatcher.** Notification and 30-second sweep, delivery in one transaction, reservation recovery, settlement at startup, concurrency limits with the incident slot; owner tasks never delivered; unassigned tasks to the coordinator; the session port with its scripted fake | `Z4.1`, `Z1.4` | M2 |
| `Z4.4` | **Locks and finishing, engine side.** Renewal, fencing in every write including commit 1, the `finish` operation, expiry policy, maximum working duration | `Z4.3` | M2 |
| `Z4.5` | **Cost and limits.** Cost from reported tokens and the price table, refusal of an unpriced model, daily and hourly limits, per-task ceiling, pause holding linked workflows, count of the harness's internal decision calls | `Z4.4`, `Z9.6`, `Z10.6` | M3 |
| `Z4.6` | **Pause notices.** The owner told once when a persona is paused; the fixed message when the coordinator itself is paused | `Z4.5`, `Z10.4` | M4 |
| `Z4.7` | **Suggestions and reminders.** Suggestions cancelled silently at expiry; one reminder per due date, rechecked before sending | `Z7.8`, `Z10.4` | M7 |
| `Z4.8` | **Watchdog and incident tools.** Stuck run; the coordinator's incident tools (notify, disable and wait, cancel a run, pause a persona, relaunch); direct owner notice when an incident cannot be handled | `Z1.6`, `Z3.4`, `Z4.6` | M7 |

The detailed plan must settle: active-time accounting during a card wait (open point); the order of
the three recovery actors (watchdog, startup settlement, sweep) so that one incident is created.

### Zoom 5: code levels N0 and N1 → `05-code-n0-n1.md`

Specification: [05-code-n0-n1.md](../assistant-tech/05-code-n0-n1.md). Contract rows: 13. Starts
with spike `S1` and its ADR.

| Work package | Content | Depends on | Milestone |
| --- | --- | --- | --- |
| `Z5.1` | **N0.** Parser of the subset, checker against declared schemas (guards on optional fields), evaluator, `dates` module with its Python reference, differential test against CPython | `S1`, `Z3.1` | M1 |
| `Z5.2` | **N1 worker pool.** Frames, the worker binary, the supervised pool, the three limits with process-level enforcement, determinism | `S1`, `Z9.3` | M5 |
| `Z5.3` | **N1 examples.** Run at validation; every active definition re-run on a runtime upgrade before the new runtime is used | `Z5.2`, `Z3.2` | M5 |

The detailed plan must settle: the outcome of `S1` (own checker, Monty's, or CEL); how CI provides
CPython for the differential test; the replanning of `Z5.2` if the N1 part of `S1` fails.

### Zoom 6: rights, guard and secrets → `06-rights-guard-secrets.md`

Specification: [06-rights-guard-secrets.md](../assistant-tech/06-rights-guard-secrets.md). Contract
rows: 15.

| Work package | Content | Depends on | Milestone |
| --- | --- | --- | --- |
| `Z6.1` | **Guard decision.** Over a snapshot of rights, with the fixed floor, as pure functions | `Z9.3` | M1 |
| `Z6.2` | **Guard transaction.** Joined to commit 1; the `Permit` type with its compile-failure tests; grants derived from definitions with provenance; immediate revocation; an execute-only persona reads outputs, never inputs | `Z6.1`, `Z2.2` | M1 |
| `Z6.3` | **Tool gate policy.** The decision (pure) and its host implementation; file tools confined to the persona folder on the resolved target; the allow-list of harness tools pinned by a test | `Z9.5`, `Z6.2` | M2 |
| `Z6.4` | **Owner identity and exposure.** Who may answer a card on each surface, expiry judged at processing; public origin, trusted proxies, cookie rules | `Z10.1`, `Z1.8` | M4 |
| `Z6.5` | **Vault and masking.** Key from systemd credentials, key-check value, authenticated encryption bound to name and owner, rotation at startup; every vault value masked in raw, JSON, base64, percent and hex forms | `Z2.2` | M5 |
| `Z6.7` | **Secret entry token.** Bound to (name, owner), 30 minutes, consumed in the same transaction as the write | `Z6.5` | M5 |
| `Z6.6` | **Temporary rights and revocation.** A right granted by card until a date or for one task; the revoke gesture if the owner keeps it | `Z3.4` | M6 |

The detailed plan must settle: the revoke decision; how the missing-key start is tested without
systemd in CI; the list of places the secret scan reads.

### Zoom 7: inputs and APIs → `07-inputs-and-apis.md`

Specification: [07-inputs-and-apis.md](../assistant-tech/07-inputs-and-apis.md). Contract rows: 14.

| Work package | Content | Depends on | Milestone |
| --- | --- | --- | --- |
| `Z7.1` | **Envelope.** Fields, the canonical digest of sender fields, the per-event outcomes | `Z9.3` | M1 |
| `Z7.7` | **Time rules.** Pure: time zone, daylight-saving changes, quiet-hours window, card deadline, catch-up policies | `Z9.3` | M2 |
| `Z7.2` | **Mail connector and source health.** Discovery that fails closed, list and count reconciliation, three dispositions, one transaction per account batch, "couldn't check" without advancing | `Z1.2` | M3 |
| `Z7.3` | **Injection filter and extraction.** The decision model sets suspicious mail aside; clean fields are extracted locally before admission; nothing raw is stored | `Z7.2`, `Z9.6` | M3 |
| `Z7.4` | **Typed web bodies.** Explicit request, response and stream types; generated TypeScript and OpenAPI; drift check in CI | `Z10.1` | M3 |
| `Z7.5` | **Change log and stream.** Written with the state it describes; watermark, replay, resync | `Z10.1` | M3 |
| `Z7.8` | **Clock and schedules.** The clock source, the schedule table, catch-up after downtime | `Z7.7`, `Z1.2` | M7 |
| `Z7.6` | **Input API.** `POST /api/v1/events`: bearer or HMAC per source, the acknowledgement table, source credentials in the vault, the frame for provider webhook adapters; inputs and event kinds created through the coordinator | `Z6.5`, `Z3.8` | M7 |

The detailed plan must settle: the mail event's fields and extraction (open point); the result of
`S5`.

### Zoom 8: N2 extensions → `08-n2-extensions.md`

Specification: [08-n2-extensions.md](../assistant-tech/08-n2-extensions.md). Contract rows: 45.
Starts with spike `S2` and its ADR. All packages close in M9; the early ones are written beside the
critical path.

| Work package | Content | Depends on | Milestone |
| --- | --- | --- | --- |
| `Z8.1` | **Format.** Manifest schema and validation, closed bundle format and hash, protocol frames | `Z3.1` | M9 |
| `Z8.5` | **SDK and probe extension.** The Python SDK, golden frames shared with the Rust side, the extension that attempts every forbidden operation | `Z8.1` | M9 |
| `Z8.2` | **Launcher.** Socket accepted from the engine's user only, user namespace with a subordinate id, bubblewrap, cgroup, a stub that applies Landlock and seccomp and reports the sandbox's state before any extension code runs (the *attestation*), lease, freeze and thaw, kill | `S2`, `Z8.1` | M9 |
| `Z8.3` | **Broker.** Host calls by capability against live grants; the *latch* (the first refusal ends what the invocation may still do); limits; staged key-value writes; disabling an extension kills its invocations | `Z1.4`, `Z8.1` | M9 |
| `Z8.4` | **Outside requests.** One operation description for reviewer, card and sender; network rules and the egress client; review by the decision model; escalation card; final guard check at dispatch; effect classes and idempotency keys; secrets injected by the broker only | `Z8.3`, `Z8.2`, `Z6.5`, `Z10.3` | M9 |
| `Z8.6` | **Probe gate.** Host fingerprint, probe state machine; N2 disabled unless the latest probe for the current fingerprint passed; a launcher restart requires a new probe | `Z8.2`, `Z8.5` | M9 |
| `Z8.9` | **Launcher deployment.** Second system user, subordinate ids, delegated cgroup subtree, pinned CPython and bubblewrap | `Z9.11`, `Z8.2` | M9 |
| `Z8.7` | **Sources.** Polls on the clock, read-only, never escalating, one commit for events, key-value writes, cursor and health | `Z7.8`, `Z8.4` | M9 |
| `Z8.8` | **Creation page.** Web-only creation and update; tests started by the owner's gesture in the sandbox against a fake broker, refused while isolation is unverified | `Z3.4`, `Z8.6`, `Z10.11` | M9 |
| `Z8.10` | **Upgrades and restore.** A runtime or SDK upgrade re-runs every active extension's tests and blocks the failing ones; backup and restore of bundles | `Z8.8`, `Z2.4` | M9 |

Built is not enabled: every package above can be merged and tested with fakes, but an invocation on
the owner's host, including a test run from the creation page, happens only after `Z8.9` is deployed
and the probe of `Z8.6` passes there (gate G4).

The detailed plan must settle: the three pending contracts of zoom 8, section 10; what of the
launcher can be tested in CI without privileges and what only on the host.

### Zoom 9: software architecture → `09-software-architecture.md`

Specification: [09-software-architecture.md](../assistant-tech/09-software-architecture.md).
Contract rows: 39 (13 enforced by the build).

| Work package | Content | Depends on | Milestone |
| --- | --- | --- | --- |
| `Z9.1` | **WithNav baseline.** The recordings of section 7.2, taken on `develop` as it is today | none | M0 |
| `Z9.2` | **Landing the assistant line.** Inventory of its commits; the code move, each WithNav behaviour change and the proof of concept as separate reviewed changes | `Z9.1` | M0 |
| `Z9.3` | **Crates and boundary checks.** The five new crates as empty members, boundary checks in CI, the engine's `clippy.toml`, Windows stubs, new dependencies, CI for the assistant web app | `Z9.2` | M0 |
| `Z9.4` | **Ports for the headless engine.** Actuator, decision and model calls, clock, as engine traits; the engine's `test-support` feature and the test-only definition loader | `Z9.3` | M1 |
| `Z9.5` | **Tool gate seam.** Optional field of the harness; four consultation points (dispatch, skill load, yield, resume); refusal as a tool error; fail closed | `Z9.2`, `S3` | M2 |
| `Z9.6` | **Personas over the harness.** One service per persona version, session identity registered in the engine, the host loop renewing the task lock, engine tools adapted to the harness, owner words only from authenticated owner actions, the decision-model adapter | `Z9.5`, `Z6.3`, `Z3.6`, `Z4.4`, `Z1.8` | M2 |
| `Z9.7` | **Host on the engine.** `wiring.rs` and the command line start the engine; the proof-of-concept runtime is no longer started | `Z7.3`, `Z7.5`, `Z10.2` | M3 |
| `Z9.8` | **Deletion of the proof of concept.** After its safety tests and fixtures are carried (section 7.4) | `Z3.3`, `Z10.3`, `Z10.5` | M4 |
| `Z9.9` | **Provider credential seam.** A key supplied by the host reaches only the transport's authentication | `S3`, `Z6.5`, `Z9.2` | M5 |
| `Z9.10` | **Step sessions.** Services for `llm` and `agent` steps, the step history store, the session port for steps | `Z9.6` | M6 |
| `Z9.11` | **NixOS module.** System user, engine service, encrypted credentials; then deployment on the host | `Z2.4` | M7 |

The detailed plan must settle: the inventory and cut of `Z9.2`; the result of `S3`; the exact list
of tests recorded by `Z9.1`.

### Zoom 10: surfaces → `10-surfaces.md`

Specification: [10-surfaces.md](../assistant-tech/10-surfaces.md). Contract rows: 52.

| Work package | Content | Depends on | Milestone |
| --- | --- | --- | --- |
| `Z10.1` | **Web API frame.** `/api/v1/`, route classes with the enumeration test, problem-details errors, revisions, idempotency keys, keyset pagination, pairing kept | `Z1.4` | M3 |
| `Z10.2` | **Routes: tasks, runs, inputs.** Kanban reads and owner moves; run history; source health, check now, event conflicts | `Z10.1`, `Z4.4`, `Z7.2` | M3 |
| `Z10.6` | **Settings, first part.** Seed from `assistant.json`, offline command line, read route, price table | `Z2.2` | M3 |
| `Z10.9` | **Rejected mail.** List and dismiss only | `Z7.3`, `Z10.1` | M3 |
| `Z10.8` | **Screens: kanban, runs, inputs, rejected mail.** On generated types | `Z7.4`, `Z10.2`, `Z10.9` | M3 |
| `Z10.4` | **Telegram gateway on the engine.** Inbound routing; the outbox row as effect record; formatting, splitting, pacing; silent sending in quiet hours; doubt; dead destinations; health | `Z9.7`, `Z7.7` | M4 |
| `Z10.3` | **Cards on both surfaces.** One representation, binding digest, the same answer transaction from the web and from a Telegram button, message edited after the answer | `Z10.4`, `Z6.4`, `Z3.3` | M4 |
| `Z10.5` | **Conversations.** One coordinator conversation for the web and Telegram General; stream events by position, repaired at startup; fixed notice after a cut reply; fixed reply of a paused persona | `Z10.4`, `Z7.5` | M4 |
| `Z10.10` | **Screens: cards, conversation.** | `Z10.3`, `Z10.5` | M4 |
| `Z10.7` | **Secret entry page.** The one-time page, the same form inline in the conversation, the list of secrets as set or unset | `Z6.7`, `Z10.5` | M5 |
| `Z10.11` | **Routes and screens: workflows, simulations, personas, rights.** Versions, diff, drafts; persona memory, pause; topic creation with persona activation | `Z3.5`, `Z3.7`, `Z3.8`, `Z6.6` | M6 |
| `Z10.12` | **Settings, second part.** Writes with revision and audit, restart-only keys, model and price checks, its screen | `Z10.6`, `Z10.10` | M7 |
| `Z10.13` | **Digest.** A scheduled coordinator workflow: deterministic read of activity, a model step for the text, a fixed template if it fails | `Z7.8`, `Z1.9`, `Z4.7` | M7 |

The detailed plan must settle: which existing screens are adapted and which are new; the screens are
design work and are planned with the designer, not specified here.

### Cross-cutting: verification → `11-verification.md`

The specification makes tests, proofs and contracts part of every zoom; what no single zoom owns is
planned here.

| Work package | Content | Depends on | Milestone |
| --- | --- | --- | --- |
| `V.1` | **Contract matrix.** The file, the CI check on test results, the check of the dependency tables (section 6.3) | none | M0 |
| `V.5` | **Parity command.** The WithNav parity gate as one command that a shared-code pull request runs | `Z9.1` | M0 |
| `V.3` | **Virtual machine.** Flake output, desktop session, packaged Thunderbird extension and profile, local mail server, fakes as services, time control, real mode | `S4` | M0 |
| `V.2` | **Engine test kit.** Crash points, process kills, fake ports, fake outside services that record what they receive (section 6.2) | `Z9.4` | M1 |
| `V.4` | **Scenarios.** The scenario format, the two drivers, the three kinds of evidence, the evidence folder, the scenarios of section 6.5 as their milestones need them | `V.3`, `Z9.7` | M3 |
| `V.6` | **First deployment.** Acceptance run, restore drill, secret scan, the "no extension can execute" check, daily observation | `V.4`, `Z9.11` | M8 |

### Items that fall between chapters

Each of these is specified in one chapter and built in another, or appears only in a "Checks" table.
The owner named here writes its test.

| Item | Specified in | Built by |
| --- | --- | --- |
| Inputs and event kinds created by a card | zoom 7, section 2 | `Z3.3` (import), `Z7.6` (through the coordinator) |
| Source health, "check now", conflict list | zoom 7; zoom 10, section 3.4 | `Z7.2`, `Z10.2` |
| A persona that may execute a workflow reads its outputs, never its inputs | zoom 6, checks | `Z6.2`, `Z9.6` |
| Changing outputs revalidates every caller | zoom 3, checks | `Z3.4` |
| A simulation's cost estimate recomputed higher at start is refused | zoom 10, section 3.4 | `Z3.7`, `Z10.11` |
| A conversation notification lost in a crash is repaired at startup | zoom 10, section 2 | `Z10.5` |
| Step transcripts of a sensitive workflow are purged with its run | zoom 9, section 4.1 | `Z2.3`, `Z9.10` |
| The harness's internal decision calls are counted per persona, not charged | zoom 9, check W4 | `Z4.5` |
| Persona conversation stores and folders are in the nightly backup | zoom 2, section 6 | `Z2.4` |
| Disabling an extension; a launcher restart; a runtime or SDK upgrade; restoring bundles | zoom 8, sections 4.1, 6.2, 2.2, 10 | `Z8.3`, `Z8.6`, `Z8.10` |
| `web_fetch` | zoom 9, section 5.4 (policy pending) | nobody until the policy is specified; the allow-list test keeps it absent |
| Topics, dead destinations, quiet hours, settings audit | zoom 10, sections 5 and 7 | `Z10.11`, `Z10.4`, `Z10.12` |

## 11. First actions

In order, for the session that follows this plan:

1. Ask the owner the first decision of section 8.3 (how the assistant line lands, and which of its
   WithNav changes he wants released). M0 cannot close without it.
2. Start `Z9.1` at once: the baseline is taken on today's `develop` and needs no decision.
3. Start `S1` and `S2` at once: they run on the owner's host, take calendar time and gate M1 and M9.
   Start `S3` and `S4` beside them.
4. Write the detailed plans. Zoom 9's M0 part (`Z9.1` to `Z9.3`) first; then the specification's
   working order: 1, 2, 4, 3, 5, 6, 7, 8, 9, 10, then verification.

## 12. Independent review

This plan was written by a Claude model and reviewed once, on 2026-12-08, by a model of another
family (GPT, route `combo/gpt-6-astra`), which read the draft against the specification, the ADRs
and the code. Its verdict on the draft was **rework**. The findings and what was done with each:

| # | Finding on the draft | Change made |
| --- | --- | --- |
| 1 | The WithNav baseline was recorded *after* merging the assistant line, which carries WithNav behaviour changes (its changelog shows them), so the gate could not detect them. Self-test, release build and "no changelog entry" are not proofs | Checked and confirmed in `CHANGELOG.md`. The baseline (`Z9.1`) is now taken on today's `develop`; the line lands as separate changes; each seam needs an off-path and an on-path proof; release contents are compared (section 7.2) |
| 2 | The dependency graph and the per-zoom tables disagreed and contained cycles (secret token and its page; failure streak and watchdog; host switch depending on itself; locks before personas; validation before N0); M8 was reachable without simulation, credentials or N1; the N2 creation page preceded the probe | Tranche packages were split so that each has one milestone; cycles removed; the graphs are generated from the tables and a script checked them (section 4); built and enabled are separated for N2 |
| 3 | Importing definitions with a card in the invoice milestone needed machinery planned later; card deadlines need quiet hours from the first card; loading definitions without approval must stay test-only; the old tests must be carried before the old code is deleted | The creation path (`Z3.3`) is complete in M4 and refuses what the engine cannot run; time rules (`Z7.7`) moved to M2; ground rule 7; deletion moved to M4 after the carry-over (section 7.4). Reminders for due dates stay in M7 with the clock: no deployment happens before, and the milestone says so |
| 4 | A real provider key was allowed through the harness's file path before the vault; M3 and M4 were too large to gate | Ground rule 8; real models only from M5. The two large milestones became four (M3, M4, M5, M6), with secrets before the coordinator's real use |
| 5 | Some contract rows were claimed in milestones where their prerequisites did not exist; story 1 had no scenario; a dozen items had no owner; matching test names is not proof | Row placement rule and results-based CI check (section 6.3); scenario for story 1; the table "Items that fall between chapters"; `web_fetch` stated absent |
| 6 | The CPython fallback of N1 needs a passing probe on the host, so a failed N2 trial can reach N1; finding a sent mail does not prove a safe negative | Fallback branches rewritten for `S1`, `S2` and `S5` (section 8.1) |
| 7 | A state query cannot prove what the screen showed or how many messages left; the rig needed packaging, KVM, time control, isolated credentials; real kills should start in M1; a human checklist is not a passing computer-use gate | Three kinds of script-read evidence (section 6.5); rig requirements and `S4` thresholds; process kills in the M1 test kit; the fallback is reported as not delivered |
| 8 | Write scopes overlapped in module roots, migrations, wiring and generated files | One integrator per milestone (section 5.2) |
| 9 | Estimates ignored review time | Ranges split by what sets the pace, marked provisional, re-estimated at M0 and M3 |
| 10 | Product terms were used before being defined; one wrong section pointer | Glossary extended; pointer fixed |

Confirmed by the reviewer in the code: `execute_call` has one production caller; actors are
configured on the path shared by fresh and resumed sessions (which does not by itself prove that
restored tools work); the watchdog interval is a setting and zero disables it; `insta` is in the
workspace; no host credential callback exists.

Positions the reviewer accepted as defensible and that the plan keeps: deploying before N2, as an
explicitly partial deployment whose gate proves no extension can run; squashing migrations before
the first deployment, with the migration and restore tests repeated on the squashed schema.
