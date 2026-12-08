# Assistant engine: general implementation plan

Status: **Proposed**, 2026-12-08. Reviewed once by an independent model
([section 12](#12-independent-review)).

This plan says in which order the assistant engine is built, what can be built in parallel, how each
step is proven, and what must be settled first. It does not repeat the design.

| Input | Role |
| --- | --- |
| [assistant-engine.md](../assistant-engine.md), [ADR 0017](../../adr/0017-assistant-generic-engine.md) | what the product needs |
| [assistant-tech/](../assistant-tech/README.md) (ten chapters), [ADR 0018](../../adr/0018-assistant-sqlite-storage.md) | how it is built; each chapter ends with a table of contracts ("Checks") |
| `crates/assistant`, `crates/withnav-harness` | the code that exists today |

**What comes after this document.** One detailed plan per zoom,
`docs/architecture/assistant-plan/NN-<zoom>.md`, written by a later session. Sections 9 and 10 name
each file and say what it must contain.

## Words used in this plan

| Word | Meaning |
| --- | --- |
| **Zoom** | One chapter of the technical specification (zoom 1 = execution core, ... zoom 10 = surfaces). |
| **Work package** | A coherent piece of one zoom with one write scope, named `Z<zoom>.<n>` (`Z1.2` = admission). |
| **Milestone** | A state of the product the owner can see working, named `M0` to `M7`. |
| **Lane** | One agent or developer working in its own git worktree on its own branch, on files no other lane writes. |
| **Gate** | A set of checks that must pass before a merge or before a milestone closes. |
| **Spike** | A short throwaway experiment that answers one question before code depends on the answer, named `S1` to `S5`. |
| **Contract row** | One line of a "Checks" table of the technical specification: a property and the test that proves it. There are 244. |
| **Proof of concept** | Today's `crates/assistant`: a fixed invoice workflow on `work.db`, never run on real data. |
| **Assistant line** | Branch `feat/assistant`: 188 commits ahead of `develop`, holding the harness extraction (`crates/withnav-harness`) and the proof of concept. Neither exists on `develop` today. |

These names are for planning documents only. Code comments, docstrings and commit messages never
cite a milestone, work package or spike id: they describe the behaviour, the evidence and the
consequence in their own words.

## 1. The plan on one page

Eight milestones. Each ends with something the owner can watch, not with a list of merged code.

| Milestone | What the owner can see at the end | Zooms mostly involved |
| --- | --- | --- |
| **M0 Ground and spikes** | CI refuses a forbidden dependency between crates. Each spike has a written result against thresholds fixed before it ran. A virtual machine boots the assistant and an agent pairs a browser in it. | 9, 5 (trial), 8 (trial) |
| **M1 Headless engine** | From the command line: an event is admitted, a workflow definition runs to an outside effect on a fake actuator; the process is killed at every commit point; after restart the run resumes, or stops with exactly one incident. No surface, no model. | 2, 1, 3 (format), 5 (N0), 6 (guard) |
| **M2 Tasks and personas** | A workflow creates a task; the dispatcher delivers it to a persona session driven by a scripted model; the persona calls a workflow and finishes the task. Revoking a right refuses the persona's next call. WithNav's recorded behaviour is unchanged. | 4, 9 (harness seam), 6 (tool gate) |
| **M3 Invoice journey on real surfaces** | In the virtual machine: an invoice mail in Thunderbird becomes a waiting task in the web kanban; the receipt mail closes it; a card is answered once, on Telegram or on the web. The invoice-only runtime is deleted. | 7 (mail), 10 (web, Telegram, cards), 9 (host switch) |
| **M4 The owner changes the system** | The owner asks the coordinator for a workflow, reads its simulation on recent events, approves a card showing the exact diff; the workflow drains and switches version. A persona is created with its topic. A token is entered on the one-time page. A workflow runs sandboxed data-shaping code. | 3, 5 (N1), 6 (secrets) |
| **M5 Runs unattended** | Reminders and the 08:00 digest arrive; quiet hours are silent; a runaway persona is paused; a stuck run produces one incident; a script posts an event to the input API; the settings page works; a backup is restored and resends nothing. | 7 (input API, clock), 4 (budgets, incidents), 2 (retention, backup), 10 (settings) |
| **M6 First real deployment** | The assistant runs on the owner's host from the NixOS module, with real mail and Telegram, N2 disabled. A seven-day run shows no duplicate send and no silent failure. | 9 (deployment), all (acceptance) |
| **M7 N2 extensions** | On the owner's host the isolation probe passes. The coordinator writes an extension; the owner runs its tests and approves it in the web app; a read passes after review, a write asks a card, a source emits events. | 8 |

**Critical path**: M0 → M1 → M2 → M3 → M4 → M5 → M6. The N2 work (M7) runs beside it from M1 onward
and closes last because it needs the owner's host, the clock source of M5 and the definition
lifecycle of M4.

```mermaid
gantt
    title Indicative timeline: low end of each range, working days, not a commitment
    dateFormat YYYY-MM-DD
    axisFormat %d %b
    excludes weekends
    section Critical path
    M0 Ground and spikes              :m0, 2026-12-09, 4d
    M1 Headless engine                :m1, after m0, 5d
    M2 Tasks and personas             :m2, after m1, 5d
    M3 Invoice journey, real surfaces :m3, after m2, 6d
    M4 Owner changes the system       :m4, after m3, 6d
    M5 Runs unattended                :m5, after m4, 5d
    M6 Deployment                     :m6a, after m5, 2d
    M6 Seven-day observation          :m6b, after m6a, 5d
    section N2 track
    S2 isolation trial on the host    :s2, 2026-12-09, 4d
    Manifest, bundle, frames, SDK     :n2a, after m1, 6d
    Launcher and sandbox              :n2b, after n2a, 6d
    Broker, egress, review            :n2c, after m3, 8d
    M7 Sources, creation page, probe  :n2d, after m5, 5d
    section Shared-code gates
    Assistant line merged in develop  :milestone, g0, after m0, 0d
    Tool gate seam merged             :milestone, g1, after m2, 0d
    Credential source seam merged     :milestone, g2, after m4, 0d
```

**How long.** Agents write the code; the ranges below are what orchestrated agent lanes plus review
need, not hand-typing time.

| Milestone | Working days | What sets the pace |
| --- | --- | --- |
| M0 | 4 to 6 | trials on the owner's host, review of the large merge into `develop` |
| M1 | 5 to 7 | crash-injection tests on the real schema |
| M2 | 5 to 7 | review of the harness seam as a WithNav change |
| M3 | 6 to 9 | real Thunderbird and Telegram runs in the virtual machine |
| M4 | 6 to 9 | owner reading of cards, diffs and screens |
| M5 | 5 to 7 | restore drill, clock and daylight-saving cases |
| M6 | 2 to 3, then 7 calendar days of observation | the calendar |
| M7 | 6 to 10 after its parallel work | isolation on the host |

Critical path to a deployed assistant without N2: **about 7 to 10 weeks**. The uncertain part is not
code generation: it is owner decisions, reviews of shared-code changes, and everything that touches
a real host, a real mailbox or the real Telegram API. A failed spike (section 8) moves the
milestones it gates, not the others.

## 2. Ground rules

1. **The specification decides, the plan orders.** A detailed plan never settles a design question
   silently. A gap found while planning or coding becomes a pull request on the specification
   (section 8.3 lists the gaps known today).
2. **Branches follow `AGENTS.md`**: one topic per branch off `develop`, with its usual prefixes
   (`feat/`, `test/`, `docs/`), merged by pull request with the four `cargo` checks green.
3. **Shared code changes travel alone.** A change in `withnav-harness`, `withnav-provider`,
   `instinct-flow`, `withnav-client-api` or the workspace `Cargo.toml` is its own pull request,
   reviewed as a WithNav change, and passes the WithNav parity gate (section 7.2). An engine lane
   never edits these crates.
4. **Library crates first, switch once.** The new crates grow beside the proof of concept without
   changing the running binary (M1, M2). The host switches to the engine in one series, in which the
   invoice runtime is deleted (M3). Nothing runs both ways at once
   ([zoom 9, section 8](../assistant-tech/09-software-architecture.md#8-from-todays-crate-to-the-engine)).
5. **A milestone closes on evidence**: its demonstration ran, and every contract row in its scope
   has a named passing test (section 7.3).
6. **Generated code never runs in the engine process**, from the first commit: N1 arrives with its
   worker process, N2 with its launcher, never as a temporary in-process shortcut.
7. **The schema grows by milestone and is squashed once.** Each milestone adds numbered migrations.
   Because no real data exists before M6, the migrations are squashed into one initial schema just
   before the first deployment; from then on they are forward-only, as zoom 2 requires.
   *(plan default)*

## 3. Milestones in detail

For each milestone: its work packages (defined per zoom in section 9), its demonstration, and what
it deliberately leaves out.

### M0 Ground and spikes

| Item | Content |
| --- | --- |
| Work packages | `Z9.1` assistant line on `develop`; `Z9.2` crate scaffold, boundary checks in CI, new dependencies; `Z9.3` baseline recording of harness behaviour; `V.1` contract matrix; spikes `S1` to `S5` |
| Demonstration | a deliberately wrong dependency (the engine importing the harness) fails CI; spike reports; the virtual machine boots today's assistant and an agent pairs a browser by reading the screen |
| Leaves out | any engine behaviour |

### M1 Headless engine

| Item | Content |
| --- | --- |
| Work packages | `Z2.1`, `Z2.2` (first tranche), `Z1.1` to `Z1.4`, `Z1.5` (programmed steps: condition, loop, tool, output, minimal task), `Z1.8` (failure streak), `Z3.1`, `Z3.2` (core rules), `Z5.1`, `Z6.1`, `Z6.2`, `Z7.1`, `Z9.5`, `V.2` |
| Demonstration | a script admits events into a temporary `engine.db`, runs a hand-written definition, kills the process after each commit and shows the state after restart: resumed, retried, or stopped with one incident, per effect class |
| Leaves out | personas, models, cards, every surface; definitions are loaded by tests, there is no approval path yet |

### M2 Tasks and personas

| Item | Content |
| --- | --- |
| Work packages | `Z4.1` to `Z4.4`, `Z1.5` (task, find tasks, call workflow, ask), `Z1.6`, `Z1.7`, `Z3.7` (persona definitions, built-in coordinator), `Z6.3`, `Z9.4` (tool gate seam, its own pull request), `Z9.6` (persona services, engine tools for personas, decision-model adapter) |
| Demonstration | scripted model sessions over the real harness: task delivered once, synchronous workflow call kept open through a card, session killed mid-call and the result attached to the task, lock expiry leading to *blocked: interrupted*, a revoked right refusing the next call; WithNav event-order recordings identical before and after the seam |
| Leaves out | real models, Telegram, the web app; cards are answered by a test surface |

### M3 Invoice journey on real surfaces

| Item | Content |
| --- | --- |
| Work packages | `Z7.2` to `Z7.5`, `Z10.1` to `Z10.5`, `Z10.6` (seed, command line, read), `Z10.8` (kanban, cards, runs, conversation screens), `Z10.9`, `Z6.4`, `Z3.3` (creation by import with a card), `Z4.5` (budgets), `Z1.5` (decide, tool-less LLM step), `Z9.7` (host switch, deletion of the proof of concept) |
| Demonstration | the first full run in the virtual machine (section 6.5): two invoice workflows imported and approved by cards; an invoice mail, then its receipt; one card answered on each surface; a suspicious mail set aside; the process killed during a Telegram send and nothing sent twice |
| Leaves out | creating or editing definitions with the coordinator, N1 code, secrets vault, schedules. Until M4 the provider key still follows the harness's current file-based path inside the assistant's own directories, as the proof of concept does; this deviation from zoom 2 (section 8) is closed in M4, before any deployment |

### M4 The owner changes the system

| Item | Content |
| --- | --- |
| Work packages | `Z3.2` (all rules), `Z3.4` to `Z3.6`, `Z3.8`, `Z3.9`, `Z5.2`, `Z5.3`, `Z6.5` to `Z6.7`, `Z9.8` (provider credential seam, its own pull request), `Z9.6` (step sessions), `Z1.5` (transform, LLM step with tools, agent step), `Z10.4` (topics), `Z10.7`, `Z10.8` (workflow, simulation, persona, secret screens) |
| Demonstration | story 2, 3, 4, 6 and 7 of the product specification played by the owner in the virtual machine: a workflow described in words, simulated, approved from its diff, drained and activated; a draft edited after its card was sent withdraws the card; rollback creates a new version; a secret typed on the entry page appears nowhere else |
| Leaves out | schedules, external inputs over HTTP, budgets beyond M3, backups |

### M5 Runs unattended

| Item | Content |
| --- | --- |
| Work packages | `Z7.6`, `Z7.7`, `Z1.5` (schedule step), `Z1.8` (complete), `Z4.6`, `Z4.7`, `Z2.3`, `Z2.4`, `Z10.4` (quiet hours, digest), `Z10.6` (complete), `Z10.8` (inputs, rejections, settings screens), `Z9.9` (NixOS module, engine service) |
| Demonstration | in the virtual machine, built from the NixOS module: clock moved across a missed digest and a daylight-saving change; a persona exceeding its budget is paused and the owner told once; a stuck run and an interrupted task each give one incident; `curl` posts a signed event; a backup taken before a send is restored and nothing is resent; disk below the floor stops admission |
| Leaves out | N2 |

### M6 First real deployment

| Item | Content |
| --- | --- |
| Work packages | `V.6` (acceptance run, restore drill, secret scan, observation), `Z9.9` (deployment on the host), `Z9.10` (codebase map), migration squash (ground rule 7) |
| Demonstration | the assistant on the owner's host, real mailbox, real Telegram group; N2 shown as disabled; seven days observed with the checks of section 7.5 |
| Leaves out | N2 |

### M7 N2 extensions

| Item | Content |
| --- | --- |
| Work packages | `Z8.1` to `Z8.9`, `Z2.2` (extension tables), `Z10.8` (extension page) |
| Demonstration | on the owner's host: probe passed for the current fingerprint; a tracking extension (read) and a homelab extension (write) written by the coordinator, tested by the owner's gesture, approved in the web app; killing the engine during an invocation leaves no process behind |
| Leaves out | third-party packages, long-lived extension processes, local persona programs (all out of the first version by owner decision) |

**Order of M6 and M7.** The plan deploys without N2 first: N2 is disabled until verified on the host
anyway, and real use finds problems no test does. If the owner prefers to wait for N2 before any
deployment, M6 and M7 swap; nothing else changes. *(owner decision, section 8.3)*

## 4. Dependencies

Nodes are work packages or groups of them; an arrow means "must be merged before". Hexagons are
spikes. The detailed plans refine each node into pull requests.

```mermaid
flowchart TB
    subgraph M0["M0 Ground and spikes"]
        land["Z9.1 Assistant line<br/>on develop"]
        scaf["Z9.2 Crates and<br/>boundary CI"]
        base["Z9.3 Harness baseline<br/>recordings"]
        s1{{"S1 N0 / N1 trial"}}
        s2{{"S2 N2 isolation trial"}}
        s3{{"S3 Harness seam checks"}}
        s4{{"S4 Virtual machine rig"}}
    end
    subgraph M1["M1 Headless engine"]
        pure["Z1.1 Z3.1 Z3.2 Z6.1 Z7.1<br/>Pure rules and wire types"]
        store["Z2.1 Z2.2<br/>Store"]
        n0["Z5.1 N0 expressions"]
        kit["V.2 Z9.5 Test kit,<br/>ports and fakes"]
        adm["Z1.2 Admission"]
        run["Z1.3 Z1.5<br/>Workers and steps"]
        eff["Z1.4 Z6.2<br/>Effects and guard"]
    end
    subgraph M2["M2 Tasks and personas"]
        gate["Z9.4 Tool gate seam<br/>(harness)"]
        kanban["Z4.1 Z4.2 Kanban"]
        disp["Z4.3 Z4.4 Dispatcher,<br/>locks, finish"]
        calls["Z1.6 Z1.7 Calls<br/>and waits"]
        pers["Z9.6 Z6.3 Z3.7<br/>Personas over the harness"]
    end
    subgraph M3["M3 Invoice journey"]
        api["Z10.1 Z7.4 Web API frame,<br/>generated types"]
        sse["Z7.5 Change log<br/>and stream"]
        cards["Z10.3 Z6.4 Cards"]
        tg["Z10.4 Telegram<br/>on the engine"]
        mail["Z7.2 Z7.3 Mail connector,<br/>injection filter"]
        imp["Z3.3 Creation by<br/>import and card"]
        switch["Z9.7 Host switch,<br/>old runtime deleted"]
        ui3["Z10.8 Screens:<br/>kanban, cards, runs"]
    end
    subgraph M4["M4 Owner changes the system"]
        life["Z3.4 Z3.5 Lifecycle,<br/>diff, drain"]
        sim["Z3.6 Simulation"]
        n1["Z5.2 Z5.3 N1 worker pool"]
        vault["Z6.5 Z6.7 Z10.7<br/>Vault, entry page"]
        cred["Z9.8 Provider credential<br/>seam (harness)"]
        coord["Z3.8 Coordinator<br/>structural tools"]
    end
    subgraph M5["M5 Runs unattended"]
        clock["Z7.7 Clock and schedules"]
        inapi["Z7.6 HTTP input API"]
        inc["Z4.6 Z4.7 Z1.8 Reminders,<br/>watchdog, incidents"]
        ops["Z2.3 Z2.4 Purge, backup,<br/>disk floor"]
        nixm["Z9.9 NixOS module"]
    end
    dep["M6 First deployment"]
    subgraph M7["M7 N2 extensions"]
        x1["Z8.1 Z8.5 Manifest, bundle,<br/>frames, SDK"]
        x2["Z8.2 Launcher, sandbox"]
        x3["Z8.3 Z8.4 Broker, egress,<br/>review"]
        x4["Z8.7 Z8.8 Sources,<br/>creation page"]
        x5["Z8.6 Probe gate<br/>on the host"]
    end

    land --> scaf
    land --> base
    scaf --> pure
    scaf --> store
    scaf --> kit
    s1 --> n0
    pure --> adm
    store --> adm
    adm --> run
    n0 --> run
    kit --> run
    run --> eff
    base --> gate
    s3 --> gate
    eff --> kanban --> disp --> calls
    gate --> pers
    disp --> pers
    calls --> cards
    pers --> switch
    eff --> api --> sse --> ui3
    api --> cards --> tg --> switch
    eff --> mail --> switch
    cards --> imp --> switch
    s4 --> switch
    switch --> life --> sim
    life --> coord
    s1 --> n1
    switch --> n1
    switch --> vault
    s3 --> cred
    vault --> cred
    switch --> clock --> inc
    vault --> inapi
    switch --> ops --> nixm
    inc --> dep
    inapi --> dep
    nixm --> dep
    coord --> dep
    pure --> x1
    s2 --> x2
    x1 --> x2
    eff --> x3
    x2 --> x3
    vault --> x3
    clock --> x4
    life --> x4
    x3 --> x4 --> x5
    nixm --> x5
```

What the graph says in words:

- **Three things block everything**: the assistant line reaching `develop` (`Z9.1`), the crate
  scaffold (`Z9.2`) and the N0 trial (`S1`), because conditions are in every definition.
- **The harness seam (`Z9.4`) blocks only personas**, not the engine: M1 does not wait for it.
- **Surfaces wait for effects and the guard**, because the Telegram outbox row *is* the effect
  record and a card answer is a guarded transaction.
- **N2 has four independent entry points** (`Z8.1` after the pure rules, `Z8.2` after `S2`, `Z8.3`
  after effects and the vault, `Z8.7` after the clock), which is why it can run beside the critical
  path.

## 5. What runs in parallel

### 5.1 Lanes per milestone

Each lane is one git worktree on one branch with a write scope no other lane of the same milestone
shares. Three to four writer lanes at once is the practical limit: every lane ends in the same
review queue.

| Milestone | Lane | Branch | Write scope |
| --- | --- | --- | --- |
| M0 | scaffold | `feat/assistant-scaffold` | new crate manifests, `scripts/ci/`, `.github/workflows/ci.yml`, workspace `Cargo.toml` and `Cargo.lock` |
| M0 | baseline | `test/harness-baseline` | recordings and tests inside `crates/withnav-harness` only |
| M0 | spikes | none (throwaway, outside the repository) | reports under `.scratch/assistant-engine/` |
| M0 | rig | `test/assistant-vm-rig` | `nix/vm/`, `tests/vm/` |
| M1 | core | `feat/assistant-core-rules` | `crates/assistant-core/`, `crates/assistant-api/` (envelope) |
| M1 | expressions | `feat/assistant-n0` | `crates/assistant-core/src/n0/` |
| M1 | store | `feat/assistant-store` | `crates/assistant-engine/src/store/` |
| M1 | runtime (after the three above) | `feat/assistant-runtime` | the rest of `crates/assistant-engine/src/` |
| M2 | seam | `feat/harness-tool-gate` | `crates/withnav-harness/` |
| M2 | kanban | `feat/assistant-kanban` | engine `kanban/`, `dispatcher/`, their store files |
| M2 | personas (after seam and kanban) | `feat/assistant-personas` | host `personas/`, `models.rs` |
| M3 | web API | `feat/assistant-web-api` | host `web/`, `crates/assistant-api/src/web/` |
| M3 | Telegram | `feat/assistant-telegram` | host `telegram/` |
| M3 | mail | `feat/assistant-mail` | host `mail/` |
| M3 | screens | `feat/assistant-web-screens` | `crates/assistant/web/src/` |
| M3 | integrator (last) | `feat/assistant-host-switch` | host `main.rs`, `wiring.rs`, deletions |
| M4 | definitions | `feat/assistant-definitions` | core `definitions/`, engine `lifecycle/`, `simulation/` |
| M4 | N1 | `feat/assistant-n1` | `crates/assistant-n1-worker/`, engine `n1/` |
| M4 | secrets | `feat/assistant-vault` | engine `vault/`, core `masking/`, host secret entry routes |
| M4 | seam | `feat/harness-credential-source` | `crates/withnav-harness/`, `crates/withnav-provider/` |
| M5 | time | `feat/assistant-clock` | core `schedule/`, engine `scheduler/` |
| M5 | inputs | `feat/assistant-input-api` | host `web/input/`, engine `admission/` credentials |
| M5 | operations | `feat/assistant-maintenance` | engine `store/maintenance/`, `nix/` |
| M7 | pure N2 | `feat/assistant-extension-format` | core `extension/`, `crates/assistant-api/src/extension/`, the Python SDK |
| M7 | launcher | `feat/assistant-launcher` | `crates/assistant-launcher/` |
| M7 | broker | `feat/assistant-broker` | engine `broker/`, `egress/` |

Module names are indicative; the detailed plans fix them.

### 5.2 Shared write scopes and how collisions are avoided

| Shared place | Why lanes collide | Rule |
| --- | --- | --- |
| `store/` migrations | two lanes add the next number | each detailed plan reserves its migration numbers; one SQL file and one Rust module per domain (`store/kanban.rs`, `store/cards.rs`) |
| `Cargo.lock`, workspace `Cargo.toml` | every new dependency rewrites the lock file | the scaffold lane adds all crates and all known new dependencies in M0; a later dependency is its own small pull request |
| `crates/assistant-api` | every surface adds bodies | one module per area (input, web, N1 frames, extension frames, launcher messages); a lane writes only its module |
| generated TypeScript and OpenAPI | regenerated by any lane touching `assistant-api` | never edited by hand; regenerated in the lane that changed the Rust type; CI fails on drift |
| host `main.rs`, `wiring.rs` | every feature needs wiring | only the integrator lane of a milestone edits them, after the feature lanes merged |
| `crates/withnav-harness` | WithNav's own work continues there | only the two seam lanes, each as one pull request (ground rule 3) |
| the engine's step executors | each milestone adds step kinds | one file per step kind; the dispatch table is edited by the runtime lane only |

### 5.3 Interfaces fixed before lanes start

Parallel lanes need the shapes they share before they diverge. Each milestone starts with one small
pull request that fixes them, with types and empty bodies:

| Before | Fixed first |
| --- | --- |
| M1 | the transition function signatures, the store's public functions for admission, claims and effects, the `Permit` type, the envelope |
| M2 | the six port traits of [zoom 9, section 4](../assistant-tech/09-software-architecture.md#4-ports-between-the-engine-and-the-host), the tool gate trait in the harness, the schemas of persona-facing tools |
| M3 | the route table with its classes, the list-item bodies, the change-log row, the card binding |
| M4 | the definition schemas of every kind, the N1 frames, the vault's functions |
| M7 | the extension frames, the launcher messages, the operation description |

## 6. Test strategy

### 6.1 Five layers

| Layer | What it runs against | What only it can prove | Runs |
| --- | --- | --- | --- |
| **Unit** | pure functions of `assistant-core` | every transition, guard and validation rule over its whole input table; N0 against CPython | every pull request |
| **Engine integration** | the real engine on a temporary `engine.db`, fake ports, controlled clock, crash points | atomicity and restart: what the state is after a kill at each commit | every pull request |
| **API** | the host's router in process, fake Telegram, fake Thunderbird extension, fake provider | wire shapes, status codes, credentials per route class, stream replay | every pull request |
| **Virtual machine** | the built binaries under systemd in a NixOS machine, real Thunderbird and browser | what the owner sees and does; behaviour across real process kills, power cuts and clock changes | at each milestone gate, on demand |
| **Owner's host** | the deployed services | isolation, credentials delivery, backups, real Telegram and mailbox | M6 and M7 gates |

The first three follow existing practice: `tests/api.rs` already drives the router in process, the
gateway tests use fake HTTP servers, and the harness's `test-support` feature provides scripted
model streams and park points.

### 6.2 The engine test kit (`V.2`)

Written once in M1, used by every later milestone:

- **Crash points**: a named point after each commit, behind the engine's `test-support` feature
  (no-ops without it, like the harness's `session/test_points.rs`). A test stops the engine at a
  point, opens the same database again and asserts the state.
- **Fake ports**: scripted persona and step sessions, a decision model with fixed answers and a call
  counter, a recording actuator with success, definite failure, timeout and "accepted then timed
  out" modes, a controlled clock.
- **Fake outside services**: Telegram Bot API, the Thunderbird extension's JSON-RPC, a model
  provider, a decision server reporting tokens. The same fakes serve the API layer and the virtual
  machine.

### 6.3 The contract matrix (`V.1`)

The ten "Checks" tables hold 244 contract rows:

| Zoom | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 | 10 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Rows | 20 | 14 | 16 | 16 | 13 | 15 | 14 | 45 | 39 | 52 |

One file, `docs/architecture/assistant-plan/contracts.md`, lists every row with its zoom, its
milestone, its test layer and the name of its test. A script compares the file with the test names
that exist and fails CI on a row marked done without a test. Rows of zoom 9 marked *build* are
proven by the build itself and are listed with the CI step that enforces them.

### 6.4 Tests per milestone

| Milestone | Unit | Engine integration | API | Virtual machine | Owner's host |
| --- | --- | --- | --- | --- | --- |
| M0 | none | none | none | rig proven on today's assistant | N2 isolation trial (throwaway) |
| M1 | transitions, guard decision, canonical form and hash, N0 differential test | zoom 1 rows on the real schema; zoom 2 rows on connections, claims, constraints | none | none | none |
| M2 | task transitions per actor, gate decision | delivery once, reservation recovery, lock fencing, calls and request ids | harness tests of the seam (F1 to F9), host tests over every composition | none | none |
| M3 | Telegram formatting and splitting, card binding | mail batch atomicity, outbox as effect record, card answered once | every route class and error code, stream replay and resync, generated types drift | invoice journey; pairing; card on each surface; kill during a send | none |
| M4 | every validation rule with its counter-example, diff by step id, masking forms | approval and draining, simulation isolation, N1 limits and worker death, vault rotation | drafts, simulations, secret entry | owner creates, simulates, approves, rolls back; secret entry; secret scan of every artifact | none |
| M5 | schedule arithmetic, quiet hours, budget boundaries across clock changes | purge, backup and restore, disk floor, watchdog, catch-up | input API acknowledgement table, HMAC, settings writes | clock jumps, power cut, restore drill, digest | none |
| M6 | none new | none new | none new | full acceptance run on the release candidate | deployment checks, seven-day observation |
| M7 | bundle format, network rules, operation description | broker with a fake launcher: latch, limits, staged writes, doubt per class | extension proposal routes | creation page and owner-started tests | probe, lease lapse, real cgroup limits |

### 6.5 Real tests in a virtual machine driven by computer use

**Why.** The lower layers prove the engine against fakes. They cannot prove that the owner can pair
his phone, read a diff, press the right button, or that the service survives a real `SIGKILL` under
systemd with a real Thunderbird beside it. Nothing of this kind exists in the repository today; the
rig is new work (`S4`, then `V.3` and `V.4`).

**The machine.** A NixOS virtual machine defined in the repository's flake, started with QEMU on the
workstation:

- the assistant binaries as systemd services (a plain unit until M5, then the real NixOS module, so
  the module is itself under test);
- a desktop session with a browser and Thunderbird, the Thunderbird extension installed, and a local
  mail server holding a test mailbox that a fixture script fills;
- the fake Telegram Bot API and the fake model provider of the test kit, for repeatable runs;
- a second, **real** mode used only for short smoke runs: a dedicated test bot in a test group and
  a real provider, reached over the network.

**Two drivers, two jobs.**

| Driver | Does | Example |
| --- | --- | --- |
| A script (the NixOS test driver) | everything a machine can do exactly: start, wait for a unit, kill a process, cut power, move the clock, drop a mail in the mailbox, query `engine.db` and the web API | "kill the engine while the outbox row is *sending*, restart, read the row: it must be *ambiguous*" |
| An agent using computer use on the machine's screen | what the owner does with his eyes and hands | "open the pairing link, find the card for workflow Receipt, read the diff aloud, press Approve" |

**The rule that keeps this honest.** A model reading a screenshot can be wrong. Every scenario step
therefore has two parts: the gesture the agent performs, and a **state query** the script runs
afterwards (a web API read or an SQL query) that alone decides pass or fail. The agent's description
of what it saw is kept as evidence and is compared with the state: a mismatch (the agent reports
"Approved" while the card is still pending) is a finding in itself, about the screen.

**Scenarios** are files under `tests/vm/scenarios/`, one per owner story, in a fixed shape: starting
state, steps (gesture, expected screen, state query), evidence to keep (screenshots, API snapshots,
a copy of `engine.db`, the service journal). A run produces a folder with a verdict table.

| Scenario | First needed | Covers |
| --- | --- | --- |
| Pair a browser from the command-line link | M0 (on today's code), M3 | story 6 groundwork |
| Invoice then receipt | M3 | stories 5, 9, 14 |
| One card, two surfaces, one answer | M3 | story 6 |
| Suspicious mail set aside | M3 | story 8 |
| Kill during a Telegram send | M3 | story 11 |
| Create, simulate, approve, roll back a workflow | M4 | stories 2, 3 |
| Create a persona with its topic | M4 | story 4 |
| Enter a secret on the one-time page | M4 | story 7 |
| Missed digest, quiet hours, clock change | M5 | story 10 |
| Source that cannot be checked | M5 | story 12 |
| Settings without editing files | M5 | story 15 |
| Restore a backup taken before a send | M5 | story 11 |
| Extension created, tested, approved, called | M7 (on the host for isolation, in the machine for screens) | story 13 |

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
    closed --> g4{"G4 Host gate<br/>(M6, M7 only)"}
    g4 --> live["In use on the owner's host"]
```

### 7.1 G1: repository checks (every pull request)

The list of `AGENTS.md`: `cargo build --workspace --bins`, `cargo test --workspace --features
test-support`, `cargo clippy --workspace --all-targets --features test-support -- -D warnings`,
`cargo fmt --check`, and `npm run compile` in `vscode-withnav/` when the extension changed. Added by
`Z9.2`:

- the boundary script over `cargo tree` and `cargo metadata` (zoom 9 checks A1 to A3, C1 to C3);
- the feature comparison for WithNav built alone and in the workspace (B1);
- the engine's `clippy.toml` refusing `rusqlite` types outside `store/` (D1);
- the assistant web app's `typecheck` and `test` (today CI runs these for `webui/` only);
- regeneration of TypeScript and OpenAPI with failure on a difference (W3), from M3;
- the Windows job staying green with the Linux-only crates stubbed (W1).

### 7.2 G2: WithNav parity (every pull request touching shared code)

"WithNav behaviour unchanged" is a product requirement
([product specification, section 12](../assistant-engine.md#12-technical-specification-workstreams)).
It is checked, not assumed:

| Check | Evidence |
| --- | --- |
| The agent loop and the permission decision emit the same events in the same order | recordings made by `Z9.3` **before** any seam exists, compared after (zoom 9 check F9). The workspace already uses `insta` for the terminal client; the loop, permission and bus tests assert events today but hold no full-order recording, so `Z9.3` adds them |
| WithNav's composition did not move | the existing test pinning every field of `HostComposition::withnav()`, extended with each new field at its "off" value |
| No assistant crate leaks into WithNav's build | boundary script; feature comparison |
| Provider selection and authentication are unchanged with the credential source off | provider tests on the existing credential path (`Z9.8`) |
| The release build carries no test seam | `cargo check --workspace --release` and `cargo check -p withnav --features test-support --release` |
| Windows still builds and tests | the Windows job |
| The built `nav` still passes its acceptance self-test | the WithNav self-test on the terminal client, run on the branch before a seam merges |
| No changelog entry | a seam must not change WithNav's behaviour; an entry needed in `CHANGELOG.md` is a sign it did |

### 7.3 G3: milestone gate

A milestone closes when:

1. every contract row assigned to it in the matrix names a test, and those tests pass on `develop`;
2. its scenarios (section 6.5) ran on the merged code, with their evidence folder kept;
3. its demonstration (section 3) was shown to the owner;
4. the codebase map (`ARCHITECTURE.md`) describes what now exists;
5. no item of section 8.3 that the milestone depends on is still open.

### 7.4 What "parity with the proof of concept" means at M3

The proof of concept is deleted in M3, so its proven safety properties must exist as engine tests
first. Its test suite (about 166 tests) is sorted in the zoom plans into: carried over as an engine
or host test, already covered by a contract row, or obsolete with the code it tested. The properties
that must survive, wherever the code moves:

- only an authenticated owner action approves; an approval covers one exact version and applies once;
- a stale or invalid draft changes neither the active version nor any right;
- an ambiguous send is never resent after a crash; an effectful turn of uncertain outcome is not rerun;
- the mail cursor, the dispositions and the health checkpoint advance together (today documented as
  one transaction but without a fault-injection test: the engine adds it);
- Telegram: owner, group and topic checks; card token bound to one card and one answer; no silent
  rerouting;
- pairing codes are single-use; cookies, CSRF and origin checks hold;
- the assistant's directories never overlap WithNav's.

### 7.5 G4: host gate

| Before | Checks on the owner's host |
| --- | --- |
| M6 | vault key delivered by systemd credentials, missing-key start tells the owner; nightly backup lands in the backed-up space without the key; restore drill; a known secret value searched in every store, log, trace and backup; real Telegram rights check; real Thunderbird restart survived |
| During M6 | each day: no duplicate send, no run left `dispatching`, every incident told once, writer queue delay and WAL size within what M5 measured |
| M7 | the isolation probe passes for the current fingerprint; a lapsed lease kills every invocation; N2 stays disabled on a fingerprint change |

## 8. Spikes, risks and open points

### 8.1 Spikes

Each spike is throwaway work outside the repository, with thresholds fixed before it runs and a
written result. A spike that fails changes the plan as shown.

| Spike | Question | Method and threshold | Gates | If it fails |
| --- | --- | --- | --- | --- |
| **S1** N0 and N1 | Can a model write the typed Python subset reliably, can it be checked, does Monty run the transforms within limits? | the trial of [zoom 5, section 6](../assistant-tech/05-code-n0-n1.md#6-trial-before-the-choice-is-recorded): 27 of 30 conditions, 13 of 15 transforms, no false accept, every limit enforced | `Z5.1` (M1), `Z5.2` (M4); produces the ADR | N0 switches to CEL (M1 slips by the trial's length); N1 falls back to CPython, which needs the launcher, so `Z5.2` moves after `Z8.2` |
| **S2** N2 isolation | Does the sandbox profile hold on the owner's NixOS host, at acceptable start cost? | the trial of [zoom 8, section 6.3](../assistant-tech/08-n2-extensions.md#63-trial-before-an-adr): every probe contract, cold start p95 under 300 ms, review p95 under 2 s | `Z8.2` and later; produces the ADR | isolation: Wasm components become the lead and zoom 8 is revised; latency: long-lived processes for read tools are reopened. Neither touches M1 to M6 |
| **S3** Harness seams | Are the assumptions of [zoom 9, section 5.6](../assistant-tech/09-software-architecture.md#56-points-to-verify-in-the-harness) true, and is each seam additive? | tests on the current harness, listed below | `Z9.4` (M2), `Z9.8` (M4) | the seam's design is revised in zoom 9 before any harness pull request |
| **S4** Virtual machine rig | Can a NixOS machine run the assistant with Thunderbird, its extension and a browser, and can an agent drive it? | the pairing scenario on today's code passes three times in a row, with the state query deciding | M3 gate | scenarios fall back to the script driver plus a human checklist for the gestures |
| **S5** Mail sending | Can the Thunderbird connector send, and find a sent mail by `Message-ID`? | read the extension's interface; try on a test account | whether mail sending is *verifiable* or stays *non-idempotent* (zoom 1, 6.2) | no change of plan: sending stays non-idempotent, as the specification already assumes |

What `S3` must establish, starting from what a reading of the code on 2026-12-08 shows:

| Point | Read in the code | Still to prove by a test |
| --- | --- | --- |
| No generic deadline on native tools | `tools/mod.rs` awaits the tool directly; only MCP calls have `call_timeout_ms` | a synchronous workflow call held 50 minutes under a controlled clock |
| The root watchdog and a long call | interval from settings (`agent.watchdog_interval_secs`, zero disables); a "stuck" verdict stops at a boundary and counts in-flight calls | that verdict is not reached during a card wait, or the host's setting is what prevents it |
| Engine tools reinstalled on resume | `configure_session_actor` runs for fresh and resumed actors | a resumed persona session still has its engine tools and its gate |
| One place to consult the gate at dispatch | `execute_call` has one production caller; the decided, control, yolo and resumed paths all reach it | the gate count equals the dispatch count on every path (check F1) |
| Sub-agents inherit the gate | one composition per service | a sub-agent's call is refused by the parent's gate |
| A cut turn leaves no partial assistant message | not established | kill a turn mid-stream and read the conversation store |
| Host-supplied provider key | not present: the service resolves the key itself from `auth.json` or the environment; the provider client accepts a key as an argument | a design for the smallest additive hook, with WithNav's path untouched |

### 8.2 Risks

| Risk | Consequence | Mitigation |
| --- | --- | --- |
| The assistant line stays outside `develop` | the harness seams cannot be reviewed as WithNav changes; every week of WithNav work widens a 188-commit merge | `Z9.1` first, with the parity gate on the extraction itself |
| A harness seam changes WithNav | a regression in the released product | recordings before the seam, one pull request per seam, field off by default, self-test before merge |
| The N0 checker costs more than planned | M1 slips | effort budget fixed before `S1`; CEL is the pre-agreed switch |
| Monty does not cover real transforms | N1 needs CPython and therefore the launcher | workflows work without `transform` steps until then; `Z5.2` is not on the path to M3 |
| Isolation cannot be verified on the host | no N2 | N2 is the last milestone and the product is usable without it; Wasm fallback |
| Lanes collide in the store | merge conflicts, broken migrations | section 5.2; squash before deployment |
| Thunderbird's interface is unstable (port and token per start, listing is not a snapshot) | missed or repeated mail | fake extension tests for each failure; real Thunderbird in the virtual machine; "couldn't check" instead of guessing |
| The fake Telegram hides a real behaviour | a doubt or a format error in production | real-mode smoke run at M3 and M6; outbox states already proven by the current gateway |
| Computer-use runs are flaky or misread the screen | false passes or noise | the state query decides; scenarios are short; three consecutive passes for the rig |
| The specification has gaps (8.3) | a lane invents a rule | ground rule 1; the detailed plan of each zoom lists its gaps and who decides |
| 244 contract rows drift from the tests | a milestone closes with an unproven property | the matrix and its CI script |
| The single writer delays claim renewals | reclaimed runs, false doubts | measured from M1 (writer queue delay); load test with purge and backup in M5 |
| Real models make tests slow and costly | tests are skipped | fake provider by default; real models only in the smoke runs and the `S1`, `S2` trials |
| The web app is built on the proof-of-concept API and a mock server | screens lag the API | generated types from M3; screens are their own lane per milestone |

### 8.3 Open points to settle before the work that needs them

| Open point | Where it comes from | Who | Needed before |
| --- | --- | --- | --- |
| Merge the assistant line into `develop` now, as one reviewed change | this plan (`Z9.1`) | owner | M0 closes |
| Deploy without N2 first (M6 before M7) | this plan | owner | M5 closes |
| N0 language and N1 runtime (ADR) | zoom 5, trial pending | `S1`, then owner | M1 |
| Revoke button without a card | zoom 6, section 7 | owner | M4 |
| Tool gate and provider credential seams | zoom 9, proposed and unverified | `S3` | M2, M4 |
| Active-time accounting and lock renewal while a synchronous call waits on a card | zooms 4 and 9 | `S3`, zoom 4 plan | M2 |
| How built-in definitions (the coordinator persona, the digest workflow) are installed and upgraded with a release, since every other definition needs a card | not stated in zoom 3 | specification amendment | M2 (coordinator), M5 (digest) |
| What a mail event carries (`mail.received@1` fields) and which code extracts them before admission; today's extraction is invoice-shaped | zoom 7, section 5; zoom 9, section 8 | specification amendment | M3 |
| `web_fetch` for personas: authorization and egress policy | zoom 9, section 5.4 | specification amendment | M4, or left out of the first version |
| Wait and resume contract for a persona calling an N2 tool directly; authorization of coordinator-mediated reads | zoom 8, section 10 | specification amendment | M7 |
| Coordinated backup and restore of extension bundles; identity of the N1 runtime closure | zooms 8 and 9 | specification amendment | M7, M4 |
| N2 isolation (ADR) | zoom 8, probe pending | `S2`, then owner | M7 |
| Change-log retention (24 hours proposed) | zooms 2 and 10 | zoom 2 plan | M3 |
| Payments | out of scope of the product specification | owner, later | not in this plan |

## 9. Reuse and replacement

What happens to the code that exists. "Carried" means the logic and its tests move; "pattern" means
the idea is rebuilt in the new place without sharing the code.

| Today | Fate | Goes to | When |
| --- | --- | --- | --- |
| `workflow/runtime.rs`, `model.rs`, `definition.rs`, `bridge.rs`, `setup.rs` (fixed invoice step sequence) | replaced | engine workers and step executors; the journey becomes two definitions (new invoice, receipt) | deleted in M3 |
| `workflow/mandate.rs` (owner-only grants, exact-version approval) | carried | core guard decision, engine approval transaction | M1, M3 |
| `workflow/edit.rs`, `edit/replay.rs`, `authoring.rs`, `studio.rs`, `edit_tools.rs` (stale-base check, one pending edit, diagnostics, replay sandbox) | carried as rules and pattern | core validation and diagnostics, engine lifecycle and simulation; the scripted extraction and the run inside the writer transaction are not kept | M4; deleted in M3 with a gap accepted between M3 and M4 (no editing) |
| `workflow/extraction.rs` | open (section 8.3) | host `mail/` if a generic extraction is specified | M3 |
| `store.rs`, `domain.rs` (`work.db`, three write connections) | replaced | `engine.db` behind one writer thread; the atomic mail cursor and the Telegram outbox states are carried into `store/` | M1, M3 |
| `ask.rs` (durable queue, recovery assuming sessions die with the process) | carried as pattern | dispatcher wake loop, host `personas/` | M2 |
| `persona_host.rs`, `persona_mcp.rs`, `profile.rs`, `personas.rs` | adapted | host `personas/`; one service per persona version; the bearer no longer reaches owner messages; MCP servers with a `command` refused | M2 |
| `gateway/telegram.rs` (long polling, offset with inbox row, outbox, card tokens) | adapted | host `telegram/`; the outbox row becomes the effect record with the guard at *sending* | M3 |
| `mail/thunderbird.rs` | adapted | host `mail/`; one admission call per reconciled batch | M3 |
| `api.rs`, `api/`, `channels.rs`, `assets.rs` (`/v1/` routes with untyped JSON) | replaced route by route | host `web/` under `/api/v1/` with route classes and explicit bodies | M3 |
| `pairing.rs`, `auth.rs` (`browser.db`) | kept | host `web/`; base of the secret entry link; the origin check stops accepting a missing `Origin` | M3, M4 |
| `settings.rs` (`assistant.json`) | read once | seeds the `setting` table | M3 |
| `routine.rs`, `facts.rs`, `host.rs` (digest, observation analysis) | replaced or deleted | the digest becomes a scheduled workflow | deleted in M3; digest back in M5 |
| `decision_flows.rs` | adapted | host `models.rs` (decision-model adapter reporting tokens) | M2 |
| `mailbox.rs`, `seed.rs` | kept for tests | fixtures | M3 |
| `dirs.rs` | kept | host | unchanged |
| `web/` (React app, mock server, flow canvas, decision card) | adapted screen by screen | same place, on generated types | M3 to M7 |
| Harness: session service, agent loop, bus next-turn delivery, session store, permission decision, MCP manager, skills, redaction, `test-support` | reused unchanged | through the ports | M2 onward |
| Harness: `HostComposition` | extended by two optional seams | tool gate (M2), provider credential source (M4) | own pull requests |
| Harness: secret store and `request_secret`, `bash`, `fetch`, editor and memory-register tools, permission questions, yolo and bypass | not used by the assistant | refused by the allow-list and the gate | M2 |
| Harness MCP child supervision (cleared environment, process group, kill on drop) | pattern | reimplemented in the engine for N1 workers and the launcher client | M4, M7 |
| InstinctFlow expression limits and diagnostic format | pattern | N0 | M1 |

Between M3 and M4 the owner cannot edit a workflow from the web app, which the proof of concept
allowed. This is accepted: the proof of concept never ran on real data, and keeping its editor alive
on the new engine would be code written to be deleted.

## 10. One section per zoom

Every detailed plan `NN-<zoom>.md` contains, in this order:

1. the specification sections it implements, and its open points with who decides each;
2. the interfaces it fixes before parallel work (types, traits, bodies, migration numbers);
3. its steps, each one pull request: branch, write scope, what changes, tests added, "done when";
4. the fakes and fixtures it needs from the test kit, or adds to it;
5. its contract rows: each one with its test name, layer and milestone (the source of the matrix);
6. the existing code it carries, adapts or deletes, and the existing tests it carries;
7. what it needs from other zooms and what it gives them, by work package id.

### Zoom 1: execution core → `01-execution-core.md`

Specification: [01-execution-core.md](../assistant-tech/01-execution-core.md). Contract rows: 20.

| Work package | Content | Depends on | Milestone |
| --- | --- | --- | --- |
| `Z1.1` | pure transition functions of runs, claims and effects; effect classes | `Z9.2` | M1 |
| `Z1.2` | admission: authorization recheck, digest lookup, conflict, one run per subscribed workflow, held runs | `Z2.2`, `Z7.1` | M1 |
| `Z1.3` | worker pool, claims with generation, `parallel` and `queued` modes, one checkpoint per node, allowance, node timeouts, retries, failure branch, cancellation | `Z1.2` | M1 |
| `Z1.4` | effects: two commits, effect key, doubt at restart per class, one incident on an unknown outcome | `Z1.3`, `Z6.2` | M1 |
| `Z1.5` | step executors, by tranche: programmed steps (M1); task, find tasks, call workflow, ask (M2); decide, tool-less LLM (M3); transform, LLM with tools, agent (M4); schedule (M5) | each tranche on its zoom | M1 to M5 |
| `Z1.6` | calls: workflow to workflow (synchronous, depth 5, worker released); persona to workflow, synchronous or background, request id, result attached to the task | `Z4.1` | M2 |
| `Z1.7` | waits on a card or a child run without holding a worker; a `queued` run keeps its turn; the engine side of a card: its record, its deadline and its single answer transaction (the two surfaces come with `Z10.3`) | `Z1.6` | M2 |
| `Z1.8` | failure streak and invalid workflow; run history; measurements (spans, counters) | `Z1.3`; complete with `Z4.7` | M1, M5 |

The detailed plan must settle: the exact store functions shared with zoom 2; how a step executor is
registered so that later tranches add files without editing existing ones.

### Zoom 2: data and storage → `02-data-and-storage.md`

Specification: [02-data-and-storage.md](../assistant-tech/02-data-and-storage.md),
[ADR 0018](../../adr/0018-assistant-sqlite-storage.md). Contract rows: 14.

| Work package | Content | Depends on | Milestone |
| --- | --- | --- | --- |
| `Z2.1` | writer thread with acknowledged jobs, read-only connections, connection settings asserted at start, migration runner with a consistent copy first, timing of every transaction | `Z9.2` | M1 |
| `Z2.2` | schema by tranche: events, runs, node results, effects, outputs, definitions, grants, key-value, settings, minimal task (M1); task, usage, persona, card (M2); Telegram tables, mail checkpoint, rejected mail, change log, request keys (M3); change, secret (M4); schedule (M5); extension tables (M7) | `Z2.1` | M1 to M7 |
| `Z2.3` | daily purge in batches, held runs past retention, WAL checkpoint, `secure_delete` | `Z2.2` | M5 |
| `Z2.4` | nightly backup, restore that stops every unfinished run, free-space floor refusing admission and commit 1 | `Z2.2` | M5 (the floor's hook exists from M1 with a fake probe) |

The detailed plan must settle: the migration numbering reserved per zoom; the squash before M6; the
change-log retention; which tables of today's Telegram and pairing code are kept "as today".

### Zoom 3: definitions → `03-definitions.md`

Specification: [03-definitions.md](../assistant-tech/03-definitions.md). Contract rows: 16.

| Work package | Content | Depends on | Milestone |
| --- | --- | --- | --- |
| `Z3.1` | JSON format, one JSON Schema per kind, defaults filled, canonical form, hash; workflow kind first, then persona, input, event kind, extension | `Z9.2` | M1, then per kind |
| `Z3.2` | validation: shape, lexical scope, loops, types, outputs on every route, mandatory outcomes, actuators, calls, limits; diagnostics with code, path and step id | `Z3.1`, `Z5.1` | core rules M1, all M4 |
| `Z3.3` | creation path only: import, validation, card, activation of a new workflow or persona | `Z10.3` | M3 |
| `Z3.4` | lifecycle: drafts, proposal, approval transaction (stale base, rights delta), draining, activation, rollback, owner edits | `Z3.3` | M4 |
| `Z3.5` | diff by stable step id, rights delta, affected readers; full diff on the web, summary on Telegram | `Z3.4` | M4 |
| `Z3.6` | simulation on recent events: snapshot reads, in-memory writes, fake actuators, real models, own budget | `Z3.4` | M4 |
| `Z3.7` | persona definitions; grants derived at activation; a new version applies to new sessions | `Z6.2`, `Z9.6` | M2 (built-in and test personas), M4 (created at run time) |
| `Z3.8` | the coordinator's structural tools (write a draft, propose, disable and wait, roll back), each ending in a card | `Z3.4` | M4 |
| `Z3.9` | export of canonical files; import of an unchanged definition is a no-op | `Z3.3` | M4 |

The detailed plan must settle: the installation of built-in definitions (open point); the JSON Schema
and canonicalization crates; which diagnostics of today's editor are carried unchanged.

### Zoom 4: kanban and dispatcher → `04-kanban-and-dispatcher.md`

Specification: [04-kanban-and-dispatcher.md](../assistant-tech/04-kanban-and-dispatcher.md).
Contract rows: 16.

| Work package | Content | Depends on | Milestone |
| --- | --- | --- | --- |
| `Z4.1` | task model, transition table per actor, who may create for whom, revision compare-and-set | `Z1.4` | M2 |
| `Z4.2` | waiting keys, the find-tasks step, update by revision | `Z4.1`, `Z5.1` | M2 |
| `Z4.3` | dispatcher: notification and 30-second sweep, delivery in one transaction, reservation recovery, settlement at startup, concurrency limits with the incident slot | `Z4.1` | M2 |
| `Z4.4` | lock renewal by the host loop, fencing in every write, the `finish` tool, expiry policy, maximum working duration | `Z4.3`, `Z9.6` | M2 |
| `Z4.5` | cost counting from reported tokens and the price table, refusal of an unpriced model, daily and hourly limits, per-task ceiling, pause holding linked workflows, the coordinator's fixed message | `Z4.3` | M3 |
| `Z4.6` | owner tasks, suggestions expiring silently, one reminder per due date | `Z7.7` | M5 |
| `Z4.7` | watchdog and incidents: stuck run, interrupted task, the coordinator's incident tools, direct owner notice when an incident cannot be handled | `Z1.8`, `Z4.5` | M5 |

The detailed plan must settle: active-time accounting during a card wait (open point); the order of
the three recovery actors (watchdog, startup settlement, sweep) so that one incident is created.

### Zoom 5: code levels N0 and N1 → `05-code-n0-n1.md`

Specification: [05-code-n0-n1.md](../assistant-tech/05-code-n0-n1.md). Contract rows: 13. Starts
with spike `S1` and its ADR.

| Work package | Content | Depends on | Milestone |
| --- | --- | --- | --- |
| `Z5.1` | N0: parser of the subset, checker against declared schemas (guards on optional fields), evaluator, `dates` module with its Python reference, differential test against CPython | `S1`, `Z3.1` | M1 |
| `Z5.2` | N1: frames, the worker binary, the supervised pool, the three limits with process-level enforcement, determinism | `S1`, `Z9.2` | M4 |
| `Z5.3` | examples run at validation; re-run of every active definition on a runtime upgrade; live examples for the web editor | `Z5.2`, `Z3.2` | M4 |

The detailed plan must settle: the outcome of `S1` (own checker, Monty's, or CEL); how CI provides
CPython for the differential test; the CPython fallback only as a note, since it depends on the
launcher.

### Zoom 6: rights, guard and secrets → `06-rights-guard-secrets.md`

Specification: [06-rights-guard-secrets.md](../assistant-tech/06-rights-guard-secrets.md). Contract
rows: 15.

| Work package | Content | Depends on | Milestone |
| --- | --- | --- | --- |
| `Z6.1` | the guard's decision over a snapshot of rights, and the fixed floor, as pure functions | `Z9.2` | M1 |
| `Z6.2` | the guard transaction joined to commit 1; the `Permit` type with its compile-failure tests; grants derived from definitions with provenance; immediate revocation; additions at activation, removals at approval | `Z6.1`, `Z2.2` | M1 |
| `Z6.3` | the tool gate's decision (pure) and its host implementation; file tools confined to the persona folder on the resolved target; the allow-list of harness tools pinned by a test | `Z9.4` | M2 |
| `Z6.4` | owner identity for card answers on both surfaces, expiry judged at processing; network exposure (public origin, trusted proxies, cookie rules) | `Z10.1` | M3 |
| `Z6.5` | vault: key from systemd credentials, key-check value, authenticated encryption bound to name and owner, rotation at startup; masking of every vault value in raw, JSON, base64, percent and hex forms | `Z2.2` | M4 |
| `Z6.6` | temporary rights by card (date or one task); the revoke gesture if the owner keeps it | `Z3.4` | M4 |
| `Z6.7` | one-time secret entry link bound to (name, owner), consumed only by a successful `POST` | `Z6.5`, `Z10.7` | M4 |

The detailed plan must settle: the revoke decision; how the missing-key start is tested without
systemd in CI; the list of places the secret scan reads.

### Zoom 7: inputs and APIs → `07-inputs-and-apis.md`

Specification: [07-inputs-and-apis.md](../assistant-tech/07-inputs-and-apis.md). Contract rows: 14.

| Work package | Content | Depends on | Milestone |
| --- | --- | --- | --- |
| `Z7.1` | the envelope, the canonical digest of sender fields, the per-event outcomes | `Z9.2` | M1 |
| `Z7.2` | mail connector: discovery that fails closed, list and count reconciliation, three dispositions, one transaction per account batch, "couldn't check" without advancing | `Z1.2` | M3 |
| `Z7.3` | injection filter through the decision model and local extraction before admission; nothing raw stored | `Z9.6` | M3 |
| `Z7.4` | explicit request, response and stream types; generated TypeScript and OpenAPI; drift check in CI | `Z10.1` | M3 |
| `Z7.5` | change log written with the state it describes; stream with watermark, replay and resync | `Z2.2` | M3 |
| `Z7.6` | `POST /api/v1/events`: bearer or HMAC per source, the acknowledgement table, event-kind definitions, source credentials in the vault, the frame for provider webhook adapters | `Z6.5`, `Z3.4` | M5 |
| `Z7.7` | clock source and schedules: catch-up policies, time zone, daylight-saving rules (arithmetic in core) | `Z1.2` | M5 |

The detailed plan must settle: the mail event's fields and extraction (open point); the result of
`S5`.

### Zoom 8: N2 extensions → `08-n2-extensions.md`

Specification: [08-n2-extensions.md](../assistant-tech/08-n2-extensions.md). Contract rows: 45.
Starts with spike `S2` and its ADR.

| Work package | Content | Depends on | Milestone |
| --- | --- | --- | --- |
| `Z8.1` | manifest schema and validation, closed bundle format and hash, protocol frames | `Z3.1` | parallel from M1 |
| `Z8.2` | launcher: socket from the engine's user only, user namespace with a subordinate id, bubblewrap, cgroup, stub with Landlock, seccomp and attestation, lease, freeze and thaw, kill | `S2`, `Z8.1` | parallel from M2 |
| `Z8.3` | broker: host calls by capability against live grants, the latch, limits, staged key-value writes | `Z1.4`, `Z8.1` | parallel from M3 |
| `Z8.4` | outside requests: one operation description for reviewer, card and sender; network rules and the egress client; review by the decision model; escalation card; final guard check at dispatch; effect classes and idempotency keys; secret injection by the broker only | `Z8.3`, `Z6.5`, `Z10.3` | after M4 |
| `Z8.5` | the Python SDK, golden frames shared with the Rust side, the probe extension | `Z8.1` | parallel from M1 |
| `Z8.6` | host fingerprint, probe state machine, N2 disabled unless the latest probe for the current fingerprint passed | `Z8.2`, `Z8.5` | M7 |
| `Z8.7` | sources: polls on the clock, read-only, never escalating, one commit for events, key-value writes, cursor and health | `Z7.7`, `Z8.3` | M7 |
| `Z8.8` | web-only creation and update page; tests started by the owner's gesture against a fake broker | `Z3.4`, `Z8.2` | M7 |
| `Z8.9` | deployment: second system user, subordinate ids, delegated cgroup subtree, pinned CPython and bubblewrap | `Z9.9` | M7 |

The detailed plan must settle: the three pending contracts of zoom 8, section 10; what of the
launcher can be tested in CI without privileges and what only on the host.

### Zoom 9: software architecture → `09-software-architecture.md`

Specification: [09-software-architecture.md](../assistant-tech/09-software-architecture.md).
Contract rows: 39 (13 enforced by the build).

| Work package | Content | Depends on | Milestone |
| --- | --- | --- | --- |
| `Z9.1` | the assistant line merged into `develop` as a reviewed WithNav change (the harness extraction is a move of WithNav's own code) | owner decision | M0 |
| `Z9.2` | the five new crates as empty members, boundary checks in CI, `clippy.toml` of the engine, Windows stubs, the new dependencies | `Z9.1` | M0 |
| `Z9.3` | recordings of the harness's event order on the loop, permission and bus tests; pin of `HostComposition::withnav()` | `Z9.1` | M0 |
| `Z9.4` | the tool gate seam: optional field, four consultation points (dispatch, skill load, yield, resume), refusal as a tool error, fail closed | `Z9.3`, `S3` | M2 |
| `Z9.5` | the six ports as engine traits with their fakes; the engine's `test-support` feature | `Z9.2` | M1 |
| `Z9.6` | host adapters: persona services per version, session identity registered in the engine, engine tools adapted to the harness, `OwnerText`, the decision-model adapter; step services | `Z9.4`, `Z9.5` | M2, M4 |
| `Z9.7` | host switch: `wiring.rs`, the command line, deletion of the proof-of-concept modules | all of M3 | M3 |
| `Z9.8` | the provider credential source seam: a key supplied by the host reaches only the transport's authentication | `S3`, `Z6.5` | M4 |
| `Z9.9` | NixOS module: users, services, credentials, then the launcher's parts | `Z2.4` | M5, M7 |
| `Z9.10` | `ARCHITECTURE.md`, `CONTEXT.md` and crate documentation kept true at each milestone | each milestone | M1 to M7 |

The detailed plan must settle: the shape of `Z9.1` (one pull request or a short chain); the result
of `S3`; the exact list of harness tests recorded by `Z9.3`.

### Zoom 10: surfaces → `10-surfaces.md`

Specification: [10-surfaces.md](../assistant-tech/10-surfaces.md). Contract rows: 52.

| Work package | Content | Depends on | Milestone |
| --- | --- | --- | --- |
| `Z10.1` | web API frame: `/api/v1/`, route classes with the enumeration test, problem-details errors, revisions, idempotency keys, keyset pagination | `Z1.4` | M3 |
| `Z10.2` | route groups as their engine side exists: tasks, cards, runs, conversation (M3); workflows, simulations, personas, grants, secrets (M4); inputs, settings (M5); extensions (M7) | `Z10.1` | M3 to M7 |
| `Z10.3` | cards: one representation, binding digest, one answer transaction for both surfaces, message edited after the answer | `Z1.7`, `Z6.4` | M3 |
| `Z10.4` | Telegram gateway on `engine.db`: inbound routing; outbox row as effect record; formatting, splitting, pacing; doubt; dead destinations; health (M3). Topic creation with persona activation (M4). Quiet hours and digest (M5) | `Z1.4`, `Z10.3` | M3 to M5 |
| `Z10.5` | conversations: one coordinator conversation for both surfaces, owner words only from authenticated owner actions, position-only stream events, fixed notice after a cut reply, fixed reply of a paused persona | `Z9.6`, `Z7.5` | M3 |
| `Z10.6` | settings: seed from `assistant.json`, offline command line, read (M3); write with revision and audit, restart-only keys, model and price checks (M5) | `Z2.2` | M3, M5 |
| `Z10.7` | secret entry page, inline form in the conversation | `Z6.7` | M4 |
| `Z10.8` | web app screens on generated types, per milestone (section 3) | `Z7.4`, `Z10.2` | M3 to M7 |
| `Z10.9` | rejected mail: list and dismiss only | `Z7.2` | M3 |

The detailed plan must settle: which existing screens are adapted and which are new; the screens are
design work and are planned with the designer, not specified here.

### Cross-cutting: verification → `11-verification.md`

The specification makes tests, proofs and contracts part of every zoom; what no single zoom owns is
planned here.

| Work package | Content | Depends on | Milestone |
| --- | --- | --- | --- |
| `V.1` | the contract matrix and its CI script (section 6.3) | none | M0 |
| `V.2` | the engine test kit: crash points, fake ports, fake outside services (section 6.2) | `Z9.2` | M1 |
| `V.3` | the virtual machine: flake output, desktop session, Thunderbird with its extension, local mail server, fakes as services, real mode | `S4` | M0 (rig), M3 (first full use) |
| `V.4` | the scenario format, the two drivers, the evidence folder, the scenarios of section 6.5 | `V.3` | M3 to M7 |
| `V.5` | the WithNav parity gate as one command that a seam pull request runs | `Z9.3` | M0 |
| `V.6` | acceptance run, restore drill, secret scan and daily observation checks of the first deployment | `V.4` | M6 |

## 11. First actions

In order, for the session that follows this plan:

1. Ask the owner the two decisions of section 8.3 that M0 needs (merge the assistant line; deploy
   before N2).
2. Write the detailed plans in the specification's working order: 1, 2, 4, 3, 5, 6, 7, 8, 9, 10,
   then verification. Zoom 9's plan is needed first for M0 (`Z9.1` to `Z9.3`), so its M0 part is
   written before the others.
3. Start `S1` and `S2` at once: they run on the owner's host, take calendar time and gate M1 and M7.
4. Start `S3` and `S4` beside them; they need no decision.

## 12. Independent review

*(filled after the review of this plan by an independent model)*
