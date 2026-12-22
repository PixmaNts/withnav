# Technical specification 2: data and storage

Status: **in service**. Product specification: [assistant-engine.md](../assistant-engine.md) (section 9).
The reasons for one SQLite database are in [ADR 0018](../../adr/0018-assistant-sqlite-storage.md).

## 1. Connection settings

The engine refuses to start when one of them does not hold.

| Setting | Value | Why |
| --- | --- | --- |
| `journal_mode` | `WAL` | readers do not block the writer |
| `synchronous` | `FULL` | a commit is on disk before it is acknowledged. Otherwise a power cut could lose "call dispatching" after the call left, and the engine would send it again |
| `foreign_keys` | `ON` | relations are enforced |
| `secure_delete` | `ON` | erased contents do not linger in free pages |
| `auto_vacuum` | `INCREMENTAL` | chosen when the file is created; nothing shrinks the file today |
| `journal_size_limit` | bounded | bounds the WAL file after a checkpoint |
| `busy_timeout` | readers only | the single writer never waits on another writer |

A lock file refuses a second process on the same `engine.db`.

## 2. Where data lives

| Data | Place |
| --- | --- |
| Everything the engine coordinates | `data/engine.db` |
| Conversations | `data/personas/<persona>.db`, the harness's own store |
| Remembered facts, permission rules, skill validations | `data/withnav.db` |
| Paired browsers | `data/browser.db` |
| Named secrets | `config/secrets.vault` ([ADR 0033](../../adr/0033-encrypted-secrets-vault.md)) |
| Personas, Telegram, MCP servers, most settings | files in `config/` |
| State of the Telegram channel and of the backups | files in `data/` |

Admission, checkpoints and the outcome of a call are single transactions. That is why everything they touch
is in one file.

## 3. Tables

The schema is the list of migrations in `crates/assistant-engine/src/store/migrations/`. JSON is stored as
text, readable with `sqlite3`; the fields that are searched are columns.

| Subject | Tables |
| --- | --- |
| Definitions | `definition_version`, `definition_change`, `subscription`, `workflow`, `workflow_pause_control` |
| Rights | `grant_right`, `persona` (enabled or paused only: a persona's definition is a file) |
| Events | `source`, `event`, `event_conflict` |
| Runs | `run`, `node_result`, `output`, `run_schedule`, `seen_key` |
| Tool calls | `effect`, `effect_checkpoint`, `agent_call` |
| Calls of workflows | `workflow_call`, `workflow_call_output_contract`, `nested_call` |
| Cards | `card`, `card_withdrawal` |
| Kanban | `task`, `waiting_task_key`, `task_dependency`, `task_auto_start`, `task_result_request`, `task_external_text`, `delegation_attempt`, `delegation_attempt_call`, `dispatcher_usage` |
| Reminders and missions | `timer`, `timer_notice`, `mission` |
| Settings | `setting`, `settings_revision`, `settings_audit`, `admin_discovery`, `kv_entry` (the engine's own small values) |
| Retention | `run_erasure`, `run_end_seen`, `retention_clock`, `retention_pass` |
| Journal of changes | `change_log` |

`mail_*` and `dispatcher_reservation` are empty tables that nothing uses: a registered migration is never
edited. A cron schedule has no row: its next occurrence is computed from the definition and the last
admission.

## 4. Writer

**One writer thread** owns the only write connection. Every write is a closure that runs in one transaction;
its caller waits for the acknowledgement. The queue is bounded, and its delay is measured apart from the
transaction. Long jobs, such as the purge, are split into short batches: the renewal of a claim must never
wait behind one.

Read transactions are kept short: a checkpoint cannot pass the oldest open reader, and the WAL would grow.

## 5. Retention

The detail of a finished run is erased 30 days after its end; the owner sets the duration on the page. What
is erased, what is kept and why, table by table: [ADR 0035](../../adr/0035-run-retention.md). A table that
holds a run's content must be added there. A shorter duration for one workflow is planned.

## 6. Migrations, backups and restore

- **Migrations** run at startup before any worker, forward only. The engine first writes a consistent copy
  with `VACUUM INTO`; a plain file copy would miss what is still in the WAL. A failed migration stops the
  startup and keeps the copy. A database newer than the program is refused.
- **Backups** copy the whole home, and the first start after a restore stops what was unfinished, so
  nothing is sent twice ([ADR 0040](../../adr/0040-automatic-backups.md)).

## 7. Disk space

Events and calls of workflows are refused when the disk that holds the database is nearly full: below 500 MB
free, or three times the size of the database if that is more. The engine must always be able to record what
it does. A measure that fails counts as a full disk.
