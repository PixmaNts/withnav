# Technical specification 2: data and storage

Status: **in service**. Product specification: [bosco-engine.md](../bosco-engine.md) (section 9).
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
| Permission rules, skill validations | `data/withnav.db` |
| Paired browsers | `data/browser.db` |
| Named secrets | `config/secrets.vault` ([ADR 0033](../../adr/0033-encrypted-secrets-vault.md)) |
| Personas, Telegram, MCP servers, most settings | files in `config/` |
| State of the Telegram channel and of the backups | files in `data/` |

Admission, checkpoints and the outcome of a call are single transactions. That is why everything they touch
is in one file.

## 3. Tables

The schema is `crates/bosco-engine/src/store/schema.sql`. JSON is stored as
text, readable with `sqlite3`; the fields that are searched are columns.

| Subject | Tables |
| --- | --- |
| Definitions | `definition_version`, `subscription`, `workflow` |
| Rights | `grant_right`, `persona` (enabled or paused only: a persona's definition is a file) |
| Events | `source`, `event` |
| Runs | `run`, `node_result`, `output`, `run_schedule`, `seen_key` |
| Tool calls | `effect`, `agent_call` |
| Calls of workflows | `workflow_call`, `workflow_call_output_contract`, `nested_call` |
| Questions | `run_question`, `run_question_withdrawal` |
| Proposals | `proposal` |
| Kanban | `task`, `waiting_task_key`, `task_dependency`, `task_auto_start`, `task_result_request`, `task_external_text`, `task_agent`, `delegation_attempt`, `delegation_attempt_call`, `dispatcher_usage` |
| Reminders and scheduled tasks | `reminder`, `reminder_firing`, `scheduled_task`, `scheduled_task_display` |
| Apps | `app`, `app_file`, `app_trigger`, `app_question`, `app_action`, `app_waiver`, `app_message`, `app_silenced` |
| Kept displays | `kept_display` |
| Settings | `setting`, `kv_entry` (the engine's own small values) |
| Retention | `run_erasure`, `run_end_seen`, `retention_pass` |
| Journal of changes | `change_log` |

A cron schedule has no row: its next occurrence is computed from the definition and the last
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

## 6. Versions, backups and restore

- **No migrations before 1.0.0.** An empty database gets the schema; one of the same number opens; any
  other is refused before a byte is written.
- **Read for 0.16.1 data.** The schema number has not changed since 0.16.1, so its homes still open.
  What was removed since is still read: the two starts (an HTTP source, a task finished by the owner),
  so that runs admitted by 0.16.1 can finish, and the names that a persona file, a stored definition or
  a waiting proposal may still hold. Remove all of that reading at the next schema change.
- **Backups** copy the whole home, and the first start after a restore stops what was unfinished, so
  nothing is sent twice ([ADR 0040](../../adr/0040-automatic-backups.md)).

## 7. Disk space

A full disk surfaces as the SQLite error of the write that met it, and nothing is half written.

