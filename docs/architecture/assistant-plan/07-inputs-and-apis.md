# Plan 07: inputs and APIs

> **Historical plan, 2026-12-08; not kept up to date.** The branches, files and test names it gives were
> planned, and many do not exist. Where to look now: [zoom 7](../assistant-tech/07-inputs-and-apis.md), [ADR 0032](../../adr/0032-http-input-sources.md) and the [HTTP API](../../../crates/assistant/API.md).

## Scope and open decisions

Implements technical specification 07 §§1–7 and its cross-chapter §8, product specification §3 and ADRs
0017/0018. Mail event fields and extraction are unspecified; a spec amendment decides generic `mail.received@1`
and extractor before M3. Until then no invoice-shaped payload is silently promoted to a generic contract. `S5`
mail sending is pending: keep send non-idempotent; a found copy can prove sent, but a missing copy cannot
justify retry without verified negative evidence. Change-log retention is an M3 decision for zoom 2; schedule,
quiet-hour and card deadline behavior follows product §3.5 and §10.1.

## Interfaces and ownership

`SenderEnvelope` rejects unknown/duplicate fields; canonical sender-only RFC 8785 digest preserves omitted
versus null and exact timestamp spelling. `Admission` returns admitted/duplicate/conflict/invalid; source-auth
recheck, dedup, event and runs share the caller-owned writer transaction. Mail batches own dispositions,
reconciliation, cursor and health atomically; filtering/extraction happen before that transaction.
`Snapshot(watermark)` plus stream `(stream_id, sequence)` separates admission IDs from SSE IDs. Explicit Rust
web DTOs own generated TypeScript/OpenAPI. `TimeRules` is pure, clock injection external. Integrator assigns
migrations, root registration, wire artifact generation and transaction ownership.

## Ordered PRs

Authored additions plus deletions including tests, excluding generated output; split if measured over ~400.
Listed §10 dependencies are merge prerequisites; named integration checkpoints are not new scheduling edges.

| PR / milestone / estimate / branch | Scope, interfaces, prerequisites and done evidence |
| --- | --- |
| `Z7.1` M1 ~320 `feat/assistant-event-envelope` | `crates/assistant-api/src/input/`; depends `Z9.3`. Envelope parser, digest and typed per-event results; `envelope_digest_sender_fields` and duplicate-key tests pass. |
| `Z7.7` M2 ~350 `feat/assistant-time-rules` | `crates/assistant-core/src/time/`; depends `Z9.3`. Pure timezone/DST, quiet hours, card deadlines, catch-up; `time_rules_dst_quiet_deadline` passes with fixed clock. |
| `Z7.2a` M3 ~360 `feat/assistant-mail-discovery` | `crates/assistant/src/mail/discovery/`; depends `Z1.2`. Descriptor reread per poll, ownership, permissions, literal loopback endpoint and no redirect/proxy; `mail_discovery_fails_closed` passes with recording fake. |
| `Z7.2b` M3 ~390 `feat/assistant-mail-reconcile` | host `mail/poll/`, engine store mail batch after `Z7.2a`; reconcile known/clean/rejected/unreadable, atomic dispositions/health/cursor/runs. `mail_terminal_reconciliation`, `mail_doubt_no_advance`, `thunderbird_restart_new_descriptor` pass; processing checkpoint for clean field extraction is `Z7.3`. |
| `Z7.2c` M3 140–260 `test/assistant-mail-batch-restart` | Host `tests/mail_batch_crash.rs`; after `Z7.2b` and `V.2b`. `mail_batch_crash_atomic` proves cursor, health, terminal dispositions, event/run rows through before/after-commit process kills using typed fixture dispositions. Reuse the same proof with real filter integration for M3. |
| `Z7.3` M3 ~360 `feat/assistant-mail-filter` | host `mail/filter/`; depends `Z7.2`, `Z9.6`. Decision filter, sanitized rejection, approved local extraction, no raw persistence; `mail_filter_no_raw_artifacts` passes. Block final payload/extractor on spec amendment. |
| `Z7.4` M3 ~360 `feat/assistant-wire-dtos` | `crates/assistant-api/src/web/` plus generator tests; depends `Z10.1`. Explicit DTOs and generated TS/OpenAPI; `generated_assistant_wire_matches_source` checks generated TypeScript/OpenAPI drift and serialized Rust shapes. Integrator alone registers generation and writes generated artifacts. |
| `Z7.5` M3 ~380 `feat/assistant-change-stream` | engine `store/change_log/`, host `web/stream/`; depends `Z10.1`. Same-transaction log, watermark, replay/resync; `sse_committed_replay_or_resync` passes; retention needs zoom 2 decision. |
| `Z7.8` M7 ~360 `feat/assistant-schedule-clock` | engine `scheduler/`; depends `Z7.7`, `Z1.2`. Clock source and durable catch-up; `clock_missed_and_dst` passes with controlled time. |
| `Z7.6a` M7 ~390 `feat/assistant-source-auth` | host `web/input/auth/`, engine `input/credentials/`; depends `Z6.5`, `Z3.8`. Source-bound bearer/HMAC, raw bytes, constant-time MAC and writer recheck; `input_hmac_exact_bytes_and_skew`, `input_revocation_and_retry_race` pass; required proofs: `input_hmac_replay_window`, `input_revoked_credential_refused`. |
| `Z7.6b` M7 ~380 `feat/assistant-input-endpoint` | host `web/input/` after `Z7.6a`; acknowledgement mapping, webhook adapter frame, coordinator setup; `input_ack_status_table`, `input_commit_before_ack_retry`, `source_kind_allowlist`, `input_api_rejects_browser_and_service_bearer` pass. |

## Fakes and fixtures

Use `V.2` controlled clock and commit kill points, fake Thunderbird with restartable port/token, count/list
disagreement, unreadable/known items, transient errors and recording fake decision model. Source-auth fixtures
contain synthetic credentials, real raw HTTP byte bodies and duplicate headers; fake source races against writer
barriers. Stream fixtures control retention/watermarks. VM (`V.3`, `V.4`) confirms real Thunderbird restart and
script-read page/state evidence, not lossless coverage.

## Contract coverage

Source: [zoom 7 §7](../assistant-tech/07-inputs-and-apis.md#7-checks). Tests are planned. The primary proof
closes the row; follow-up regression or staged prerequisites are notes.

| Row | Contract | Primary proof | Layer | Milestone | PR owner | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| 07-01 | An answer is sent only after the commit; a retry creates nothing | `input_commit_before_ack_retry` | API | M7 | `Z7.6b` | — |
| 07-02 | Each row of the acknowledgement table returns its code | `input_ack_status_table` | API | M7 | `Z7.6b` | — |
| 07-03 | A source cannot emit a kind it did not declare | `source_kind_allowlist` | API | M7 | `Z7.6b` | — |
| 07-04 | A replayed signed webhook outside the window is refused | `input_hmac_replay_window` | API | M7 | `Z7.6a` | — |
| 07-05 | A revoked credential is refused at once | `input_revoked_credential_refused` | API | M7 | `Z7.6a` | — |
| 07-06 | The mail connector survives a Thunderbird restart (new port and token) | `thunderbird_restart_new_descriptor` | engine integration | M3 | `Z7.2b` | — |
| 07-07 | Discovery fails closed | `mail_discovery_fails_closed` | engine integration | M3 | `Z7.2a` | — |
| 07-08 | Reconciliation counts all terminal outcomes without refetching known keys | `mail_terminal_reconciliation` | engine integration | M3 | `Z7.2b` | — |
| 07-09 | Mail checkpoint and dispositions are atomic | `mail_batch_crash_atomic` | process kill | M3 | `Z7.2c` | — |
| 07-10 | Doubt reports "couldn't check" without advancing | `mail_doubt_no_advance` | engine integration | M3 | `Z7.2b` | — |
| 07-11 | Authenticated retries precede schema changes and respect revocation | `input_revocation_and_retry_race` | API | M7 | `Z7.6a` | — |
| 07-12 | HMAC covers exact bytes and rejects future skew | `input_hmac_exact_bytes_and_skew` | API | M7 | `Z7.6a` | — |
| 07-13 | SSE replays only committed changes or requests resync | `sse_committed_replay_or_resync` | API | M3 | `Z7.5` | — |
| 07-14 | Generated TypeScript matches Rust wire DTOs | `generated_assistant_wire_matches_source` | build | M3 | `Z7.4` | — |

## Reuse and retirement

Adapt `mail/thunderbird.rs` discovery, overlap and fixtures; carry existing restart/discovery tests into
07-06/07 and add actual transaction fault-injection 07-09, absent from POC. Keep `mailbox.rs` and `seed.rs`
fixtures. `workflow/extraction.rs` remains open pending the generic spec, not automatically carried. Replace
untyped `/v1/` route bodies and event polling in `api.rs`, `channels.rs` route by route with typed API/SSE;
preserve pairing in `browser.db`. Fixed-invoice runtime stops at M3, and `Z9.8` deletes it M4 after §7.4 parity.
S5 adds no verifiable resend test unless evidence establishes the required negative.

## Handoffs and parallel work

`Z1.2` consumes `Z7.1`; `Z1.8` consumes `Z7.7`; `Z10.1` supplies API frame, `Z10.2` health routes, `Z10.8`
generated-type screens. `Z9.6` supplies model adapter; `Z9.7` switches host only after filter and stream. `Z3.8`
plus `Z6.5` allow M7 source setup; `Z8.7` consumes schedule and per-event outcomes. `Z2.2` reserves storage with
integrator; `V.2` fake and crash kit is an integration checkpoint for tests, not a §10 package dependency. Lanes
own disjoint folders; integrator performs roots and generated-file updates.
