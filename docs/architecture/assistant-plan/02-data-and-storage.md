# 02 Data and storage implementation plan

> **Historical plan, 2026-12-08; not kept up to date.** The branches, files and test names it gives were
> planned, and many do not exist. Where to look now: [zoom 2](../assistant-tech/02-data-and-storage.md), [ADR 0035](../../adr/0035-run-retention.md) and [ADR 0040](../../adr/0040-automatic-backups.md).

## Scope and open decisions

Implements [storage §§1–9](../assistant-tech/02-data-and-storage.md), product §9 and proposed ADR 0018: one
`engine.db`, single writer, read-only connections, maintenance, consistent backups, and restore. Conversation
history stays in harness stores; browser pairing stays in `browser.db`. No POC data migration is needed.

The change-log replay window is **proposed 24 hours**, not settled: zooms 2 and 10 and owner must amend the spec
before M3; test replay/resync against the approved duration rather than assume 24 hours. Built-in definition
installation/upgrades require a spec decision before M2/M7; storage does not create a release-build approval
bypass. Coordinated N2 bundle backups remain pending before M9. The POC Telegram outbox, card tokens, chat
state, inbox and Ask dispatch are adaptation targets, not guaranteed schema-compatible; browser pairing remains
separate. The M4 gateway owner must reconcile each table and give the integrator a mapping before migration.

Technical spec §5 simultaneously says purge skips held runs and that held runs with purged event contents become
unexecutable. Interpret narrowly for planning only: preserve held run records; event contents may age out, then
report the held run once. Confirm that reading in a spec amendment before `Z2.3`, not by silently expanding
retention.

## Interfaces and ownership

M1 integrator fixes `Store` domain-only API: acknowledged bounded writer jobs, read snapshots, `admit_batch`,
`claim_next`, fenced `checkpoint`, guarded `begin_effect` and atomic `settle_effect`; proposed signatures are
specified in chapter 01. `store/` alone owns `rusqlite` and the writer transaction, including guard/lock/claim
checks and surface change rows; feature modules hand pure values to store operations. Backups include WAL via
SQLite consistent copy. Disk probe is a port, not a free-space guess.

The M1 interface PR reserves monotonic migration ranges, applied in number order: M1 `001–099` (base
sources/runs, effects, definitions/grants/settings, then kanban); M2 `100–199` (calls, cards, delivery); M3
`200–299` (mail, usage, stream); M4 `300–399` (lifecycle and Telegram); M5 `400–499` (vault and tokens); M6
`500–599` (evolution and temporary rights); M7 `600–699` (schedules, source credentials, audit). The integrator
alone assigns the next number in the current range and registers it at merge; an unmerged early branch never
claims a number. No out-of-order migration is backfilled. Before M8 integrator squashes disposable migrations
into one initial schema and reruns migration failure/newer DB/restore proofs on the exact release schema;
thereafter forward-only.

## Ordered PRs

Estimated authored added+deleted lines include tests, target ~400; split more if measured larger. Shared roots
and migration order are integrator-only.

| PR / milestone / unique branch | Paths, interface and done evidence | §10 package prerequisites |
| --- | --- | --- |
| `Z2.1a` M1 `feat/assistant-store-writer` (~350) | `crates/assistant-engine/src/store/`: bounded single writer, read-only connections, settings asserted, transaction and queue metrics; `connection_pragmas_hold` and `store_metrics_cover_transactions` | `Z9.3` |
| `Z2.1b` M1 `feat/assistant-store-migrations` (~350) | `store/migrations/`: pre-migration consistent copy, embedded forward migrations, fail closed/newer rejection; `migration_copy_and_fail_closed` using a minimal SQLite process fixture owned here (no engine runtime driver dependency) | same; after `Z2.1a` |
| `Z2.2a` M1 `feat/assistant-store-events` (~350) | core source/event/conflict/run/subscription schema, constraints and indexes; `event_workflow_run_constraint` | `Z2.1` |
| `Z2.2b` M1 `feat/assistant-store-effects` (~350) | node results/effects/outputs and uniqueness/foreign keys; `effect_schema_constraints_hold` without runtime entry points | same; after `Z2.2a` |
| `Z2.2c` M1 `feat/assistant-store-definitions` (~350) | definitions, grants, KV, settings; indexes and referential integrity; `schema_constraints_are_enforced` | same; after `Z2.2b` |
| `Z2.5` M1 `feat/assistant-disk-floor` (~250) | `store/disk/`: probe larger of 500 MB or 3× DB size; define `DiskFloor` decision and fake probe; `disk_floor_threshold_matrix`; admission and effect lanes consume it at their own boundaries | `Z2.1` |
| `Z2.3a` M7 `feat/assistant-store-purge` (~400) | `store/maintenance/purge.rs`: short batches, sensitive and step-history contents, kept hashes, held/open incidents; `retention_preserves_identity_and_reports_held`; required proofs: `purge_skips_live_and_incident_records`, `redelivery_after_purge_uses_digest`. | `Z2.2`, `Z9.10` |
| `Z2.3b` M7 `feat/assistant-wal-maintenance` (~300) | checkpoint/secure delete/incremental vacuum, metrics; `wal_reader_ten_minutes_is_bounded` and `renewals_survive_maintenance` | same; after `Z2.3a` |
| `Z2.4a` M7 `feat/assistant-backup` (~350) | `store/maintenance/backup.rs`: nightly consistent engine copy, persona stores and folders, 7 rotations, no vault key; `backup_contains_wal_and_persona_data` | `Z2.2` |
| `Z2.4b` M7 `feat/assistant-restore` (~300) | restored marker, stop all unfinished runs and one summary incident before workers; `restore_never_resends_effects`, `backup_secret_forms_absent_end_to_end` (after `Z2.4a` and M5 scan) | same; after `Z2.4a` |

Cross-domain checkpoints (not additional package prerequisites): `Z1.2`/`Z1.4` prove atomicity on `Z2.2`;
`Z1.3`/`Z4.4` supply renewal under load; `Z6.5` proves vault ownership and secret scan M5; `Z7.5` implements the
approved log window M3; `Z9.11` supplies host backup destination M7; `Z8.10` needs a separate bundle-backup
decision M9. The M8 squash is an integrator gate, not a new milestone.

## Fakes and fixtures

V.2 real temp `engine.db`, process-kill points, controlled clocks and fake free-space probe; long-lived reader
and WAL growth measurement; migration fixture with uncheckpointed WAL and a deliberately failing newer schema; a
receiver recording effects; backup fixtures containing persona files and sentinel vault keys. A retained digest
fixture survives payload deletion. Run load with four actively renewing workers and maintenance, not just
synthetic SQL timing.

## Contract coverage

Source: [zoom 2 §9](../assistant-tech/02-data-and-storage.md#9-checks). Tests are planned. The primary proof
closes the row; follow-up regression or staged prerequisites are notes.

| Row | Contract | Primary proof | Layer | Milestone | PR owner | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| 01 | Connection settings hold on every connection | `connection_pragmas_hold` | engine integration | M1 | `Z2.1a` | — |
| 02 | Admission, checkpoints and effect commits are single transactions in one file | `schema_atomic_commits_survive_kill` | process kill | M1 | `Z1.4c` | — |
| 03 | A duplicate (event, workflow) run cannot exist; the same request id from two callers gives two runs | `run_and_request_uniqueness` | engine integration | M2 | `Z1.7b` | (schema base `Z2.2a`) |
| 04 | A superseded worker cannot write | `claim_generation_fences_superseded_worker` | engine integration | M1 | `Z1.3a` | — |
| 05 | Claims never expire during purge and backup under load | `renewals_survive_maintenance` | engine integration | M7 | `Z2.3b` | — |
| 06 | WAL stays bounded with a reader held open for 10 minutes | `wal_reader_ten_minutes_is_bounded` | engine integration | M7 | `Z2.3b` | measure both size and oldest reader age, do not assume truncation while reader is open |
| 07 | A day-31 redelivery is classified with the kept hash | `redelivery_after_purge_uses_digest` | engine integration | M7 | `Z2.3a` | — |
| 08 | Purge skips held and non-terminal runs and open incidents | `purge_skips_live_and_incident_records` | engine integration | M7 | `Z2.3a` | — |
| 09 | A held run past retention becomes unexecutable and is reported once | `retention_preserves_identity_and_reports_held` | engine integration | M7 | `Z2.3a` | — |
| 10 | A migration copy includes WAL contents; a failed migration does not loop; a newer database is refused | `migration_copy_and_fail_closed` | process kill | M1 | `Z2.1b` | M8 integrator; M1, rerun M8 after squash |
| 11 | A restored backup resends nothing | `restore_never_resends_effects` | process kill | M7 | `Z2.4b` | M8 integrator; M7, rerun M8 |
| 12 | Disk below the floor stops admission and dispatch | `disk_floor_blocks_both_boundaries` | engine integration | M1 | `Z1.4c` | — |
| 13 | A secret blob moved to another owner fails to decrypt; a known secret value appears nowhere else (effects, node results, outbox, WAL, traces, backups) | `backup_secret_forms_absent_end_to_end` | engine integration | M7 | `Z2.4b` | authenticated owner-binding proof `secret_binding_rejects_different_owner` at M5 `Z6.5a`, host repeat `V.6a` |
| 14 | Every transaction and the writer queue are measured | `store_metrics_cover_transactions` | engine integration | M1 | `Z2.1a` | — |

## Reuse and retirement

Carry the harness session-store single-writer *pattern*, not its types or dependencies; replace POC
`store.rs`/`domain.rs` three write connections with fresh `engine.db`. Preserve atomic mail
cursor/dispositions/health via `mail_batch_crash_atomic` (`Z7.2c`) and adapt Telegram outbox state semantics in
`Z10.4`, including sending-to-ambiguous across a kill; don't copy `browser.db` pairing into the engine. POC
storage tests are covered only after their corresponding exact safety tests run. Specific remaining legacy test
names and dispositions require `Z9.8`'s full inventory; no implication that all are already carried.

## Handoffs and parallel work

`Z9.3` supplies crate boundaries; give `Z1.2`/`Z1.3`/`Z1.4`, `Z4.1`, `Z6.2` concrete atomic repository
operations and fence values. Give `Z7.5` change-log append within the mutation transaction, with final retention
decision. Give `Z9.11` backup/restore requirements and `Z8.10` explicit bundle gap. Store, pure rules,
definitions can work in disjoint folders; one milestone integrator owns roots, SQL migration numbers, manifests
and cross-domain transaction assembly. Every PR runs G1; closed milestones require executed contract evidence.
