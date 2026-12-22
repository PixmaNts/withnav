# Assistant implementation plan: surfaces

> **Historical plan, 2026-12-08; not kept up to date.** The branches, files and test names it gives were
> planned, and many do not exist. Where to look now: the [HTTP API](../../../crates/assistant/API.md), the [README](../../../crates/assistant/README.md) and [zoom 10](../assistant-tech/10-surfaces.md).

## Scope and open decisions

Implements [surfaces specification](../assistant-tech/10-surfaces.md) §§2–7 and its 52 checks; product surface
§10 and stories 6–10, 12–15; ADRs 0017 and 0018. The API is the specified `/api/v1/` contract, not a redesigned
contract for the screens. Existing `/v1/` is replaced at the host switch. Until M4 the M3 demonstration is
read-only, on a `test-support` build; do not surface mutation controls as functional in M3. Definitions are
installed only by the test loader. There are no valuable keys before M5. M4 provides creation and approval, not
workflow editing; editing returns in M6. N2 remains disabled at M8, and its creation experience is owned by
`Z8.8` in M9.

Decisions before the dependent work, never made implicitly by this plan:

| Decision / discrepancy | Decider and checkpoint |
| --- | --- |
| `web_fetch`, owner revoke button without card, and deployment without N2 first | Specification/owner: revoke before M6, deployment before M7 closes, fetch before it is offered; omit revoke control/route until decided, not a grant of authority. |
| Change-log retention, proposed 24 h; built-in coordinator and digest installation; mail-event shape/extraction | Zoom 2 / specification amendment, before M3; zoom 3 / amendment before M2 coordinator and M7 digest; zoom 7 / amendment before M3 mail. |
| Harness long-wait/watchdog and lock accounting; cut-turn guarantee | S3 plus zooms 4/9 before M2 and M4 respectively. The 2026-12-08 read-only verification reports a 50-minute native wait triggers watchdog review; stop is at a boundary. Its no-partial-message evidence is for the durable **per-turn snapshot**, not all store writes. Require an executable kill/restart test; do not assume a stronger persistence guarantee. |
| Quiet hours, pairing only through local CLI, paired secret entry, rejected-mail dismiss only | Already decided in zoom 10; preserve them. |
| Task `running` and settings restart | Product §6.1 says any→any, whereas zoom 10 reserves `running` for dispatcher; story 15 asks no manual restart, whereas zoom 10 marks network/worker changes pending restart. Flag to product/spec owners before implementation; follow the proposed technical contract pending explicit resolution, never silently change the product. |
| Telegram text and photos, N2 web-only creation/update binding, topic binding outside definition | Text/photo support and topic ownership are stated assumptions: confirm with zooms 9 and 3. N2 exact creation/update contract and host isolation belong to zoom 8; no real N2 test is enabled on an unverified host. |
| M3 wiring and UI integration edges not in §10 | Treat generated types/stream (`Z7.4`, `Z7.5`), host switch (`Z9.7`), fixtures (`V.2`) and screen route registration as explicit integration checkpoints below; don't silently add dependencies to §10 or shift milestones. If a checkpoint cannot be met, stop and escalate a specification/plan amendment. |

## Interfaces and ownership

Before parallel work, the milestone integrator lands types/empty signatures and selects owners for each
transaction (general plan §5.3). M3 freezes route-class table, API problem bodies, keyset page/list-item
representations, snapshot watermark, settings reads and change-log rows. M4 freezes card binding, answer
input/outcomes and Telegram records. M5 freezes token entry; M6 definitions/diff/simulation/rights contracts.
Reserve migrations with zoom 2; the integrator alone assigns order and merges cross-domain transactions. The
integrator exclusively writes module roots, host wiring, dispatch tables, lockfiles, generated
TypeScript/OpenAPI, and the shared navigation root; feature branches hand over registrations. Generated
artifacts are checked for drift, not handwritten by surface lanes.

`assistant-api/src/web/` owns explicit Rust wire types (opaque IDs, RFC 3339, money minor units, costs
micro-units, strict request fields); `assistant/src/web/` owns HTTP/auth/transport. Zoom 7 owns the generated
type pipeline and stream storage; clients use its generated types. Owner mutations require paired cookie, CSRF
header and allowed Origin; read bearer never mutates; source credentials are isolated. No HTTP pairing-code
mint. Unknown routes are 404; error codes and headers remain those in spec §§3.1–3.4.

Engine lifecycle owns the atomic card transaction: check owner, pending, binding and processing-time expiry,
then structural base and rights recheck plus activation. Both transports submit the full binding/option to that
same transaction. Telegram tokens are bound to card, group, topic and message; a web-only card has neither
Telegram message nor token. The host owns delivery, not authorization. The harness owns conversation messages;
`engine.db` stores only position notifications and reconciles at startup. Deltas are ephemeral. Browser stream
merges pages by first watermark, identity and revision, applies filters and tombstones, and fully reloads on
id-less resync. No secret appears in UI state, logs, analytics, transcripts, URLs beyond the one-time token,
responses or audit; the key value goes only from the paired form into the vault transaction and trusted provider
transport.

## Ordered PRs

Estimates are authored changed lines including tests, excluding generated output; ~400 is a review target, not a
promise. Every branch starts from `develop`, one PR per row below. Dependencies listed are the exact
general-plan §10 prerequisites; lettered PRs are sequential within their package. An integration checkpoint is
not a new §10 dependency. Each PR's named coverage tests below must execute; all PRs also run general-plan G1,
with web typecheck/test and generated drift check where applicable. VM/host gates are milestone work, not a
substitute for PR tests. Cross-package files are reserved for the stated lane; integrator wiring happens
separately in the shared milestone PR.

| PR / milestone / estimate / branch | Exact §10 prerequisites; changes and done when |
| --- | --- |
| `Z10.1a` M3 ~350 `feat/assistant-route-frame` | `Z1.4`. `assistant/src/web/frame*`, `assistant-api/src/web/` types by integrator: `/api/v1` classified registry, 404 for unclassified, problem details, strict JSON; enumeration and credential route tests pass; required proofs: `bearer_refused_owner_routes`, `mounted_routes_are_classified`. |
| `Z10.1b` M3 ~350 `feat/assistant-web-pairing` | `Z1.4`, after 1a. Adapt `src/pairing.rs`, `src/auth.rs`, `tests/pairing.rs`: CLI mint/exchange, cookie, origin and CSRF; session/bearer route tests pass; required proofs: `derived_origin_accepts_only_listen_origin`, `no_http_pair_mint`, `owner_mutations_require_csrf_and_origin`. |
| `Z10.1c` M3 ~330 `feat/assistant-web-concurrency` | `Z1.4`, after 1b. `src/web/concurrency*`: revision/ETag, idempotency and keyset primitives, API boundary tests pass. M3 read-only UI remains unchanged. |
| `Z10.2a` M3 ~360 `feat/assistant-task-routes` | `Z10.1`, `Z4.4`, `Z7.2`. `src/web/tasks*`, host API tests: task reads and specified owner mutation, CAS/lock fencing; owner action withheld from M3 screen; required proofs: `creation_idempotency_replays_or_rejects`, `mail_task_has_external_provenance`, `owner_cannot_enter_running_and_move_fences`. |
| `Z10.2b` M3 ~320 `feat/assistant-run-input-routes` | same prerequisites, after 2a. `src/web/runs*`, `inputs*`: history, source health/check and conflicts; provenance and API tests pass. Route contracts implemented even where M3 screen only reads. |
| `Z10.6a` M3 ~330 `feat/assistant-settings-seed` | `Z2.2`. `src/settings*`, `src/web/settings/read*`: initial seed, immutable read and precise price representation. Integrator checkpoint: route frame `Z10.1` for mounting; no hidden graph change; required proofs: `settings_seed_once_then_ignore_file`. |
| `Z10.6b` M3 ~300 `feat/assistant-settings-offline` | `Z2.2`, after 6a. `src/settings/offline*`, CLI tests: same validation offline and running-engine refusal; integrator owns CLI wiring. Price refusal checkpoint is `Z4.5` before its named test is run; required proofs: `offline_settings_lock_and_validation`. |
| `Z10.9` M3 ~330 `feat/assistant-rejected-mail` | `Z7.3`, `Z10.1`. `src/web/rejections*`: sanitized external header preview, no body/attachment, list and dismiss only; poll/dismiss never admits; API tests pass. M3 UI is read-only; required proofs: `rejection_dismiss_poll_never_admits`, `rejections_never_expose_body`. |
| `Z10.8a` M3 ~350 `feat/assistant-readonly-work` | `Z7.4`, `Z10.2`, `Z10.9`. `web/src/api/`, `screens/Work*`: generated-type HTTP client and read-only kanban; bounded fake pagination and component tests pass. Integrator checkpoint `Z7.5` stream availability before merge of 8c, not a new §10 edge. |
| `Z10.8b` M3 ~350 `feat/assistant-readonly-inspection` | same prerequisites, after 8a. `web/src/screens/` run history, source health and new rejected-mail review: last-success/couldn't-check, safe provenance, no action controls; responsive/keyboard tests pass. |
| `Z10.8c` M3 ~350 `feat/assistant-snapshot-stream` | same prerequisites, after 8b; integration checkpoint `Z7.5`. Adapt `web/src/api/events.ts`, `queries.ts` and tests for list item equality, first watermark, filters, deletions, reconnect and resync; generated drift check and named stream tests pass; required proofs: `filtered_item_removed_and_tombstone_published`, `invalid_cursor_resyncs_then_closes`, `pages_merge_from_first_watermark`, `stream_payload_matches_list_item`. |
| `Z10.4a` M4 ~350 `feat/assistant-telegram-inbound` | `Z9.7`, `Z7.7`. Adapt `src/gateway/telegram*` into `src/telegram/inbound*`: single poll, transactional offset/inbox, identity/routing, immediate callback acknowledgement; fake Bot API crash tests pass; required proofs: `callback_ack_preempts_outbox_queue`, `telegram_inbox_processed_once_after_crash`, `telegram_only_owner_and_configured_group`, `unbound_topic_fixed_reply_no_model`. |
| `Z10.4b` M4 230–390 `feat/assistant-telegram-outbox` | After `Z10.4a`. Host `telegram/actuator.rs`, `telegram/outbox/dispatch.rs`: live guard + commit 1, no ambiguous resend; only actuator can send. `telegram_poller_cannot_call_send_without_permit`, `queued_dispatch_rechecks_guard_and_sending_never_resends`, `telegram_timeout_ambiguous_one_incident`. |
| `Z10.4c` M4 180–350 `feat/assistant-telegram-rendering` | After `Z10.4b`. Host `telegram/format/`: UTF-16 splitting, escaping, plain-text retry. `telegram_markup_escaped_and_plain_fallback_once`, `telegram_utf16_parts_order_and_failure`. |
| `Z10.4d` M4 160–320 `feat/assistant-telegram-pacing` | After `Z10.4b`. Host `telegram/outbox/pacing.rs`: quiet hours, silent flags, `retry_after`, priority, bounded sending cadence. `telegram_pacing_retry_after_and_edit_priority`, `quiet_hours_silent_and_urgent_audible`. Can run alongside rendering on disjoint files. |
| `Z10.4e` M4 180–340 `feat/assistant-telegram-route-health` | After `Z10.4b`. Host `telegram/{health,repair}.rs`: surface dead destinations, emit one content-free repair without reroute; `dead_destination_repair_contains_no_original`. Topic creation belongs to `Z10.11c`. |
| `Z10.3a` M4 ~380 `feat/assistant-card-answer` | `Z10.4`, `Z6.4`, `Z3.3`. `src/web/cards*`, `src/telegram/cards*`: shared engine answer transaction, exact canonical binding, races, expiry, stale base; `cross_surface_card_race_accepts_once`, `owner_card_identity_and_deadline` and the other card boundary tests pass; required proofs: `card_deadlines_quiet_hours_and_dst`, `card_expiry_at_processing`, `old_group_buttons_refused_card_web_available`, `overnight_card_wait_releases_worker`. |
| `Z10.3b` M4 ~320 `feat/assistant-card-render` | same prerequisites, after 3a. Card rendering, final edits and oversized summary/short binding; no Telegram token for owner edits. N2 creation/update coverage waits for `Z8.8` M9; required proofs: `oversize_card_digest_and_telegram_approval`. |
| `Z10.5a` M4 ~350 `feat/assistant-conversation-routing` | `Z10.4`, `Z7.5`. `src/web/conversation*`, host conversation adapter: shared coordinator turn queue and replies to initiating surface; fixed paused/unbound replies without model calls; `owner_text_requires_paired_csrf_or_verified_telegram_owner` exercises real routes and verifies queue unchanged on refusal; required proofs: `coordinator_shared_and_reply_returns_to_origin`, `paused_persona_fixed_reply_no_model`. |
| `Z10.5b` M4 ~350 `feat/assistant-conversation-recovery` | same prerequisites, after 5a. Startup position repair, id-less deltas and interrupted-turn notice, process-kill tests with harness per-turn transcript; `durable_snapshot_contains_no_partial_turn` and `cut_turn_not_resumed_notice_once_on_origin` assert only the durable snapshot and one fixed notice on origin. S3 checkpoint above; required proofs: `conversation_position_repaired_after_crash`, `stream_committed_only_ephemeral_without_id`. |
| `Z10.10a` M4 ~390 `feat/assistant-card-screen` | `Z10.3`, `Z10.5`. Adapt `DecisionCard.tsx`, `Today.tsx`, `WorkDetail.tsx`: exact context, provenance, rights, expiry and digest, safe one-shot answers and conflict/refetch states; no undo of authorization. Enable the specified task actions, source check and rejection dismissal held back by the M3 screen. Component/API tests pass. |
| `Z10.10b` M4 ~330 `feat/assistant-conversation-screen` | same prerequisites, after 10a. Adapt `Ask.tsx` and queries: shared coordinator transcript, transient deltas, delivery failure and restart notice; label source and keyboard/screen-reader tests pass. |
| `Z10.7a` M5 ~350 `feat/assistant-secret-entry` | `Z6.7`, `Z10.5`. `src/web/secret_entry*`: paired GET, unconsumed refusal, atomic vault write/token consume, no-store/no-referrer, 410 and no returned value; `secret_entry_consumes_only_valid_once` passes. |
| `Z10.7b` M5 ~300 `feat/assistant-secret-form` | same prerequisites, after 7a. `web/src/screens/SecretEntry.tsx`, `Ask.tsx`: standalone and inline same endpoint, masked entry with no persistent key state, name/scope/expiry/set status only; no chat insertion, tests pass. |
| `Z10.11a` M6 ~390 `feat/assistant-workflow-api` | `Z3.5`, `Z3.7`, `Z3.8`, `Z6.6`. `src/web/workflows*`, `simulations*`: exact server graph, versions/diff, draft diagnostics, estimate and `estimate_changed`; finish cross-surface stale-base/rights, withdrawn replacement and final-message-edit integration tests; required proofs: `simulation_increased_estimate_does_not_start`, `structural_approval_rechecks_base_and_rights`, `telegram_card_final_state_edits`, `telegram_long_diff_summary_still_approves`, `withdrawn_card_names_replacement`. |
| `Z10.11b` M6 ~380 `feat/assistant-workflow-screens` | same prerequisites, after 11a. Adapt `Workflows.tsx`, `Studio.tsx`, `FlowCanvas.tsx`, `RunsTab.tsx`, `EditPanel.tsx`: full diff/rights/affected readers, simulation and rollback; old editor actions absent until supported; accessibility and stale-change tests pass; `owner_n1_edit_uses_validation` exercises the same example/validation endpoint, including invalid code. |
| `Z10.11c` M6 ~380 `feat/assistant-persona-rights` | same prerequisites, after 11b. `src/web/personas*`, `grants*`, adapt `Team.tsx` and add persona/rights views: read-only persona conversation, memory edit, pause/resume, topic create and ambiguity; grant revoke conditional on owner decision. Topic fake timeout tests pass; required proofs: `topic_creation_doubt_never_retried`. |
| `Z10.12a` M7 ~370 `feat/assistant-settings-write` | `Z10.6`, `Z10.10`. `src/web/settings/write*`, settings validation: one CAS transaction with audit and change row, pending-restart list; invalid batches leave no trace, tests pass; required proofs: `revision_required_and_stale_return_current`, `secret_absent_from_responses_stream_and_audit`, `settings_atomic_audited_pending_restart`. |
| `Z10.12b` M7 ~350 `feat/assistant-settings-screen` | same prerequisites, after 12a. New `web/src/screens/Settings.tsx`: accessible grouped controls, validation, stale reload, restart disclosure, secret metadata only; response/stream/audit secret scan tests pass. |
| `Z10.13a` M7 ~350 `feat/assistant-digest-source` | `Z7.8`, `Z1.9`, `Z4.7`. engine `digest/activity.rs`, host `digest/definition.rs` adapter and fixture definition: deterministic counts/open unexpired suggestions/health, model-failure fixed template, no task mutations; `digest_template_excludes_expired_suggestions` passes with controlled clock. Installation remains blocked on the built-in definition amendment. |
| `Z10.13b` M7 ~250 `feat/assistant-digest-delivery` | same prerequisites, after 13a. Scheduling, catch-up and General delivery integration; fake recipient observes one digest and fallback. Integrator checkpoint: `Z10.4` gateway; VM evidence for schedule/quiet hours. |

## Fakes and fixtures

Reuse `V.2` temporary real engine database, process kills at named commits, controlled wall/monotonic clock and
scripted provider. Recording fake Telegram must independently record requests, edits, acks, destinations and
silent flags; inject accepted-then-timeout, 429/retry_after, parse failure, dead topics, topic-creation doubt
and interleavings. Fake Thunderbird provides rejected and unreadable headers with sentinel body/attachment
strings; repeat poll and count admitted events/runs. Browser fake server serves generated wire fixtures with
revisions, first-page watermark, identities, tombstones, malformed JSON, authentication failures and stream
truncation; no production bundle of demo data. Use synthetic secret sentinel for byte-for-byte scans including
encodings, all response and SSE bodies, audit, logs, traces, stores, backup and browser state. VM `V.4` uses
browser and fake services but script evidence (state, displayed text, recipient records) decides, not the
computer-use agent's reading. A real Telegram smoke and real provider check wait for M4/M5 respectively.

## Contract coverage

Source: [zoom 10 §9](../assistant-tech/10-surfaces.md#9-checks). Tests are planned. The primary proof closes the
row; follow-up regression or staged prerequisites are notes.

| Row | Contract | Primary proof | Layer | Milestone | PR owner | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | No HTTP route mints a pairing code; a bearer token cannot obtain a paired session | `no_http_pair_mint` | API | M3 | `Z10.1b` | Credentials and routes (section 3.3) |
| 2 | Every mounted route has a class; an unclassified route is not reachable | `mounted_routes_are_classified` | API | M3 | `Z10.1a` | Credentials and routes (section 3.3) |
| 3 | A bearer token reads, and is refused on every owner route | `bearer_refused_owner_routes` | API | M3 | `Z10.1a` | Credentials and routes (section 3.3) |
| 4 | A browser mutation without the CSRF header, without `Origin`, or with a foreign `Origin` is refused | `owner_mutations_require_csrf_and_origin` | API | M3 | `Z10.1b` | Credentials and routes (section 3.3) |
| 5 | The derived origin is used when no public origin is set | `derived_origin_accepts_only_listen_origin` | API | M3 | `Z10.1b` | Credentials and routes (section 3.3) |
| 6 | The input API accepts only source credentials | `input_api_rejects_browser_and_service_bearer` | API | M7 | `Z7.6b` | Credentials and routes (section 3.3) |
| 7 | A mutation without `If-Match` is `428`; a stale one is `412` with the current state | `revision_required_and_stale_return_current` | API | M7 | `Z10.12a` | Web API (sections 3.1, 3.2, 3.4) |
| 8 | A creating mutation retried with its idempotency key creates nothing new | `creation_idempotency_replays_or_rejects` | API | M3 | `Z10.2a` | Web API (sections 3.1, 3.2, 3.4) |
| 9 | The owner cannot move a task to running; moving a running task fences its session | `owner_cannot_enter_running_and_move_fences` | API | M3 | `Z10.2a` | Web API (sections 3.1, 3.2, 3.4) |
| 10 | A simulation whose recomputed bound exceeds the estimate does not start | `simulation_increased_estimate_does_not_start` | API | M6 | `Z10.11a` | Web API (sections 3.1, 3.2, 3.4) |
| 11 | No secret value appears in any response, stream event or audit row | `secret_absent_from_responses_stream_and_audit` | API | M7 | `Z10.12a` | Web API (sections 3.1, 3.2, 3.4) |
| 12 | Text derived from outside data carries its provenance | `mail_task_has_external_provenance` | API | M3 | `Z10.2a` | Web API (sections 3.1, 3.2, 3.4) |
| 13 | A stream event's payload equals the list item for the same revision | `stream_payload_matches_list_item` | API | M3 | `Z10.8c` | Stream (section 3.5) |
| 14 | Only committed changes are published; ephemeral events carry no id | `stream_committed_only_ephemeral_without_id` | API | M4 | `Z10.5b` | Stream (section 3.5) |
| 15 | Pages read at different watermarks merge without loss or double application | `pages_merge_from_first_watermark` | UI unit | M3 | `Z10.8c` | Stream (section 3.5) |
| 16 | An item leaving a filter is removed; a deleted entity is published as deleted | `filtered_item_removed_and_tombstone_published` | UI unit | M3 | `Z10.8c` | Stream (section 3.5) |
| 17 | An old or foreign cursor gets `resync_required` without id, then the stream closes | `invalid_cursor_resyncs_then_closes` | API | M3 | `Z10.8c` | Stream (section 3.5) |
| 18 | A conversation notification lost in a crash is repaired at startup | `conversation_position_repaired_after_crash` | engine integration | M4 | `Z10.5b` | Stream (section 3.5) |
| 19 | General and the web share one coordinator conversation; replies go to the triggering surface | `coordinator_shared_and_reply_returns_to_origin` | API | M4 | `Z10.5a` | Conversations (section 2) |
| 20 | A reply cut by a crash is not resumed and leaves one notice on the right surface | `cut_turn_not_resumed_notice_once_on_origin` | engine integration | M4 | `Z10.5b` | Conversations (section 2) |
| 21 | A paused persona answers with its fixed reply and calls no model | `paused_persona_fixed_reply_no_model` | API | M4 | `Z10.5a` | Conversations (section 2) |
| 22 | One card, one accepted answer, across surfaces | `cross_surface_card_race_accepts_once` | API | M4 | `Z10.3a` | Cards (section 4) |
| 23 | Every card kind carries a binding; an answer with another binding is refused | `all_card_kinds_bind_and_refuse_stale` | API | M9 | `Z8.8b` | Cards (section 4) |
| 24 | Approval of a structural change rechecks the base and rights atomically on both surfaces | `structural_approval_rechecks_base_and_rights` | API | M6 | `Z10.11a` | Cards (section 4) |
| 25 | A withdrawn card names its replacement | `withdrawn_card_names_replacement` | API | M6 | `Z10.11a` | Cards (section 4) |
| 26 | Expiry is judged at processing time | `card_expiry_at_processing` | API | M4 | `Z10.3a` | Cards (section 4) |
| 27 | Web-only cards cannot be answered on Telegram | `web_only_cards_refuse_forged_telegram` | API | M9 | `Z8.8b` | Cards (section 4) |
| 28 | The Telegram message is edited to its final state | `telegram_card_final_state_edits` | API | M6 | `Z10.11a` | Cards (section 4) |
| 29 | An oversized card stays approvable from Telegram and shows the same short digest as the web | `oversize_card_digest_and_telegram_approval` | API | M4 | `Z10.3b` | Cards (section 4) |
| 30 | Only the owner in the configured group is heard | `telegram_only_owner_and_configured_group` | API | M4 | `Z10.4a` | Telegram (section 5) |
| 31 | An update is processed once across a crash | `telegram_inbox_processed_once_after_crash` | engine integration | M4 | `Z10.4a` | Telegram (section 5) |
| 32 | An unbound topic gets one fixed reply and no model call | `unbound_topic_fixed_reply_no_model` | API | M4 | `Z10.4a` | Telegram (section 5) |
| 33 | The button acknowledgement is never delayed | `callback_ack_preempts_outbox_queue` | API | M4 | `Z10.4a` | Telegram (section 5) |
| 34 | Queued intent requires live guard + commit 1 at dispatch; an unknown outcome is never blindly resent | `queued_dispatch_rechecks_guard_and_sending_never_resends` | engine integration | M4 | `Z10.4b` | Telegram (section 5) |
| 35 | Markdown is escaped or converted; a parse failure falls back to plain text once | `telegram_markup_escaped_and_plain_fallback_once` | API | M4 | `Z10.4c` | Telegram (section 5) |
| 36 | Long messages are split in UTF-16 units into valid parts, in order; a failed part stops the rest | `telegram_utf16_parts_order_and_failure` | API | M4 | `Z10.4c` | Telegram (section 5) |
| 37 | `429` waits for `retry_after`; pacing stays under 20 per minute; edits go first | `telegram_pacing_retry_after_and_edit_priority` | API | M4 | `Z10.4d` | Telegram (section 5) |
| 38 | A send timeout is never resent and yields one incident | `telegram_timeout_ambiguous_one_incident` | engine integration | M4 | `Z10.4b` | Telegram (section 5) |
| 39 | A dead destination gets one content-free repair notice, never the original; its card stays answerable on the web | `dead_destination_repair_contains_no_original` | API | M4 | `Z10.4e` | Telegram (section 5) |
| 40 | After a group change, old buttons are refused and pending cards stay answerable on the web | `old_group_buttons_refused_card_web_available` | API | M4 | `Z10.3a` | Telegram (section 5) |
| 41 | A topic creation in doubt is not retried and yields one incident | `topic_creation_doubt_never_retried` | API | M6 | `Z10.11c` | Telegram (section 5) |
| 42 | At night a non-urgent message goes out silently; an urgent card notifies | `quiet_hours_silent_and_urgent_audible` | API | M4 | `Z10.4d` | Quiet hours and digest (section 5.3) |
| 43 | A non-urgent card created during quiet hours expires one hour after quiet hours end; an urgent one an hour after creation | `card_deadlines_quiet_hours_and_dst` | engine integration | M4 | `Z10.3a` | Quiet hours and digest (section 5.3) |
| 44 | A run waiting overnight for its card holds no worker | `overnight_card_wait_releases_worker` | engine integration | M4 | `Z10.3a` | Quiet hours and digest (section 5.3) |
| 45 | The digest falls back to its template when the model fails and lists no expired suggestion | `digest_template_excludes_expired_suggestions` | engine integration | M7 | `Z10.13a` | Quiet hours and digest (section 5.3) |
| 46 | Rejected and unreadable mails are listed with reference, reason and header preview, never a body | `rejections_never_expose_body` | API | M3 | `Z10.9` | Rejected mail and secret entry (sections 3.6, 6) |
| 47 | Dismissing, reloading and polling again create no event and no run | `rejection_dismiss_poll_never_admits` | API | M3 | `Z10.9` | Rejected mail and secret entry (sections 3.6, 6) |
| 48 | Secret entry: `GET` consumes nothing; a refused `POST` consumes nothing; one accepted `POST`; then `410` | `secret_entry_consumes_only_valid_once` | API | M5 | `Z10.7a` | Rejected mail and secret entry (sections 3.6, 6) |
| 49 | A settings write is all-or-nothing, audited, and restart keys are listed until restart | `settings_atomic_audited_pending_restart` | API | M7 | `Z10.12a` | Settings (section 7) |
| 50 | `assistant.json` seeds the table once and is ignored afterwards | `settings_seed_once_then_ignore_file` | engine integration | M3 | `Z10.6a` | Settings (section 7) |
| 51 | The offline command line refuses to run while the engine runs and validates like the web | `offline_settings_lock_and_validation` | engine integration | M3 | `Z10.6b` | Settings (section 7) |
| 52 | Prices below a cent are counted exactly; a model without a price is refused | `subcent_cost_exact_unpriced_refused` | engine integration | M3 | `Z4.5a` | Settings (section 7) |

Cross-zoom proof checkpoints: row 6 is tested by `Z7.6b` at the actual input route; row 11 requires
`Z6.5`/`Z6.7` and the M7 settings audit; rows 13/15/17 require the `Z7.5` stream; rows 24/25/28 require
`Z3.4`/`Z3.5` and draft replacement. `Z10.3b` tests final edits for answer, expiry and cancellation in M4;
`Z10.11a` completes row 28 with replacement in M6. Rows 23 and 27 are owned by `Z8.8b` in its M9 web approval
PR: `Z10.3a/b` must already test all kinds available in M4, and `Z10.11a` tests owner-edit web-only cards in M6;
the full N2-inclusive rows cannot honestly pass earlier. `Z4.5a` owns row 52; `Z10.6b` supplies price data
before that proof. Row 34 uses `Z6.2` guard and real effect record; row 44 uses `Z1.8`/`Z7.7` and real worker
pool. These are test integration checkpoints, not edits to §10 dependency order.

## Reuse and retirement

- Adapt existing `web/src/screens/Work.tsx`/`WorkDetail.tsx` to kanban, `Workflows.tsx` and
  `Studio.tsx`/`FlowCanvas.tsx`/`RunsTab.tsx`/`EditPanel.tsx` to workflows and run inspection, `Team.tsx` to
  personas, `Ask.tsx` to coordinator conversation, and `DecisionCard.tsx` to bound cards. `Today.tsx` is adapted
  as a summary, not a second state store. New screens: inputs/health and rejected mail, secret entry, settings,
  detailed rights and simulations as needed; N2 page is `Z8.8`. Preserve the existing typography/theme,
  responsive shell, Base UI components and reduced-motion behavior; designer reviews hierarchy and real states
  rather than a blanket visual redesign.
- Design acceptance: readable on narrow and wide viewports, no horizontal trap, keyboard-only operation, visible
  focus, semantic labels/status/errors, no color-only state, sufficient contrast, non-disruptive announcements,
  and reduced motion. Always distinguish empty, loading, stale, offline and *couldn't check*. Show external
  provenance as quoted observation. Card conflicts show the actual winner/replacement, never claim success
  optimistically. Accessibility and visual usability require a designer/owner look at milestone demos, plus
  automated component checks; no mockup is specified here.
- Adapt `tests/pairing.rs`, `tests/api.rs`, `src/gateway/telegram/tests.rs`,
  `web/src/api/{http,events}.test.ts`, `web/src/components/DecisionCard.test.tsx`, `screens/Team.test.tsx`, and
  mock server tests to the new contracts and recorded outcomes. Retire assertions tied solely to `/v1`, old
  undo, invalidation-only stream or old fixed invoice UI; map every old assertion to its replacement or explicit
  obsolete reason before `Z9.8`. Preserve replay fixtures for M6. The PoC's exact owner/version/once,
  stale-no-grants, uncertain send/turn, mail batch atomicity, Telegram identity/token/no-rerouting,
  pairing/cookie/CSRF/origin, and directory separation properties must all pass at their owning engine/host
  tests before deletion (§7.4); mail batch belongs `Z7.2`, directory separation `Z9.8`/`Z9.6`, not a fake UI
  proof.
- Adapt existing handwritten `gateway/telegram.rs`, don't replace it with a new SDK. Replace `api.rs`, `api/`,
  `channels.rs`, `assets.rs` route by route; keep pairing/auth with stricter missing-Origin handling. Keep
  `assistant.json` solely as a one-time seed. Old fixed invoice runtime stops in M3, removed in M4 by `Z9.8`
  only after the parity inventory and passing safety tests; no parallel old editor after host switch.

## Handoffs and parallel work

`Z10.1` hands route-class/auth primitives to `Z6.4`, `Z7.4`, `Z7.5`, `Z7.3`/`Z10.9` and M3 route lanes. `Z10.6`
hands validated price reads to `Z4.5`. `Z10.2` + `Z7.3` + `Z7.5` unblock `Z9.7`; `Z10.3` + `Z10.5` unblock
`Z9.8` only after §7.4 parity inventory. `Z10.4` hands guarded outbox and send port to `Z4.6`, `Z4.7`, `Z10.3`,
`Z10.5`. `Z10.11` gives the web foundation to `Z8.8`, which owns the N2 page and M9 full web-only card check.
`Z7.6b` owns the source-credential input route and its cross-route credential test, and no web route may reuse
bearer/browser credentials there. `V.4` owns machine scenarios; `V.6` owns deployment/secret scan/no-N2 host
gate.

Parallelize only disjoint feature files: M3 API, mail and screens; M4 Telegram, cards and conversations in
prerequisite order; M5 vault and form; M6 lifecycle and screens; M7 clock and settings. Each team gives the
integrator its route/module/typed-body registration and migration request, never edits shared roots or generated
outputs. The cross-domain approval, send commit, token consumption and settings-audit transactions each have a
single engine/store owner, reviewed jointly at the checkpoint. An unavailable dependency blocks its integration
test and milestone; it does not change the assigned milestone.
