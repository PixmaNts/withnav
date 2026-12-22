# Technical specification 2: data and storage

Status: **in service**, except what the « As built » paragraphs correct. Written 2026-12-03 as a design;
checked against the code of release 0.11.0 on 2026-12-22. Product specification:
[assistant-engine.md](../assistant-engine.md) (section 9). Decision record:
[ADR 0018](../../adr/0018-assistant-sqlite-storage.md). Settled with the owner in the technical
grill of 2026-12-03.

## 1. Choices

| Question | Choice | Why |
| --- | --- | --- |
| Engine | **SQLite**, WAL mode (readers never block the writer) | one file, nothing else to run on the host, simple backups; one owner and a few workers never need concurrent writers |
| Files | **`engine.db`** for everything the engine coordinates (including the Telegram outbox and pairing state of today's code); persona conversation history stays in the shared harness's own store; browser pairing stays in `browser.db` | admission, checkpoints and effect outcomes must be single transactions (zoom 1), impossible across files |
| Key-value data | **Key-value tables inside `engine.db`**, not a separate key-value engine | section 2 |
| Access from Rust | **`rusqlite`** (already used): **one writer thread** that receives write jobs through a channel and acknowledges each commit, plus read-only connections | SQLite allows one writer anyway; the harness already has this pattern for its session store, to reuse; today's assistant code opens three separate write connections, which this replaces |
| JSON | stored **as text**; frequently searched fields copied to indexed columns | readable with `sqlite3`; small volumes |
| Existing data | **fresh schema**; the invoice proof of concept never ran on real data | no migration of current tables; their proven logic (atomic mail c‍ursor, Telegram outbox states) is kept |
| Migrations | numbered SQL files embedded in the binary, applied at startup before any worker, backup or source starts | section 6 |
| Instrumentation | every transaction is timed (tracing spans), plus the writer's queue delay, WAL size and oldest reader age | measure before scaling (owner, 2026-12-03) |

**As built.** These choices are in service, except where data lives: remembered facts and permission
rules are in `data/withnav.db`, conversations in one database per persona, secrets in the vault file,
persona definitions and most settings in files. The Telegram channel keeps its state in
`data/telegram-state.json`.

### 1.1 Connection settings, asserted on every connection at startup

| Setting | Value | Why |
| --- | --- | --- |
| `journal_mode` | `WAL` | readers do not block the writer |
| `synchronous` | `FULL` | a commit is on disk before it is acknowledged; otherwise a power cut can lose "effect dispatching" after the effect left, and the engine would send again. Costs a few milliseconds per commit, negligible here (owner, 2026-12-03) |
| `foreign_keys` | `ON` | relations in section 3 are enforced |
| `auto_vacuum` | `INCREMENTAL`, set when the file is created | otherwise the purge's vacuum frees nothing |
| `journal_size_limit` | e.g. 64 MB | bounds the WAL file after checkpoints |
| `busy_timeout` | readers only | the single writer never waits on another writer |

## 2. Why no separate key-value engine

**As built.** `engine.db` has a `kv_entry` table, used by the engine itself (the owner's time zone, schedule
cursors, caps reached). Personas have no key-value space, and their memory is in `data/withnav.db`.

The owner asked whether loosely structured data (persona memory, private key-value spaces,
workflow definitions, settings) should live in a key-value database. It lives in **key-value
tables** inside `engine.db`:

- **Same speed at this size.** A lookup by primary key in SQLite is one B-tree search, as in a
  dedicated key-value engine; the difference is invisible below millions of entries.
- **Atomicity.** Several of these writes must commit together with engine state: a memory update
  during a run, the activation of a definition and the consumption of its card, a secret rotation
  and the grant that uses it. Two databases cannot share a transaction.
- **One backup, one migration path, one inspection tool.**

Definitions and secrets are not schemaless: definitions need versions and a content hash (cards
bind to the exact change), secrets need encryption, scope and lifetime.

## 3. Data model

**As built.** The schema is the list of migrations in `crates/assistant-engine/src/store/migrations/`
(version 32 in release 0.11.0). Compared with the design below:

| Table of the design | Today |
| --- | --- |
| `change`, `grant` | named `definition_change`, `grant_right` |
| `schedule` | none: a cron occurrence is computed from the definition and the last admission; `run_schedule` holds the waits of `schedule` steps |
| `rejected_event`, `mail_checkpoint` | none. The tables `mail_intake`, `mail_intake_message`, `mail_screening` and `mail_extraction` stay from the removed mail reader; nothing writes them |
| `request_key` | none |
| `extension_invocation`, `extension_verification` | none: N2 is not built |
| `usage` | none; `dispatcher_usage` counts automatic starts per persona and hour |
| `secret` | none: secrets are in the vault file ([ADR 0033](../../adr/0033-encrypted-secrets-vault.md)) |
| Telegram tables | none: the channel's state is a file |

Tables added since: `seen_key`; `waiting_task_key`, `task_dependency`, `task_auto_start`,
`task_result_request`, `task_external_text`; `delegation_attempt`; `timer`, `timer_notice`, `mission`;
`workflow_call`, `nested_call`, `agent_call`; `workflow_pause_control`; `run_erasure`, `run_end_seen`,
`retention_clock`, `retention_pass`; `settings_revision`, `settings_audit`, `admin_discovery`;
`card_withdrawal`. `persona` holds only the state enabled or paused: its definition is a file.

The design of 2026-12-03 follows.

```mermaid
erDiagram
    SOURCE ||--o{ EVENT : emits
    EVENT |o--o{ RUN : "starts (none for calls)"
    WORKFLOW |o--o{ DEFINITION_VERSION : "owns workflow versions only"
    DEFINITION_VERSION |o--o{ RUN : "pinned by (none while held)"
    WORKFLOW ||--o{ SUBSCRIPTION : "receives kinds"
    DEFINITION_VERSION ||--o{ SUBSCRIPTION : "defines exact event kind version"
    RUN ||--o{ NODE_RESULT : checkpoints
    RUN |o--o{ EFFECT : "records (or a task session)"
    RUN |o--o{ RUN : "child of"
    RUN ||--o{ OUTPUT : writes
    TASK |o--o{ RUN : "owns (many runs)"
    TASK |o--o{ TASK : "sub-task"
    PERSONA |o--o{ TASK : "assigned (else owner)"
    TASK |o--o{ EFFECT : "records (task session)"
    CHANGE ||--o| CARD : "approved by"
    RUN |o--o{ CARD : "asks (none for structural)"
    EFFECT |o--o| TASK : "incident"
    PERSONA ||--o{ USAGE : "per day"
```

Grants, secrets and key-value entries have **typed owners** (a persona, a workflow, an input or a
connector) stored as (owner kind, owner id) pairs, so the diagram does not draw them.

| Table | Holds | Key columns and constraints | JSON document |
| --- | --- | --- | --- |
| `source` | inputs: mail account, webhook, clock, extension; **read c‍ursor** (monotonic, advanced in the admission transaction); one-row current health (checked / couldn't check, last success, last error) | id, kind | configuration (no secret values) |
| `event` | admitted events | **unique (source, event_id)**; kind, kind version, trust, occurred, received, **admission sequence**, **content hash** (never purged) | payload (for mail: extracted fields only), evidence reference |
| `event_conflict` | same id, different content | source, event_id | both hashes, purgeable contents |
| `rejected_event` | rejected or definitively unreadable mail; review/dismiss only | source, mail key, disposition, review state | sanitized reason, reference and limited header preview; no raw mail |
| `mail_checkpoint` | successful account reconciliation and cursor | source, account | scan window and counts; committed with dispositions and events/runs |
| `change_log` | committed surface changes | stream identity, sequence, entity type and ID, revision | change projection; retention and resync per zoom 10 |
| `request_key` | creating web mutation deduplication (24 hours) | caller, key, fingerprint, expiry | original response |
| `extension_invocation` | N2 execution record | extension version, caller, claim, latch, outcome | masked operation descriptions and egress log |
| `extension_verification` | bundle tests and isolation probe results | bundle and closure hashes for tests; host fingerprint for probes | results; not proof for a different fingerprint |
| `workflow` | identity, linked persona, mode, state (enabled / disabled / invalid), **active version**, failure streak | id | — |
| `definition_version` | every saved definition of a workflow, persona, input, event kind or extension | (target kind, target, version) unique, **content hash** | the definition (including payload schema for event kinds) |
| `change` | a proposed structural change awaiting its card | target kind and id, **base version**, proposed content hash | proposed definition |
| `subscription` | which workflow receives which [event kind version](07-inputs-and-apis.md#2-event-kinds) | unique (kind, kind version, workflow); references the exact approved kind definition | condition (N0) |
| `run` | one per (event, workflow) or per call | **unique (event, workflow)** for event runs; **unique (caller, request_id)** for calls, with an arguments hash; state, workflow, pinned version (null while held), admission sequence, **claim owner, claim generation, claim expiry**, next node and iteration, wait reason (card or child), cancel requested, call depth, parent run, owning task, **remaining execution allowance**, terminal state, failure cause, finished sequence | — |
| `node_result` | one per finished node and loop iteration | unique (run, node, iteration) | result, masked input, model, tokens, cost |
| `effect` | effect records | **unique effect key**; owner: (run, node, iteration, attempt) or (task, session, call); effect class, state, verification data (Message-ID, sending account), **incident task id** (unique) | arguments, outcome |
| `output` | workflow outputs; latest = current fact, history = journal | run, workflow, output name, **triggering time** (event occurred, or call time for called runs), admission sequence as tiebreak, schema version, expiry from the workflow's retention | value |
| `task` | kanban tasks (zoom 4) | state, type, assignee (persona or owner), creator, parent, **lock owner, lock generation, lock expiry**, reserved session id, start marker and charged usage bucket for this generation, due date, expiry, waiting keys (indexed) | data, result, evidence |
| `card` | authorization requests | **request id unique**; change or (run, node, iteration) — **at most one pending card per (run, node, iteration)**; state, sent at, **expires at**, answered at, answering surface, **applied at**, urgent, Telegram message id | context, options with per-option tokens, answer |
| `persona` | persona identity and enabled / paused state | id, active definition version | — |
| `usage` | model cost and delivered tasks per persona, per day and per hour | unique (persona, day, hour) | — |
| `grant` | rights | typed holder, typed target, right, expires at (date or end of a task), revoked at | conditions |
| `secret` | encrypted values | unique (name, owner kind, owner id); key id, expires at (date or end of a task) | — (value is an authenticated-encryption blob) |
| `kv_entry` | private key-value spaces and memory | unique (owner kind, owner id, key), size | value |
| `schedule` | clock entries and reminders | next due, catch-up policy | payload of the event to emit |
| `setting` | deployer settings | key | value |
| Telegram tables | today's outbox (queued / sending / sent / ambiguous / failed, unique keys), card tokens, chat state, inbox; Ask dispatch | as today | as today |

Persona folders are real directories on disk, one per persona, outside the database.
The engine owns the store. Persona history is separate per persona; step history is purged
with run contents. Extension bundles live in a content-addressed directory, not in history.
Extension KV uses the extension and caller as its partition unless the definition declares a
shared partition. Cards retain binding digest and web-only flag; settings retain revision and
audit; Telegram topic bindings retain doubt state (zoom 10).

Keep the admission ID and canonical digest as long as the source key is deduplicated, even
after payload purge. Append surface changes in the state mutation transaction; the proposed
replay window is 24 hours, after which clients take a new snapshot. This is separate from
event retention and the 24-hour creating-mutation key lifetime.

Indexes beyond the uniques: eligible runs by (state, admission sequence); claims and task locks by
expiry; outputs by (workflow, output name, triggering time, admission sequence); waiting tasks by
their waiting keys; cards and grants by expiry.

## 4. Writer, contention and WAL

**As built.** One writer thread, a bounded queue and measured delays are in service. The WAL is
truncated after a purge; otherwise SQLite's own automatic checkpoints apply.

- **One writer thread** owns the only write connection. Every write is a job: a closure that runs
  in one transaction; the caller waits for the acknowledgement. The queue is bounded; its delay is
  measured separately from transaction time.
- **Claim and lock renewals must never wait behind a long job.** Long jobs (purge, migration of a
  definition) are split into short batches, and claim and lock lifetimes (minutes) are far longer
  than any transaction (milliseconds).
- **WAL growth.** A checkpoint (copying committed WAL pages back into the database) cannot pass the
  oldest open reader. Read transactions are kept short (history pages read in pages, never hold a
  transaction open), a periodic checkpoint truncates the WAL, and WAL size and oldest reader age are
  measured.

## 5. Retention and maintenance

**As built.** [ADR 0035](../../adr/0035-run-retention.md) is the reference. One duration applies to every
workflow, 30 days by default, set on the page. Outputs and cards have no age limit. Freed pages are
reused; the file is not shrunk.

- A daily job purges, in small batches, the **contents** of finished runs and events older than 30
  days (shorter for workflows marked sensitive): event payloads, node inputs and outputs, effect
  arguments, conflict copies. It keeps states, evidence references and **content hashes** (so a
  redelivery on day 31 is still recognized as the same event or as a conflict).
- Age counts from the **end** of a run, not its start. It never touches held runs, non-terminal
  runs or effects attached to an open incident.
- A **held run whose event contents were purged** (its workflow stayed disabled past the retention
  period) becomes **unexecutable** and the owner is told once; contents are not kept longer
  silently (owner, 2026-12-03).
- Outputs follow the retention declared by their workflow (product spec 7.2); kanban tasks,
  definitions, grants and cards are not purged by age.
- `secure_delete` is on, so purged contents do not linger in free pages; then incremental vacuum.

## 6. Migrations, backups and restore

**As built.** Migrations are in service as described. The nightly backup copies the **whole home**, into a
folder beside it on the same disk, 7 kept by default; nothing is sent to `cloud_data`. The first start
after a restore stops the unfinished runs, skips what came due and tells the owner once
([ADR 0040](../../adr/0040-automatic-backups.md)).

- **Migrations** run at startup before any worker, source or backup starts. Before migrating, the
  engine writes a consistent copy with `VACUUM INTO` (which includes what is still in the WAL; a
  plain file copy would not). A failed migration stops startup with a clear message instead of
  retrying in a loop; the copy is kept for a manual restore. A database newer than the binary
  refuses to start.
- **Nightly backup**: a consistent copy of `engine.db` with `VACUUM INTO` (or SQLite's online backup
  API, which needs `rusqlite`'s `backup` feature) while the engine runs, into an application folder
  under the host's `cloud_data` space, which the host already backs up automatically (owner,
  2026-12-03). It also covers the persona conversation stores and persona folders. **7 nights** are
  kept; sensitive contents purged from the database therefore survive up to 7 days in backups. The
  vault key and harness credential files are **never** in that folder.
- **Restore**: after the engine starts on a restored database, **every non-terminal run becomes
  `stopped`** and one summary incident tells the owner; nothing resumes on its own (a mail sent
  after the backup was taken would otherwise be sent again).

## 7. Disk space

**As built.** The floor stops the **admission** of events and calls. It is not checked again before each
tool call, and no Telegram message is sent for it.

Below a free-space floor (the larger of 500 MB and three times the database size), the engine stops
admitting events and dispatching effects; sources show "couldn't check" and the owner gets one
Telegram alert. Commit 1 (zoom 1) is refused below the floor, so an effect never leaves when its
outcome could not be recorded.

## 8. Secrets

**As built.** Secrets are not in the database: [ADR 0033](../../adr/0033-encrypted-secrets-vault.md).

Values are encrypted with **authenticated encryption**, using the secret's name and owner as
associated data (a blob copied to another owner's row fails to decrypt) and a key id (key rotation).
The key lives outside the database (product spec 7.5). Engine personas never use the harness's
plain-text workspace credential file.

## 9. Checks

This is what the design wanted proven, not a list of existing tests.

| Contract | Proof |
| --- | --- |
| Connection settings hold on every connection | startup assertion test |
| Admission, checkpoints and effect commits are single transactions in one file | zoom 1 crash tests against the real schema |
| A duplicate (event, workflow) run cannot exist; the same request id from two callers gives two runs | constraint tests |
| A superseded worker cannot write | claim generation test |
| Claims never expire during purge and backup under load | 4 workers renewing while purge and backup run |
| WAL stays bounded with a reader held open for 10 minutes | long reader test, WAL size measured |
| A day-31 redelivery is classified with the kept hash | purge, then redeliver same and changed content |
| Purge skips held and non-terminal runs and open incidents | purge run with such rows |
| A held run past retention becomes unexecutable and is reported once | disable a workflow past retention |
| A migration copy includes WAL contents; a failed migration does not loop; a newer database is refused | migration tests |
| A restored backup resends nothing | restore a backup taken before a send |
| Disk below the floor stops admission and dispatch | fake free-space probe |
| A secret blob moved to another owner fails to decrypt; a known secret value appears nowhere else (effects, node results, outbox, WAL, traces, backups) | encryption and search tests |
| Every transaction and the writer queue are measured | spans and counters present in a test trace |
