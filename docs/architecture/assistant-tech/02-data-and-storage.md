# Technical specification 2: data and storage

Status: **Proposed**, 2026-12-03. Product specification: [assistant-engine.md](../assistant-engine.md)
(section 9). Decision record: [ADR 0018](../../adr/0018-assistant-sqlite-storage.md). Settled with
the owner in the technical grill of 2026-12-03.

## 1. Choices

| Question | Choice | Why |
| --- | --- | --- |
| Engine | **SQLite**, WAL mode (readers never block the writer) | one file, nothing else to run on the host, simple backups; one owner and a few workers never need concurrent writers |
| Files | **`engine.db`** for everything the engine coordinates; persona conversation history stays in the shared harness's own store; browser pairing stays in `browser.db` | admission and checkpoints must be single transactions (zoom 1), which is impossible across files |
| Key-value data | **Key-value tables inside `engine.db`**, not a separate key-value engine | see section 2 |
| Access from Rust | **`rusqlite`** (synchronous, already used): one writer connection that serializes writes, several reader connections | SQLite allows one writer anyway; an async layer would add threads behind the scenes for no gain |
| JSON | stored **as text**; fields that are searched often are copied into indexed columns | readable with the `sqlite3` tool when debugging; volumes are small (thousands of rows per month) |
| Existing data | **fresh schema**; the invoice proof of concept never ran on real data | no migration of the current tables |
| Migrations | numbered SQL files embedded in the binary, applied at startup in one transaction, forward only, database copied before each migration | a failed migration leaves the previous file intact |
| Instrumentation | every transaction is timed (tracing spans), with counters per store | measure before scaling or changing engine (owner, 2026-12-03) |

## 2. Why no separate key-value engine

The owner asked whether loosely structured data (persona memory, private key-value spaces,
workflow definitions, settings) should live in a key-value database. It does live in **key-value
tables**, inside `engine.db`:

- **Same speed at this size.** A lookup by primary key in SQLite is a single B-tree search, as in a
  dedicated key-value engine; the difference is invisible below millions of entries.
- **Atomicity.** Several of these writes must commit together with engine state: a persona memory
  update during a run, the activation of a definition and the consumption of its card, a secret
  rotation and the grant that uses it. Two databases cannot share a transaction.
- **One backup, one migration path, one tool to inspect.**

Not everything "loose" is schemaless, though: **definitions** need versions and a content hash
(cards are bound to the exact change, product spec 6.3), and **secrets** need encryption, scope and
lifetime. They are stored as JSON documents with a few structured columns around them.

## 3. Data model

```mermaid
erDiagram
    SOURCE ||--o{ EVENT : emits
    SOURCE ||--o{ SOURCE_CHECK : "health"
    EVENT ||--o{ RUN : starts
    WORKFLOW ||--o{ WORKFLOW_VERSION : has
    WORKFLOW_VERSION ||--o{ RUN : "pinned by"
    WORKFLOW ||--o{ SUBSCRIPTION : "subscribes to kinds"
    RUN ||--o{ NODE_RESULT : checkpoints
    RUN ||--o{ EFFECT : records
    RUN |o--o{ RUN : "child of"
    RUN ||--o{ OUTPUT : writes
    RUN |o--o| TASK : "attached to"
    TASK ||--o{ TASK : "sub-task"
    PERSONA ||--o{ TASK : "assigned"
    PERSONA ||--o{ KV_ENTRY : "private space"
    WORKFLOW ||--o{ KV_ENTRY : "private space"
    CARD }o--|| RUN : "asked by"
    GRANT }o--|| PERSONA : "held by"
    GRANT }o--|| WORKFLOW : "on"
    SECRET }o--o| PERSONA : "scoped to"
    SECRET }o--o| WORKFLOW : "scoped to"
    SCHEDULE ||--o{ EVENT : "emits (clock)"
```

| Table | Holds | Key columns (indexed) | JSON document |
| --- | --- | --- | --- |
| `source` | inputs: mail account, webhook, clock, extension | id, kind | configuration (no secret values) |
| `source_check` | health per check: checked / couldn't check | source, at | error detail |
| `event` | admitted events | (source, event_id) unique, kind, admission sequence, received | payload (extracted fields only for mail), evidence reference |
| `event_conflict` | same id, different content | source, event_id | both versions |
| `workflow` | identity, linked persona, mode, enabled / disabled / invalid, failure counter | id | — |
| `workflow_version` | one row per saved definition | workflow, version, content hash | the definition graph |
| `subscription` | which workflow receives which event kind | (kind, workflow) | condition (N0) |
| `run` | state, claim owner and expiry, admission sequence, remaining allowance, parent run, request id, attached task | state, workflow, sequence, request id unique | — |
| `node_result` | one row per finished node (per loop iteration) | (run, node, iteration) unique | result, masked input, model / tokens / cost |
| `effect` | effect records | effect key unique (run, node, iteration, attempt), state | arguments, outcome, Message-ID |
| `output` | workflow outputs: latest = current fact, history = journal | workflow, triggering event time, schema version | value |
| `task` | kanban tasks | state, assignee, creator, type, parent, lock owner and expiry, expiry date (suggestions) | data, result, evidence |
| `card` | authorization requests | request id unique, state, expires at, change hash | context, options, answer |
| `persona` | role, enabled / paused, daily budget and usage | id | settings (tools, skills) |
| `grant` | rights: input → workflow, persona → workflow (execute, read outputs), persona → tool | holder, target, right, expires at, revoked at | conditions |
| `secret` | encrypted values | name + scope unique, expires at | — (value is an encrypted blob) |
| `kv_entry` | private key-value spaces and memory | (owner, key) unique, size | value |
| `schedule` | clock entries and reminders | next due, catch-up policy | payload of the event to emit |
| `setting` | deployer settings | key | value |

Persona folders are real directories on disk, one per persona, outside the database.

## 4. Retention and maintenance

- A daily maintenance job removes event payloads, node inputs and outputs and effect arguments
  older than 30 days (shorter for workflows marked sensitive), keeping the evidence references and
  the state rows. Then it runs SQLite's incremental vacuum to give the space back.
- Kanban tasks, outputs, definitions, grants and cards are not purged by age.

## 5. Backups

- Every night, SQLite's online backup API writes a consistent copy of `engine.db` while the engine
  runs, into a backup folder whose location is a deployment setting (on the target host: the
  folder covered by the host's own backups).
- The vault key is **never** stored in that folder (product spec 7.5); a backup without it reveals
  no secret.
- The copy taken before each migration is kept until the next successful start.

## 6. Checks

| Contract | Proof |
| --- | --- |
| Admission, checkpoints and effect commits are single transactions in one file | crash injection tests of zoom 1 against the real schema |
| Readers never block the writer | concurrent read load during a run in WAL mode |
| A failed migration leaves the database usable | migration that fails half-way; restart on the copy |
| Purge keeps evidence references and states, drops contents | rows older than 30 days before and after the job |
| A backup taken during a run opens and is consistent | backup during a write load, integrity check |
| A backup without the vault key exposes no secret value | search the backup for a known secret |
| Every transaction is measured | spans and counters present in a test trace |
