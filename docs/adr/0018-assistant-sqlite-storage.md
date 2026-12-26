# The assistant engine stores everything it coordinates in one SQLite database

Date: 2026-12-03

Status: Accepted; in service. Specification:
[02-data-and-storage.md](../architecture/assistant-tech/02-data-and-storage.md).

## Context

The engine ([ADR 0017](0017-assistant-generic-engine.md)) must admit an event and create its runs
in one transaction, and save each node result together with its effect outcome (technical
specification 1). It runs for one owner on one self-hosted host, with a few workers. Volumes are
small: thousands of events and runs per month. The owner asked whether loosely structured data
(memory, key-value spaces, definitions, settings) should go to a separate key-value database.

## Decision

- **SQLite in WAL mode**, one file `engine.db` for all engine state: events, runs, node results,
  effects, outputs, kanban, cards, definitions, rights, encrypted secrets, key-value spaces,
  schedules and settings. Persona conversation history stays in the shared harness's store;
  browser pairing stays in `browser.db`.
- **Key-value data lives in key-value tables of the same file**, not in a separate engine.
- **`rusqlite`** with one writer thread (the harness session store's pattern) and read-only
  connections; `synchronous=FULL`, foreign keys on, incremental auto-vacuum.
- JSON stored as text; frequently searched fields copied to indexed columns.
- Fresh schema; embedded forward-only migrations, preceded by a consistent copy *(replaced until
  1.0.0 by one schema and no migration: `store/schema.sql`)*; nightly
  consistent backup of `engine.db` (7 nights) into the host's automatically backed-up `cloud_data` space, never
  alongside the vault key. After a restore, no unfinished run resumes on its own.
  *(Amended by [0040](0040-automatic-backups.md): the nightly backup is of the whole home, beside it.
  Its first start after a restore stops the unfinished runs and tells the owner once.)*
- A free-space floor stops admission and dispatch before the disk fills.
- Every transaction is instrumented.

## Consequences

- Admission, checkpoints, effect outcomes, card consumption and definition activation are
  ordinary single-file transactions.
- One database backup, one schema, one inspection tool (`sqlite3`). This does not cover
  externally stored N2 bundles; their coordinated backup and restore remain pending.
- One writer at a time: acceptable for one owner; measured from day one. Moving to a server
  database (several owners, scaling) would replace the storage layer behind the engine's
  repository functions, not the engine.

## Alternatives considered

- **PostgreSQL**: one more service to run, back up and upgrade on the host, built for many
  concurrent writers the product does not have.
- **A separate embedded key-value engine (redb, sled)** for loose data: same lookup speed at this
  size, but no shared transaction with engine state, a second backup and migration path.
- **`sqlx`**: asynchronous API and compile-time checked queries, but for SQLite it runs calls on
  background threads anyway, and the existing code uses `rusqlite`.
- **Binary JSON (SQLite JSONB)**: slightly faster queries, unreadable without conversion; not needed
  at these volumes.

## Notes

2026-12-22, on what `engine.db` holds today:

- secrets are in a vault file, not in the database ([0033](0033-encrypted-secrets-vault.md));
- persona definitions and most settings are files; remembered facts and permission rules are in
  `data/withnav.db`;
- the free-space floor is checked when an event or a call is admitted;
- finished runs are erased after a while, and freed pages are reused without shrinking the file
  ([0035](0035-run-retention.md)).
