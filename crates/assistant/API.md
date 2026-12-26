# Bosco HTTP API

`bosco serve` runs the engine host: it owns `data/engine.db` (tasks, cards, workflows, runs)
and serves the web app and the owner's API under `/api/v1/`. Browser credentials live apart in
`data/browser.db`. The proof-of-concept `/v1/` API and its `work.db` are gone: the engine
replaces them.

## Engine host (`/api/v1/`)

Every route has one class; any other method or path answers `404 not_found`, never the page.
`HEAD` is not declared on any route, so it gets that `404` too (with no body, as HEAD requires).

| Method and path | Class | Answer |
| --- | --- | --- |
| `GET /`, `GET /assets/*` | Public | the web app; strict Content-Security-Policy (inline scripts allowed by SHA-256 only), `Referrer-Policy: no-referrer` |
| `GET /api/v1/health` | Public | `{"status": "ok"}`, liveness only |
| `GET /api/v1/health/detail` | Read | `{version, release, engine_schema, latest_schema, quick_check, migration_marker, pending_cards, unresolved_incidents, stalled_runs, disabled_workflows, retired_workflows, last_cron_admission?, last_automatic_backup?, password_sign_in, oidc_sign_in, oidc_problem?, authentication, telegram: {configured, chat_id_set, enabled, running, last_digest_day?}, vault: {state, message?}}`: `release` is the release version the binary was built for (`0.2.0`) or `dev` for any other build, which is never offered updates; `disabled_workflows` counts the workflows stopped after three failures (`invalid`), `retired_workflows` those the owner retired, which is not a problem; `last_automatic_backup` is when the last nightly backup succeeded, absent before the first; `password_sign_in` is whether the owner's password is on, `oidc_sign_in` whether the linked identity can sign in at the provider, `oidc_problem` why it cannot although one is linked (`vault_locked`, `vault_error`, `secret_missing`); `authentication` is `on`, or `off` when this host takes whoever reaches it for the owner; counts and times only, never titles, ids, data, secret values or key material; `quick_check` is `"skipped"` above 1 GiB; `vault.state` is `unlocked`, `locked:key_missing` or `locked:key_wrong` (and `error` with `message` naming only the key path when the key configuration is invalid) |
| `POST /api/v1/pair/exchange` | Public | body `{"code": "..."}`; `204` with the session cookie, `401 unauthenticated` for an unknown, used or expired code |
| `GET /api/v1/sign-in` | Public | `{ways: [{kind}]}`: the ways a browser can sign in now. `link` is always there except while authentication is off (`[]`), `password` while the owner has it on, `oidc` (with `name?`, the owner's word for the provider) while an identity is linked and the client's secret readable, both only when this request came where a password may travel (see Password). The provider is not asked. Nothing else is said; ignore a `kind` you do not know |
| `POST /api/v1/sign-in/password` | Public | body `{"email", "password"}`; `204` with the same session cookie as a link; `401 unauthenticated` for a wrong e-mail or a wrong password, alike; `404 not_found` whenever `GET /api/v1/sign-in` does not list `password`; `403 origin` without an allowed `Origin`, a missing one included; `400 malformed`, over 16 KiB included; `429 rate_limited` when earlier tries of this address are still waiting and `503 busy` when too many are being checked, both with `Retry-After` |
| `POST /api/v1/sign-in/oidc` | Public | no body; starts signing in at the owner's provider: `200 {location}`, where the page sends the browser, and the cookie of the round (see Identity provider). `404 not_found` whenever `GET /api/v1/sign-in` does not list `oidc`; `403 origin` as for the password; `502 provider_unreachable`, or `502 provider_invalid` when it answers something else than expected |
| `GET /api/v1/sign-in/oidc/callback` | Public | `?code&state` or `?error&state`, from the provider: always `303` to `/#oidc=<word>`, with the session cookie when it is `signed_in`. `404 not_found` while no provider is set, and where a password may not travel |
| `GET /api/v1/session` | Read | `{"via": "cookie", "expires_at": "<RFC 3339>", "timezone": "<IANA name>"}` (the owner's zone) or `{"via": "bearer"}`; `{"via": "no_authentication", "timezone"}` while authentication is off |
| `POST /api/v1/logout` | Owner | `204`, revokes the session, cancels the links it minted and clears the cookie (`Max-Age=0`) |
| `GET /api/v1/tasks?state=&assignee=&category=&cursor=&limit=` | Read | a page of tasks |
| `POST /api/v1/tasks` | Owner | `{"title", "category", "description"?, "due_at"?, "assignee"?, "after"?}`: an ordinary task to do, created by the owner (set by the server; a `creator`, `state` or other field is `400 malformed`). `assignee` is `owner` (default) or `persona:<id>` of any persona the host serves; `due_at` a date `YYYY-MM-DD` (due by its end, in the owner's time zone) or an RFC 3339 instant, not in the past. `after` names 1 to 8 distinct predecessor task ids: each must exist, none may be the task itself, and together they may not form a cycle (checked in the write transaction, else `422 invalid` at `after`). `201` with the task and its `ETag`; `422 invalid` with one diagnostic per refused field |
| `GET /api/v1/tasks/{id}` | Read | one task with `ETag: "<revision>"`. A delegation's task (category `delegation`, creator `persona:coordinator`, assignee the target persona) is `running` during the target's turn, then `done` with `result: {"answer"}`, `blocked` with `block_reason`, or `failure`/`cancelled` with `result: {"error"}`; `evidence` holds `conversation:<persona>/<session_id>` (the target's conversation) and `tool:<name>` per tool it ran, then, for a delegation or a task, `lancé : <bash|fetch> : <command or url, 200 characters> → <réussi|en échec|résultat inconnu>[, autorisé par <votre règle|le jugement>]`, secrets hidden, per shell or fetch call that ran on its own and `refusé : <tool> (<why>)` per refused call. A running task also carries `started_by` read from its delegation lock (`board`, `owner`, `mission` or `coordinator`); an ordinary `todo` task assigned to a persona carries `auto_hold` with the first applicable wait code (below). A task with predecessors carries `after: [{"id", "title", "state"}]` on list items and detail (at most eight, in id order); it is not started and cannot be launched until each predecessor is `done`. When a persona's latest attempt ended before its turn did, the detail carries `interruption: {"attempt", "outcome", "uncertain_calls"?, "incident_id"?}`: `outcome` is `stopped` (every outside call settled or only read) or `outcome_unknown` (a call able to act outside never settled), `uncertain_calls` lists `{"tool", "call_id"}` for that second case in start order, and `incident_id` is the Coordinator's incident task for it. It is absent for an attempt that completed, and once a relaunch is running. Nothing is relaunched by this read |
| `GET /api/v1/auto-tasks` | Read | `{"per_persona", "total", "per_hour", "total_running", "personas": [{"persona", "served", "on", "paused", "running", "started_this_hour", "concurrent", "per_hour"}]}`: the shared defaults from `bosco.json`, automatic tasks running across personas now, and one entry per persona the host knows in roster order. Each persona's `concurrent` and `per_hour` are its resolved limits: its own definition overrides where set, otherwise the shared `per_persona` and `per_hour` defaults. `served` is whether its service runs now, `on` its live automatic-tasks switch, `paused` the engine's persona state, `running` automatic tasks running for it now, `started_this_hour` automatic starts recorded for the current UTC hour |
| `PATCH /api/v1/tasks/{id}` | Owner | `If-Match: "<revision>"`; body: at least one of `title`, `description`, `category`, `due_at` (`null` removes it), `assignee`, `state` (`todo` to reopen or resume, `waiting`, `done`, `cancelled`), `after` (the predecessor ids to set, `[]` removes every dependency, omitted leaves them unchanged; rules as at creation). For `waiting`, supply `waiting_for` as a short reason (see below). Fields are checked as at creation. `200` with the task and its new `ETag` (one revision for the whole edit); `412 task_changed`, `409 transition_refused` for a running task, a suggestion, an incident, an unsupported move, or any edit of a workflow's wait other than `state` alone to `done`, `cancelled` or `todo`, `422 invalid` (a field, `after` with a missing predecessor, itself or a cycle, `running`, an empty edit), `428 precondition_required`, `404 not_found`. `PATCH` never sets `running`: the owner starts a `todo` task through `POST /api/v1/tasks/{id}/start`, relaunches a failed task through `POST /api/v1/tasks/{id}/relaunch`, and the automatic-task loop starts eligible `todo` tasks. Reopening with `state: "todo"` remains the ordinary move (the page's « Rouvrir ») for an owner's task, including from `failure`. A task assigned to a persona that is in `failure` is not reopened to `todo` (`409 transition_refused`): it may already have acted outside, so it is relaunched through `/relaunch`. Changing `assignee` on a failed task stays allowed and leaves it in `failure`. |
| `POST /api/v1/tasks/{id}/start` | Owner | Empty body and `If-Match: "<revision>"`. Claims one existing ordinary `todo` task, whoever created it, already assigned to a served, unpaused conversational persona, with no declared required rights and with every predecessor in `after` done. `202` with the same task's `running` snapshot and new `ETag`. `409 waiting_dependency` with a diagnostic naming a predecessor that is not done (including one failed or cancelled); `409 transition_refused` for another ineligible state or rights. Assignment alone never starts a task. It never claims a `failure` task: relaunching uses `/relaunch`. |
| `POST /api/v1/tasks/{id}/relaunch` | Owner | Empty body and `If-Match: "<revision>"`. One explicit owner request that atomically verifies the task identity, `failure` state and revision, the same persona/rights/predecessor/pause eligibility checks as `/start`, and claims the task directly from `failure` to `running` under a manual `owner` turn (no intermediate `todo` write). `202` with the task's `running` snapshot, `started_by: "owner"` and new `ETag`; the failed attempt's `result` and reason stay until the new turn settles. `412 task_changed` for a stale revision (including a double confirmation), `409 waiting_dependency` with a diagnostic naming a predecessor that is not done, `409 transition_refused` for another state, kind, rights or paused persona, `409 persona_unavailable` for an unserved assignee, `409 agent_task` for a work entrusted to an outside agent (never started again), `503 conversations_unavailable`, `428 precondition_required`, `400 malformed`, `404 not_found`. The automatic dispatcher never claims or retries a failed task; cancelling the confirmation sends nothing and leaves the failed card, reason and revision unchanged. |
| `POST /api/v1/tasks/{id}/stop` | Owner | Empty body and `If-Match: "<running revision>"`. Requests a stop of this host's live `/start`, `/relaunch` or board-started attempt, or of a work entrusted to an outside agent. `202` with the task snapshot and its `ETag`; not confirmation of cancellation. `412 task_changed` for a stale revision, `409 transition_refused` when no matching live attempt is stoppable (including finished tasks and other kinds of work), `404 not_found`, `428 precondition_required`, `400 malformed`. |
| `POST /api/v1/tasks/{id}/done` | Owner | empty body, `If-Match: "<revision>"` (the task's `ETag`); the task marked done with its new `ETag`. `428 precondition_required` without `If-Match`, `400 malformed` for another tag or a body, `412 task_changed` when the task moved since, `409 transition_refused` unless it is `todo`, `blocked`, manually waiting or a workflow's structured wait, `404 not_found` |
| `GET /api/v1/timers?state=active\|all` | Read | `{"timers": [TimerItem]}`, newest first, at most 200; `active` by default. TimerItem: `id`, `label`, `kind` (`once`/`every`), `every_minutes`?, `next_due_at`? (RFC 3339, absent once ended), `state` (`active`/`done`/`cancelled`), `created_by` (`{"kind":"owner"}` or `{"kind":"persona","id"}`), `conversation`? (the persona's conversation it was set in), `created_at` |
| `POST /api/v1/timers` | Owner | `{"label", "in_minutes"?, "at"?, "every_minutes"?}`: once in `in_minutes` or at `at` (RFC 3339, within a year), repeating every `every_minutes` when given (alone: first one interval from now); minutes 1 to 527040, label 1 to 200 characters, at most 100 active timers. Created by the owner (set by the server; any other field is `400 malformed`). `201` with the TimerItem; `422 invalid` |
| (Telegram) | — | no route: the owner's Telegram places (the private chat with the Coordinator, the topics of a forum supergroup with their personas) are a channel of `serve` itself, opted in by `config/telegram.json` (written from Administration or by hand; its fields, `forum.topics` and `notify` included, are described in the README, Telegram) and `BOSCO_TELEGRAM_BOT_TOKEN`. Each place's active conversation and the ones `/new` closed are ordinary conversations of its persona under `/api/v1/personas/<id>/conversations` |
| `GET /api/v1/missions?state=active\|all` | Read | `{"missions": [MissionItem]}`, newest first, at most 200; `active` by default. MissionItem: `id`, `persona`, `title`, `goal`, `kind` (`once`/`every`), `every_minutes`?, `next_due_at`? (RFC 3339, absent once done or stopped), `state` (`active`/`done`/`stopped`), `created_at`, `last_fired_at`?, `last_task`? (`{"id", "state"}`: the task of its last firing; outcome and evidence in `GET /api/v1/tasks/{id}`), `display_id`? (the kept display it asks again) |
| `POST /api/v1/missions` | Owner | `{"persona", "goal", "title"?, "in_minutes"?, "at"?, "every_minutes"?}`: one turn of `persona` (a persona the host runs) on `goal` (1 to 4000 characters) at each deadline; timing as `POST /api/v1/timers`; `title` 1 to 200 characters, the goal's first line by default; at most 20 active missions. Scheduled by the owner (any other field is `400 malformed`). `201` with the MissionItem; `422 invalid` (diagnostic code `invalid_mission`, path the field) |
| `POST /api/v1/missions/{id}/stop` | Owner | empty body: no further firing; a task already running goes on. `200` with the MissionItem; `409 mission_not_active` once done or stopped; `404` |
| `GET /api/v1/displays` | Read | `{"displays": [KeptDisplay]}`, the drawn answers the owner keeps, in the order he kept them, at most 60. KeptDisplay: `id`, `name`, `place` (`today`/`page`), `mode` (`as_is`, a dated copy; `recomputed`, its figures read again without a model; `asked`, the question asked again), `answer` (`{"display", "reads", "author", "model", "at"}`: the display in blocks, for each block the tool whose answer Bosco took its values from or `null` when the model gave them, the persona, the model and when it was drawn; `author` and `model` are empty for `recomputed`, whose names are those of the data), `unreadable`? (`true` when the stored answer is damaged: `answer` is then empty, and the display can still be removed), `read_at` (when its figures were read: the date of the answer, until it is read again), `created_at` (when he kept it), `source` (`{"persona", "conversation", "call"}`), `mission`? (the MissionItem that asks it again, with `display_id`), `failure`? (`{"at", "reason"}`: why the last refresh gave nothing newer; `answer` is then still the previous one, whole), `refreshing` |
| `GET /api/v1/displays/offer?persona=&conversation=&call=` | Owner | how the answer that call drew can be kept, without reading anything again: `{"name", "question", "best", "recomputed": <way>, "asked": <way>, "model_calls", "gone", "preview"?}`, a way being `{"possible", "why"?, "name", "reads": [{"tool", "arguments", "dated"}]}`. `why` is in words for the owner; the top `name` is the answer's title, for a copy, and a way's `name` one that judges no figure; its `reads` are what is read again each time, empty when it is closed; `model_calls` is the most calls to the model one new answer takes; `gone` lists what a recomputed display leaves out and `preview` is what it would show. `404` when there is no such answer; `503 conversation_unread` when its conversation could not be read: try again |
| `POST /api/v1/displays` | Owner | `{"source", "name", "place", "mode", "question"?, "rhythm"?}`; `rhythm`, for `asked` only, is `{"every": "hour"}`, `{"every": "day", "at": "HH:MM"}` or `{"every": "week", "day": "monday", "at": "HH:MM"}` on the owner's clock, kept when the clocks change. `201` with the KeptDisplay; `422 invalid` (path the field; `mode` when this answer cannot be kept that way); `404` without such an answer; `503 conversation_unread` when its conversation could not be read: try again |
| `PATCH /api/v1/displays/{id}` | Owner | `{"name"?, "place"?}`; `200` with the KeptDisplay, `422 invalid`, `404` |
| `POST /api/v1/displays/{id}/refresh` | Owner | empty body: starts reading it again, or joins the reading under way. `202` with the KeptDisplay, `refreshing` true; the list says what came of it. `409 a_copy` for a dated copy; `404` |
| `DELETE /api/v1/displays/{id}` | Owner | `204`; its mission is stopped, the conversation keeps its answer. `404` |
| `POST /api/v1/timers/{id}/cancel` | Owner | empty body: stops any active timer, the owner's or a persona's; its unread notice stays. `200` with the TimerItem; `409 timer_not_active` once fired or cancelled; `404` |
| `GET /api/v1/notices?state=unread\|all` | Read | `{"notices": [NoticeItem]}`, newest first, at most 200; `unread` by default. NoticeItem: `id` (digits), `timer_id`, `label`, `due_at` (latest occurrence), `fired_at`, `occurrences` (more than 1 when intervals were missed while it was unread or the host was off), `created_by`, `conversation`?, `acknowledged_at`? . A message of an extension is one too: `id` starts with `m`, `timer_id` is empty, `label` is its title, `text` its words, `extension` = `{id, title}`, `occurrences` counts the unread ones it replaced; a persona never reads it |
| `POST /api/v1/notices/{id}/ack` | Owner | empty body: the owner read it; `200` with the NoticeItem, again the same when already read; `404` |
| `GET /api/v1/cards?state=&cursor=&limit=` | Read | a page of cards |
| `GET /api/v1/cards/{id}` | Read | one card A workflow change’s `reading_tools` names the MCP tools of its agent steps that are known to only read; the others may act outside. |
| `POST /api/v1/cards/{id}/answer` | Owner | `{"option", "binding"}` exactly: for a change card `approve` or `refuse`, for a step (`ask`) card one of its options or `refuse` (for a list to choose from, the options are the numbers `"1"` to at most `"20"`, `refuse` means none, `request.choose` holds the frozen `items`, what is `shown` of each and `unshown` (some field is drawn nowhere), and `display` ends with that list, marked `exact`: its values and titles are written without rounding), and the 64 lowercase hex digits of the binding shown; the surface is always `web` for this route; when the owner answers the same step card from a Telegram inline button, the engine records `surface: "telegram"` and sends `callback_query` to the bot in the owner's private chat or the forum's General topic (options + Refuser; `telegram-state.json` remembers sent cards; stale/expired clicks change nothing). `200` with the answered card: an approval of a change card activates the exact proposed version in the same transaction; a step card's answer is recorded and its run is requeued in the same transaction (it resumes on its next drain and takes the chosen option's branch, or `on_refused` for `refuse`). `409` with the card as it is now in `card`: `card_changed` (another binding), `card_withdrawn` (`replaced_by`), `card_not_pending` (answered first, with `answer` and `surface`, or expired when processed), `stale_base` (the workflow appeared since the proposal; the card is now withdrawn), `change_invalid` (the stored version no longer validates or matches; withdrawn). `422 invalid` for an option the card does not offer, `400 malformed` for any other body (unknown or duplicate field, short binding, over 1 KiB), `404 not_found` |
| `GET /api/v1/cards/{id}/extension` | Owner | what an extension's card shows beyond its sentence: `{card_id, id, title, version, base_version?, sentence, removal?, restores?, abilities: [{about, text, warn?}], added, dropped, evidence: {shows: [{label, view, from, display}], tests, rehearsals?, totals?, tried?, made_up?, withheld?, missing_secrets?, unproven?, data?}, files: [{name, text?, old?}]}`. `abilities`, `added` and `dropped` are written by Bosco from the manifest and from the MCP tools as they were when the version was proposed: a site read over `http` is another right than the same over `https`. `from` is `real`, `blank` (the real sources with nothing of the owner's, for the views that a new address kept from his data), `test` or `empty`; `withheld` names those addresses and tools; `totals` are sentences Bosco wrote from a line it found on the page, with its exact value and unit; `tests` are the tests that passed and `unproven` those that ran and assert nothing; `rehearsals` says for each rendez-vous how many trials and model calls it had and what came of the last, or that it was not run. `data` is `{title, changes: [{text, rows?, warn?}], digest?}`: the rows a first version brings by itself, what a new version or a return removes, changes and adds in the owner's data (tried on a copy; `rows` are the first five of those a sentence counts), or what a removal does with it. `files` holds the changed files only for a change. `404` for any other card, and for one whose content no longer matches its digests. It is answered by `POST /api/v1/cards/{id}/answer`: its options are `approve`, with `approve_tried` (start with the data of the trials, frozen before the card and bound to it by its digest) for a first version that was tried, or `approve_erase` (erase the data) for a removal. `409 change_rejected` with an `extension_data` diagnostic when the owner's data cannot take the version, or changed since the card so that `data` is no longer exact: nothing changed and the card still waits |
| `POST /api/v1/cards/{id}/preview` | Owner | body exactly `{"binding", "limit"?}`: offline preview of the pending workflow modification card (`limit` 1 to 50 most recent retained events routed to that workflow and matching the candidate's triggers, default 10). Replays the candidate on one read snapshot of current state in a private in-memory copy, in admission order with each event's own time as the clock; no activation, persistence, live effect, model, tool, persona or transform call. `200` with `{card_id, binding, workflow, base_version, base_hash, proposed_version, proposed_hash, snapshot_at, history_truncated, partial, truncated, events: [{admission_sequence, occurred, kind, outcome, outputs: [{name, value?}], tasks: [{id, action: "created"|"updated", state}], seen: [{set, mode: "check"|"add", result}], truncated}]}`; `outcome` is `{"state": "completed"}`, `{"state": "failed", "step"?, "code"?}`, `{"state": "would_ask", "step", "options"}` or `{"state": "partial", "step", "reason": "tool"|"model"|"persona"|"transform"|"unsupported"}`; an output's `value` is absent when cut by the bound, and the answer never carries an event payload, task title or data, or internal error text. With no matching retained event, `200` with `events: []` and the same binding metadata. `409 card_changed` (another binding), `card_not_pending` (answered first), `card_expired` (past its deadline; the card is not expired by the read), `stale_base`, `change_invalid`, `preview_in_progress` (another preview runs on this host: at most one at a time); `422 not_modification` (creation, source or step card), `input_unavailable` (a selected retained event cannot be replayed as admitted; the diagnostic `code` is `missing_payload`, `changed_content` or `invalid_event_time`), `state_too_large` (relevant live state over 20,000 rows), `invalid` (limit outside 1 to 50, `path: "limit"`); `404 not_found`; `400 malformed` for any other body (unknown or duplicate field, positional array, short or non-lowercase-hex binding, over 1 KiB). Needs the cookie, `X-Assistant-Request: 1` and an allowed `Origin`; the bearer gets `403 owner_only`. Answering the card still goes through `/answer` as before. |
| `POST /api/v1/cards/{id}/test-cases` | Owner | body exactly `{"cases"}` or `{"rerun": true}`; 1 to 20 cases, each `{name? (at most 120 characters), event: {kind?, payload, occurred? (not before 1970)}, fixtures?, expect?}`; `{"rerun": true}` runs again exactly the cases last run on this proposal (kept in memory with the report): runs each case against the workflow proposal the pending change card stands for, new or modified, in a private in-memory copy with the production driver and answers `200` with `{card_id, workflow, proposed_hash, ran_at, passed, failed, partial, cases}`. `event.kind` (`kind@version`) may be omitted when the workflow subscribes to one kind or is call-only; the payload is checked against the kind's (or the callable's) schema. `fixtures` are canned results by step id: a `decide` step's answer name or `unsure`, an `agent` step's answer text (an object when it declares a `result`), a `tool` step's structured content (a string when it declares `text`), an `ask` step's chosen option (`null` for a refusal; for a list to choose from, the number of the item, from 1, or `null`), a `call` step's outputs object, a `transform` step's result. `expect` is `{state?` (a run state, default `succeeded`)`, outputs?` (name to value, numbers compared by value)`, tasks?` (exactly the tasks created, in order, `{title, assignee?, category?}`, the assignee being `owner` or `persona:<id>`)`}`. Every external port (model, persona, tool, transform, owner answer, called workflow) is replaced by its fixture: a step without one fails the case as `fixture_missing`, a fixture the step cannot accept (wrong shape, an `ask` option it does not offer, a `decide` answer it does not list) as `fixture_invalid`, and nothing is dispatched, sent or written to the live store. Each case reports `verdict` (`pass`, `fail`, or `partial` when the run reached a step the simulation cannot run), the final `state`, the `steps` path (bounded), `warnings` (`unused_fixture`: a fixture keyed by a step id the workflow does not have; never a failure) and `mismatches` (`code` `state`, `output`, `task`, `event`, `fixture_missing` or `fixture_invalid`, with bounded `expected` and `got`). The canned results check the wiring, not the quality of any model or tool answer. The last report is kept in memory and shown as `change.test_report` on the card while the proposal stands; a restart forgets it. `404 not_found`, `409` (`card_not_pending`, `card_expired`, `stale_base`, `change_invalid`, `no_kept_cases` for a re-run with nothing kept, `preview_in_progress` while another test run holds the engine's slot, the `workflow_test` tool included), `422` (`not_workflow_change`, `invalid` for a case count out of bounds, a name over 120 characters or an unknown `expect.state`), `400 malformed`. A bearer gets `403 owner_only`. |
| (owner notes) | — | no route: `owner.note@1` events come only from the Coordinator's `workflow_run_note` (README, Persona tools). An optional `items` argument carries 0–20 strings of 1–200 characters each; omission remains distinct from an empty list. Their runs and tasks appear in `GET /api/v1/runs` (`event_kind: "owner.note@1"`, run id `event:<admission>:<workflow>`) and `GET /api/v1/tasks` (`source_label: "note du propriétaire"`, task id `run:<run_id>:<step>:<iteration>`) |
| `GET /api/v1/workflows?cursor=&limit=` | Read | a page of workflows, each with the sentence of its active version and `persona` (the persona it runs as; absent when none is recorded) |
| `GET /api/v1/workflows/{id}` | Read | one workflow (same fields, `persona` included) with its active version's hash, graph and declared outputs; never the definition itself. An `if` node labels its outgoing edges `then` and `else`, and a `find_tasks` node labels its outgoing edges `none`, `one` and `several`. An empty branch goes directly to the next step, if any. `seen` lists the workflow's memory sets across runs: `[{"set", "count", "last_key"}]`, empty when none. `problem`, when an extension a step calls no longer fits: why, in the owner’s words. |
| `GET /api/v1/workflows/{id}/definition` | Owner | the active version as stored: `{"definition": <the stored canonical JSON object>, "persona": "<persona>", "version": <n ≥ 1>}`. `404 not_found` for an unknown workflow, one without an active version, or a stored record that does not read back as the canonical JSON object its hash names (no partial definition). Read-only; the bearer gets `403 owner_only` |
| `GET /api/v1/workflows/{id}/versions` | Read | the workflow's stored versions, newest first: `{"items": [{"version", "hash", "base_version"?, "active", "sentence"?, "state"?, "card_id"?, "created_at"?}], "active_version"?}`. `hash` is the SHA-256 of the version's canonical definition; `base_version` the active version it was proposed on (absent for a first version); `state` and `card_id` those of the change card that proposed it (`pending`, `approved`, `refused`, `expired` or `withdrawn`; a pending card past its deadline reads `expired`), `created_at` the card's creation; `sentence` the version in one sentence (absent when the stored record does not read as a definition). Refused and expired proposals are listed: every proposal takes the next number. Metadata only, never a definition, so Read like `GET /api/v1/workflows/{id}` (the cards, also Read, already carry each proposed definition). `404 not_found` for an unknown workflow, including one only proposed and not yet approved |
| `POST /api/v1/workflows/{id}/rollback` | Owner | body exactly `{"version": <integer ≥ 1>}`: proposes the stored content of that version again as the next version, based on the active one, through the same validation, rights delta and change card as any modification. `200` with the pending change card (its `change.definition` is the old content, `change.base_definition` the active version, `change.version` the new number); nothing is active until the owner answers the card, and the card is withdrawn as `stale_base` if another version activates first. The same rollback asked again while its card is pending returns that card. `404 not_found` (workflow) or `404 unknown_version`; `409 already_active` when the version is the active one or has exactly its content; `422 invalid` with the diagnostics when the stored definition no longer validates (a persona, tool or model the host dropped since); `400 malformed` for any other body (unknown or duplicate field, version 0, negative, fractional or non-integer). Nothing is stored for a refusal. Needs the cookie, `X-Assistant-Request: 1` and an allowed `Origin`; the bearer gets `403 owner_only` |
| `GET /api/v1/admin` | Read | the administration state: `{"revision", "providers", "models", "agents", "layers", "default_agent", "last_change"?, "files_in_sync"}`. A provider is `{"id", "label"?, "base_url", "api_key_env"?, "header_names", "connect_timeout_ms", "request_timeout_ms", "catalog_format"?, "proxy", "enabled", "credential": "stored"\|"environment"\|"missing", "models"}`: never a key, never a header value, which is why a catalogue write states `headers` as a choice — omitted keeps the stored ones, `{}` clears them, a populated object replaces them — and never by accident. A write may also list `keep_headers`, the names of stored headers to keep beside the values in `headers` (a value stated in `headers` wins); every other stored header is dropped, a name with no stored value is refused (`unknown_kept_header`), and so is one header stated twice in two cases (`duplicate_header_name`). Moving `base_url` while a stored header value follows it needs `confirm_redirect`. A model is `{"alias", "provider", "model", "label"?, "api": "chat"\|"fim"\|"systemone", "context_window"?, "max_input_tokens"?, "max_message_tokens"?, "max_output_tokens"?, "supports_tools", "supports_parallel_tool_calls"?, "images"?, "thinking"?, "reasoning_history"?, "variants", "default_variant"?, "enabled", "provider_enabled", "used_by"}`. The screen edits these fields and the `variants`; keys of a variant it has no field for, and fields it did not touch, travel back verbatim, so a save round-trips a model completely. `files_in_sync: false` means `models.json` or `config.json` no longer hold what the stored document materialises to (a hand edit); the document stays authoritative and the next accepted write replaces that edit |
| `POST /api/v1/admin/catalogue` | Owner | body exactly `{"revision": <n>, "catalogue": {...}, "confirm_redirect"?, "confirm_import"?}`: replaces the whole catalogue document at the revision read. A connection with a usable credential (stored key or set environment variable) or a kept stored header cannot move to another `base_url`, name another `api_key_env`, or be added naming a set variable without `confirm_redirect: true`: it answers `409 redirect_unconfirmed` at `/providers/{id}/base_url` or `/api_key_env` and nothing is written or materialised. While the state reports an `import_problem`, a save replacing those files needs `confirm_import: true`, else `409 import_unconfirmed`. The document is closed and validated (a base URL is absolute http(s) with a host and no credentials in it, a model id is non-empty without whitespace, a model names a declared connection, no alias twice, a variant never sets a request key, a limit is within its bounds), and the host re-parses the materialised bytes with the runtime's own parser before writing either file, so a catalogue the runtime would refuse is never installed. A model's `images`, `context_window`, `max_input_tokens` and `max_output_tokens` reach a conversation already open on it at its next turn, never inside one; the rest is read by the next conversation. `200` with the whole fresh state; `409 settings_changed` when the revision moved (nothing written, no file touched); `422 invalid` with one diagnostic per problem at its JSON pointer; `400 malformed` for any other body (unknown or duplicate field, over 512 KiB, not a JSON object); `503 admin_unavailable` on a home served without the files it would write. An alias a role names cannot disappear without that reference being cleared first (`unknown_model` at its pointer), and a model a persona's definition names (an enabled chat model) or an enabled workflow version names as its decision model (an enabled systemone model) cannot be removed, disabled or switched to another API (`model_in_use` at `/models/{alias}`, naming what still runs on it). A document the runtime itself would refuse is `422` with `runtime_refused`. The two files are replaced together: put back when the database does not take the save, repaired from the database at the next start after an interruption. Needs the cookie, `X-Assistant-Request: 1` and an allowed `Origin` |
| `POST /api/v1/admin/assignments` | Owner | body exactly `{"revision": <n>, "assignments": {...}}`: replaces the role assignments (`default_agent`, `agents.<role>`, `layers.<layer>`, each `{"model", "variant"?}`, and `workflow_decision`?, an alias). Every alias must be enabled in the catalogue, a layer's alias must speak that layer's wire API (`instinct`, the permission decision layer, `systemone`; `reflex` `fim`), and `workflow_decision` must be a `systemone` model: it fills the `decide` steps of new workflow proposals that name no model, and stays in the database (never in `config.json`). The assignments are then checked with the session runtime's resolver: agent roles on a chat model with an offered variant, `default_agent` known to every persona (`422 runtime_refused` otherwise). Same statuses as the catalogue write, plus `wrong_api` when a chat model is assigned where a decision model is expected |
| `POST /api/v1/admin/providers/{id}/key` | Owner | body exactly `{"api_key"}`: stores one connection's key in the home's private `auth.json` (0600). Replacing the key of the same connection is a rotation and takes effect at once; moving a stored key to another address is a different decision and is consented to when the catalogue is saved (`confirm_redirect`), never here. `200` with `{"provider", "credential": "stored", "replaced"}`; `404 not_found` for an unknown connection; `400 key_refused` for a blank, over-long or control-character key. The key is never returned, logged or audited |
| `POST /api/v1/admin/providers/{id}/key/clear` | Owner | no body, or `{"api_key"}` to remove the key only while it is that one, else `409 key_changed`. `204` once the stored key is removed (the environment variable the connection names keeps working); `404 not_found` when none was stored |
| `GET /api/v1/admin/providers/{id}/models` | OwnerAct | `200 {"provider", "ok", "models": [{"id", "context_window"?, "max_output_tokens"?, "supports_tools", "effort_tiers", "declared"}]}`: what the connection really announces (`context_window` is read as `context_length`, `context_window`, `max_context_length`, `max_model_len`, `max_input_tokens` or `meta.n_ctx`, and absent when the provider states none), and whether the catalogue already names it. One request for the model list and nothing else; the key is used and never echoed. `404 not_found` for an unknown connection; `503 admin_host` when the connection cannot be read (the message names the reason, never the key or the upstream body). Needs `X-Assistant-Request: 1`, else `403 csrf`: it asks the provider and stores the list |
| `POST /api/v1/admin/providers/{id}/test` | Owner | `200 {"provider", "ok", "status"?, "models"?, "error"?, "reason"?, "elapsed_ms"}`: one connectivity probe. A failure has a `reason`: `no_key`, `unusable`, `unreachable`, `timeout`, `status` (the server answered `status`) or `not_a_list`, `too_large` (over 16 MB); `error` is its detail in English. Nothing is stored and no inference is billed |
| `POST /api/v1/admin/models/{alias}/decision-test` | Owner | no body: asks the saved decision model one fixed synthetic question with a known answer, through the call a real decision makes (10 s at most; the provider may bill it). `200 {"alias", "ok", "elapsed_ms", "reason"?}`, `elapsed_ms` 0 when nothing was sent, `reason` one of `unknown_alias`, `not_decision_model`, `disabled` (the model or its connection), `no_key`, `timeout`, `invalid_answer` (not the form of a decision), `wrong_answer` (well formed but not the known one, `unsure` included), `provider_unavailable` (unreachable or an error status). Never the provider's text, a key or a header. One test at a time: a second one answers `409 test_running`. URL-encode the alias |
| `GET /api/v1/admin/secrets` | Owner | `{"items": [{"name", "set_at"}], "state": "unlocked"\|"locked:key_missing"\|"locked:key_wrong"}`: the named secrets' names and set times (listable even while the vault is locked), never their values, and never `oidc_client_secret`, which only the identity provider's routes handle, and the vault's state |
| `PUT /api/v1/admin/secrets/{name}` | Owner | body `{"value"}` (1 to 4 096 bytes; name `[a-z0-9_]{1,40}`): `204` once the Telegram channel and the MCP servers use it, `200` with `{telegram_problem?, not_in_service?: [{persona, server, why, kept_former}]}` when some could not; `409 vault_locked` while the vault is locked; `400` naming the field, never echoing the value, and for `oidc_client_secret` naming Administration › Connexion |
| `DELETE /api/v1/admin/secrets/{name}` | Owner | `204` (or `200` as above), or `404`; `409 secret_in_use`, one diagnostic per user (`server`, `telegram` or `extension` as its code, `unreadable` for what could not be read to know), until sent again with `?confirm=true`: what named it goes out of service; `409 vault_locked` while the vault is locked; `400` for `oidc_client_secret`, as above |
| `GET /api/v1/admin/settings` | Owner | the Coordinator's `settings_draft` tool prepares changes of this and the other settings documents, and its sheet saves them by these same routes at the revision read; `{revision, applies, telegram: {quiet_start, quiet_end, notify_enabled, max_per_hour, web_url, digest_at} \| null, auto_tasks: {per_persona, total, per_hour}}` (`telegram` is `null` without `config/telegram.json`) |
| `POST /api/v1/admin/mcp-test` | Owner | `{id, url, headers?, token_header?, token?}`, `headers` being references to stored secrets: connects without saving, `200` with `{ok: true, tools: [{name, description, read_only}], holders: [{persona, tools, whole}], workflows}` (the server’s words cut at 120 characters; `holders` are the grants a save over this id withdraws) or `{ok: false, problem}` (`token_refused`, `oauth`, `unreachable`, `certificate`, `redirected`, `not_mcp`); a redirect to another origin is never followed |
| `POST /api/v1/admin/mcp-install` | Owner | the body of `mcp-test` plus `revision`, `persona`, `tools` and `replace`: tests again, then stores the token as a new secret, declares the server and grants `tools` to `persona`, all or nothing (a save cut by a stop is taken back at the next start). `201` with `{id, secret, not_in_service}`; `409 mcp_changed`, `409 mcp_exists` without `replace`, `422` with the `problem` code; `500 mcp_rolled_back` when it was taken back whole, `500 mcp_rights_withdrawn` when workflows, named in `errors[0].message`, lost their right on the way; an existing secret is never overwritten, nor a name a declaration or extension reads taken; every earlier grant of this id is withdrawn, except `tools` for `persona`, and the tool rights approved workflows hold on it are withdrawn |
| `GET /api/v1/admin/acp-agents` | Owner | `200` with `{revision, agents: [{id, name, command, folder, env, mode, enabled, tried?, failed?}]}`, the outside agents of `config/acp-agents.json`; `failed` (`{at, problem, detail}`) is there when the latest test of the same command, folder and environment failed (kept in `config/acp-failed-tries.json`, the revision unchanged); `409 acp_unreadable` when the file is damaged, which is then never rewritten |
| `POST /api/v1/admin/acp-agents` | Owner | `{revision, agent: {id, name, command, folder, env?, mode?, enabled?}}`: saves, starts nothing; `201` with the list. `command` is program and arguments (an absolute path or a name in Bosco's `PATH`), `env` values are `{env:NAME}` or `{secret:NAME}`, `mode` is `bypass` (default), `own` or a mode the agent announced (checked only after a test that read its modes: not before one, nor while it asks to be signed in). `tried` is what the last successful test of the same command, folder and environment answered. `400 acp_invalid` with the reason as `errors[0].message` (`id`, `name`, `mode`, `command`, `program`, `reference_in_command`, `token`, `folder`, `folder_missing`, `env_name`, `loader_name`, `env_value`, `too_many`), `409 acp_changed`, `409 acp_exists`, `409 acp_linked` |
| `PUT /api/v1/admin/acp-agents/{id}` | Owner | the body of POST replaces that agent; `200` with the list |
| `PATCH /api/v1/admin/acp-agents/{id}` | Owner | `{revision, enabled}`; `200` with the list |
| `DELETE /api/v1/admin/acp-agents/{id}` | Owner | `{revision}`; `200` with the list |
| `POST /api/v1/admin/acp-agents-test` | Owner | `{command, folder, env?}`: starts that agent, asks what it is and stops it (30 s at most for its answer, plus the time to stop it; one test at a time, `409 acp_busy`; a request given up stops the process). `200` with `{ok: true, path, tried: {agent, version, modes, bypass, sign_in_needed, at}}` or `{ok: false, problem, detail}` (`not_found`, `folder_missing`, `env_missing`, `no_answer`, `not_acp`; `detail` is bounded and redacted); `409 secret_missing`, `409 vault_locked` (both kept as `failed` too) |
| `GET /api/v1/admin/mcp` | Owner | `200` with `{revision, applies: "next_message", servers}`; HTTP origins only (never the path or query), a local command's whole argv (may contain confidential arguments), header and environment names with `set` markers |
| `POST /api/v1/admin/mcp` | Owner | `{revision, id, type?, url?, headers?, command?, env?, startup_timeout_ms?, call_timeout_ms?, enabled?, confirm_command?}` creates an HTTP or stdio server; `201` with the list |
| `PUT /api/v1/admin/mcp/{id}` | Owner | the editable fields of POST, plus `remove_headers`, `remove_env` (lists of names), `confirm_origin` and `confirm_in_use`; the transport and id cannot change, omitted fields and references are kept, a `null` timeout goes back to the default; `200` with the list |
| `PATCH /api/v1/admin/mcp/{id}` | Owner | `{revision, enabled, confirm_in_use?, confirm_command?}`, nothing else, enables or disables a server; `200` with the list |
| `DELETE /api/v1/admin/mcp/{id}` | Owner | `{revision, confirm_in_use?}` removes a server; `200` with the list |
| `PUT /api/v1/admin/settings` | Owner | the same document with the revision read: written atomically to `telegram.json` and `bosco.json`, other fields kept; `applies`, when sent back, is ignored; `409 settings_changed` on a moved revision; `400 invalid` with one diagnostic per bad field; the two files are replaced together or not at all; answers `applies: "now"`: cards follow the new quiet hours, the Telegram channel is replaced and the next look at the board counts with the new limits |
| `GET /api/v1/admin/backups` | Owner | `{directory, vault_key_file, vault_key_credential, not_included: [{kind, path}], backups: [{name, automatic, created_at, size_bytes, complete, restore_command, not_included}], automatic: {revision, enabled, at, keep, running, next, last_success, last_failure: {at, reason, message} \| null} \| null}` (`kind`: `persona_root`, a folder outside `persona_roots`; `link`; `definition`, unreadable so its folder is unknown), newest first: the backups written from the page and the nightly ones (`automatic`), in `<home>/backups` (or `<data directory>-backups` beside the per-user data). `503 backups_unavailable` on a host without its directories; `409 backup_location` when the backup folder is a link or inside a copied folder |
| `PUT /api/v1/admin/backups` | Owner | `{revision, enabled, at, keep}`: the nightly backups, `at` `HH:MM` in the owner's zone (`03:00`), `keep` 1 to 30 (7), on by default; written in `bosco.json` (no `backups` key while all are at their default), followed without a restart; answers the `automatic` object of the `GET`, where `next` is `null` while they are off, `last_failure` stays after a success and `reason` is `insufficient_space`, `backup_location`, `interrupted` or `failed`; that object is `null` while `bosco.json` cannot be read. `409 settings_changed` on a moved revision; `400 invalid` naming `/at` or `/keep` |
| `POST /api/v1/admin/backups` | Owner | writes one backup as `bosco backup` does, folders 0700 and files 0600, or 0700 when their owner may run them: `201` with the entry; `409 backup_running` while one, nightly included, is written or deleted; `409 backup_location` when the backup folder lies inside a copied folder or is a link; `507 insufficient_space` without room for what is copied plus 64 MiB |
| `DELETE /api/v1/admin/backups/{name}` | Owner | `204`; `404` for no backup of the page by that name; `409 backup_running` or `backup_location`. The manifest is removed first |
| `GET /api/v1/admin/devices` | Owner | `{devices: [{id, name, paired_at, last_used_at, expires_at, current, opened_with, opened_from, last_from}], pending_links: [{id, expires_in_seconds}]}`: the paired browsers, the caller's first (`current`), then the most recently paired, and the pairing links not used yet, the command line's included. `id` is made for this list: neither the cookie's secret nor its stored hash. `name` is made of known words found in the browser's `User-Agent` when it paired (`Chrome sur Android`), never its own text; `null` when none is found or for a browser paired by 0.10.1 or earlier. `last_used_at` is written at most once every five minutes. `opened_with` is `terminal_link`, `browser_link`, `password` or `oidc`, `null` for a session opened by 0.11.0 or earlier. `opened_from` is the IP address the browser was opened from and `last_from` the one last seen, written with `last_used_at`; behind a trusted proxy they are the browser's, and both are `null` for a session opened by 0.11.0 or earlier |
| `POST /api/v1/admin/devices/links` | Owner | mints a pairing code, body ignored: `201` with `{id, code, expires_in_seconds}`, the only answer holding the code (see Pairing); at most 16 are pending with the command line's: links made by browsers are dropped first, oldest first, and never one the command line printed; `409 too_many_links` when those hold all 16. The link stops working when the browser that made it signs out, is disconnected, expires or is dropped beyond 64 paired browsers |
| `DELETE /api/v1/admin/devices/links/{id}` | Owner | cancels a pending link: `204`; `404` once used, expired or cancelled |
| `DELETE /api/v1/admin/devices/{id}` | Owner | disconnects one browser and cancels the links it minted: `204` (what it already had in progress may finish, see Pairing); `404`; `409 current_device` for the caller's own, which uses `/api/v1/logout` |
| `POST /api/v1/admin/devices/disconnect-others` | Owner | disconnects every browser but the caller's and cancels every pending link, the command line's included: `{disconnected, links_cancelled}` |
| `GET /api/v1/admin/sign-in` | Owner | `{password: {on, allowed_here, current_password_needed, replace_seconds_left}, oidc: {configured, linked, issuer, client_id, name, problem, allowed_here, callback}}`: whether the password is on, whether one may travel the way this request came (see Password), whether this browser must give the current one to change it or turn it off, and the seconds a browser opened by a link of the command line may still do so without it (`null` otherwise). `oidc` is the identity provider's part: its settings, whether the owner's identity is linked, why it signs nobody in all the same (`problem`, as in health), and the exact callback address to register. The e-mail, the client's secret and the linked identity are never returned |
| `PUT /api/v1/admin/sign-in/password` | Owner | body `{"email"?, "password", "current_password"?}`, turns the password on or changes it; without `email` the known one is kept. `200 {disconnected, links_cancelled}`: both 0 when it was off, else every other browser and every pending link. `422 invalid` at `/email` (`email`), `/password` (`too_short` under 12 characters, `too_long` over 1,024 bytes) or `/current_password` (`required`, also when the terminal's right ended meanwhile); `403 wrong_current_password`; `409 plain_http`; `409 account_changed` when it changed meanwhile; `400`, `429` and `503` as for signing in |
| `POST /api/v1/admin/sign-in/password/off` | Owner | body `{"current_password"?}`, erases the e-mail and the password; connected browsers stay. `204`; `404 not_found` when it is off; the refusals of the row above, `409 plain_http` only where the current password is needed |
| `PUT /api/v1/admin/sign-in/oidc` | Owner | body `{"issuer", "client_id", "client_secret"?, "name"?, "current_password"?}`; `204`. Opens nothing by itself. Without `client_secret` the known one is kept, for the same issuer and client only; another issuer or client drops the linked identity. `422 invalid` at `/issuer` (`address`, `plain_http`), `/client_id` or `/client_secret` (`required`, `too_long`), `/name` (`name`, over 40 characters) or `/current_password`; `409 vault_locked` or `vault_error`; `409 plain_http`, `409 account_changed`, `403 wrong_current_password`, `429` and `503` as for the password |
| `POST /api/v1/admin/sign-in/oidc/check` | Owner | body `{"issuer"}`; `200 {problem, detail}`, both `null` for a provider that can be used, else `address`, `plain_http`, `unreachable`, `certificate`, `not_a_provider` or `issuer_differs` with a technical detail. Saves nothing |
| `POST /api/v1/admin/sign-in/oidc/link` | Owner | body `{"current_password"?}`; starts linking the identity the owner signs in with, in place of the one linked: `200 {location}` as for signing in. Linking another identity disconnects the other browsers and cancels the pending links. `404 not_found` without settings; `409 vault_locked`, `vault_error` or `secret_missing`; `502` as for signing in; the refusals of the row above |
| `POST /api/v1/admin/sign-in/oidc/off` | Owner | body `{"current_password"?}`; erases the settings, the linked identity and the secret; connected browsers stay. `200 {secret_left}`, `true` when the locked vault kept the secret; `404 not_found` without settings; the refusals of turning the password off |
| `GET /api/v1/admin/conversations` | Owner | the settings of `config/config.json` each conversation reads: `{revision, review, compaction_writer, chunk_tokens, defaults: {review, compaction_writer, chunk_tokens}, set: [name], chunk_tokens_min, problems: [diagnostic], metacognition_assigned, applies: "next_message"}`; `409 config_unreadable` for a file that is not a JSON object |
| `PUT /api/v1/admin/conversations` | Owner | `{revision, review, compaction_writer, chunk_tokens, confirm_review}`: `review` `off`, `shadow` or `on`; `compaction_writer` `metacognition` or `session`; `chunk_tokens` at least 20000 (`chunk_tokens_min`; a lower value the file already holds is kept when sent back unchanged); `null` removes the key (the default). Written atomically under `config.json.lock`, every other key kept; `200` with the state; `400 invalid` naming the field; `409 settings_changed` on a moved revision; `409 confirmation_required` when the review changes to `off` or `on` without `confirm_review`. Applies to new conversations and, from their next message, to open ones |
| `GET /api/v1/admin/public-access` | Owner | `{revision, public_origin, trusted_proxies, problem, running: {public_origin, trusted_proxies}, from_command, listen, direct_origins, restart_needed, applies: "restart"}`: the public address (`null` without one) and the trusted proxies as saved, and those the host runs with. `from_command` lists the settings the command line gives (`public_origin`, `trusted_proxies`), which win over the saved ones; `direct_origins` the origins the page may be open at without a public address; `problem` why a value edited by hand cannot be used |
| `PUT /api/v1/admin/public-access` | Owner | `{revision, public_origin, trusted_proxies}`: written in `bosco.json`, normalised, other keys kept, read at the next start; `null` and `[]` remove them. Answers the document of the `GET`. `400 invalid` naming `/public_origin` or `/trusted_proxies/<index>`; `409 settings_changed` on a moved revision |
| `GET /api/v1/admin/timezone` | Owner | `{revision, timezone, zones: [{name, offset_minutes}], differing: [{id, timezone}]}`: the owner's zone (`Europe/Paris` while never chosen), every name a schedule accepts with its offset now, and the enabled workflows whose schedule is written in another zone |
| `PUT /api/v1/admin/timezone` | Owner | `{revision, timezone}`: written in `bosco.json`, other keys kept, applied at once; answers the document of the `GET`. `409 settings_changed` on a moved revision; `400 invalid` naming `/timezone` |
| `GET /api/v1/admin/retention` | Owner | `{revision, enabled, days, last_purge: {at, runs} \| null, erased_runs, suspended: {since, trusted_at, clock_at} \| null}`: how long the detail of finished runs is kept (30 days, on, `revision` 0 while never saved), the last completed purge and the runs erased since the home exists. `suspended` is set while the machine's date cannot be believed and nothing is erased: the date it gave then, the last date known to be right, and its date now |
| `POST /api/v1/admin/retention/resume` | Owner | `{"clock_at"}`, the `suspended.clock_at` the owner saw: he says it is right and the purge resumes at once; answers the document of the `GET`. `409 clock_moved` when the clock is more than an hour from it by now, nothing changed; `400 malformed` |
| `PUT /api/v1/admin/retention` | Owner | `{revision, enabled, days, confirmed_runs?}` at the revision read, `days` 1 to 3650: stored in `engine.db`, applied at once; answers the document of the `GET`. When it erases sooner than before (shorter, or turned on again) and would erase more runs at once than `confirmed_runs`: `409 retention_unconfirmed` with their number as the diagnostic's message, nothing saved. The number is a snapshot: a run reaching the age before the purge starts is erased too. `409 settings_changed` on a moved revision; `400 invalid` naming `/days`; `400 malformed` |
| `GET /api/v1/admin/telegram` | Owner | `{revision, configured, problem, enabled, owner_user_id, chat_id, forum: {chat_id, topics: [{topic, persona}]} \| null, token: {source: "credential"\|"environment"\|"secret"\|"none", editable, stored, vault, problem}, channel_running, start_problem, personas: [id]}`: never the bot token; `start_problem` is why the channel did not start; `problem` is why the file on disk is refused; `503 telegram_unavailable` on a host built without the channel |
| `PUT /api/v1/admin/telegram` | Owner | `{revision, enabled, owner_user_id, chat_id, forum}`: creates or edits `config/telegram.json`, checked as at start, written atomically and owner-only, its other fields kept; `200` with the state, the channel already started, replaced or stopped to match it (a token Telegram refuses leaves the file saved, the former channel running and `start_problem` saying why); `400 invalid` naming the field (a topic naming a persona this host does not run included); `409 settings_changed` on a moved revision; `409 telegram_file_invalid` when the file on disk is one the loader refuses, which is left as it is |
| `PUT /api/v1/admin/telegram/token` | Owner | `{token}` (letters, digits, `:`, `_`, `-`, at most 200): stored as the secret `telegram_bot_token`; `200` with the state; `409 token_overridden` when the credential or the variable gives the token; `409 vault_locked`; `400 invalid`, never echoing it; `409 secret_in_use` while an MCP server or an extension names a stored token, until sent with `?confirm=true`; `not_in_service` lists the servers that could not take the change |
| `DELETE /api/v1/admin/telegram/token` | Owner | forgets the stored secret: `200` with the state, `404` when none is stored, `409 vault_locked`; `409 secret_in_use` while an MCP server or an extension names a stored token, until sent with `?confirm=true`; `not_in_service` lists the servers that could not take the change |
| `POST /api/v1/admin/telegram/test` | Owner | `getMe`, no message sent: `{ok, bot?, reason?}`, `reason` one of `no_token`, `token_unreadable`, `unauthorized`, `conflict`, `rate_limited`, `unreachable`, `refused` |
| `POST /api/v1/admin/telegram/detect` | Owner | who wrote to the bot, body empty or `{code}` (1 to 12 letters and digits): `{ok, reason?, candidates: [{user_id, name, username, chat_id, chat_type, chat_title, topic, sent_code}]}` from one `getUpdates` without offset (nothing confirmed, no text returned, nothing saved; `sent_code` marks a private chat that sent exactly the code; relayed messages are ignored; names are stripped of control and format characters and cut at 64); `409 channel_running` while this process polls |
| `GET /api/v1/admin/update` | OwnerAct | `{current, channel, latest, available, checked_at, error}`: `channel` is `{"state": "enabled"}` or `{"state": "disabled", "reason", "detail", "command"?}` with `reason` `dev_build` (a build outside the release workflow), `nix_package` (built by the Nix package, which NixOS updates; `current` is then the version the package was made from, not `dev`), `no_release_key` (`release.pub` is the placeholder), `not_under_service` (not running under `bosco.service`: install and restart by hand) or `service_outdated` (the unit does not start `<home>/bin/current/bosco`; `command` is the one-time reinstall). Only an enabled channel asks the GitHub Releases API: `latest` is `{version, notes, published_at, size}` of the newest stable release strictly newer than `current` with an archive and its `.minisig` for this target, `available` whether there is one. Answers are kept six hours (a failure five minutes, reported in `error`, never fatal); a `refresh=1` query parameter (among others) asks again. The API and the downloads are HTTPS only. Needs `X-Assistant-Request: 1`, else `403 csrf`: it may ask the releases API |
| `POST /api/v1/admin/update/install` | Owner | body exactly `{"version"}`, the release offered: `202` with the first status (`{"step": "download", "version", "from"}`) once the detached helper runs in its own transient user unit `bosco-update`; `409 update_unavailable` when the channel is disabled, `409 update_not_offered` for any other version, `409 update_running` while the helper unit `bosco-update` is active (installs are serialised, and a refused start never overwrites a running helper's status), `503 update_launch_failed` (with the reason, recorded as `failed`) when the helper cannot start |
| `GET /api/v1/admin/update/status` | Owner | `{"step": "idle"}`, or `{step, version, from, updated_at, failed_step?, reason?, restored?}` with `step` one of `download`, `signature`, `install`, `restart`, `health`, `done`, `failed`; for `failed`, `restored` is `{pointer, database, previous_running}` (what the rollback put back) and `pointer` where `bin/current` really points; `stale: true` marks an in-progress step whose helper unit is no longer active (the install is offered again). A host that starts on such a status records it as `failed` with `reason` `interrupted: …`. Read from `data/update/status.json` (folder 0700), so the restarted host serves it too |
| `GET /api/v1/admin/restart` | Owner | `{instance, available, why?, detail?, waiting, turns: [{persona, name, state: "working"\|"waiting_for_you"}]}`: what a restart would interrupt. `instance` changes with each process. `why` is `unsupported`, `platform`, `program_missing` or `next_start` (the saved settings would stop the next start, `detail` saying why) |
| `POST /api/v1/admin/restart` | Owner | `{"when": "now"\|"idle"}`; `202` with the same body: the server stops as for a signal and the process runs its own command again, now or once no persona is working. `200` with `available: false` when it cannot, and it goes on. `400 malformed` |
| `DELETE /api/v1/admin/restart` | Owner | empty body; `200`: no longer restarts at the end of the turns under way |
| `GET /api/v1/admin/rights` | Owner | `{rules_available, rules, workflows, agent_tools, extensions}`, the rights granted beyond the personas' definitions. `rules`: the saved **allow** rules in effect, each `{id, action, pattern, scope: "everyone"\|"folder"\|"agent"\|"persona_folder", folder?, personas, origin: "always"\|"manual"\|"flow", created_at, last_used_at?, affects}`, `affects` naming the active workflows whose tool step the rule may let run, and `covered_by` the ids of the other listed rules whose action pattern also matches (`GLOB`, as a call is matched); `last_used_at` is read from the recorded decisions, which are deleted with their conversation. Deny and ask rules are restrictions and are not listed. `rules_available` is `false` on a host serving no conversation. `workflows`: each right of an approved workflow version, `{workflow, persona?, state, version, kind: "tool"\|"execute", target, approved_at?, steps?, pinned, unfinished_runs, withdrawn_at?}`, `target` being `<server>/<tool>` for an MCP tool, `native:<tool>` for a native one, or the allowed persona. An execute right also carries `callers`, `[{workflow, call_steps, agent_steps}]`: that persona's other workflows calling this one that may still run (enabled, or retired with a run not finished). `agent_tools`: `[{workflow, persona?, state, version, active, approved_at?, step, tools}]`, the tools of every agent step of the active version or of a run not finished; they have no grant and cannot be withdrawn. `GET /api/v1/runs/{id}` adds `right_withdrawn`, the step a run was refused at for a withdrawn right. `extensions`: the buttons of extensions the owner let send without asking, `{id, extension_id, title, button, target, granted_at}`. `503 unavailable` when either list cannot be read; the bearer gets `403 owner_only` |
| `DELETE /api/v1/admin/rights/rules/{id}` | Owner | revokes one saved allow rule; the next call is judged without it, with no restart. `204`; `404 not_found` (no such rule in effect); `409 not_a_grant` (a deny or ask rule: removing it would widen); `503 conversations_unavailable` or `unavailable` |
| `DELETE /api/v1/admin/rights/extensions/{id}` | Owner | takes back one « Ne plus demander »: the button asks again, a press under way included. `204`; `404 not_found`; `503 unavailable` |
| `POST /api/v1/admin/rights/workflows/{id}/withdraw` | Owner | body exactly `{"kind": "tool"\|"execute", "target"}`: withdraws the right on every version of the workflow, journals the decision in `change_log` (`entity_type` `grant`) and applies at the next call: a tool step fails its run as `revoked` with nothing sent, a persona's call is refused. A later version or a rollback is activated with the right still withdrawn unless the owner approved a card naming it: a pending change card's `change.withdrawn_rights` is `[{kind, target, withdrawn_at}]`, computed when it is read, and `POST /api/v1/cards/{id}/answer` takes them back as `restores`; an approval whose `restores` differs from what is withdrawn then is `409 card_changed` with nothing written, and an approval that matches grants the activated version and journals `restored`. A call already sent is not undone. `204`; `400 malformed`; `404 not_found` (no such right held); `503 unavailable` |
| `GET /api/v1/admin/models/usage?alias=gateway/id` | Read | `200 {"alias", "roles", "personas", "workflows", "conversations"}`: everything that names that alias right now, so a removal can be refused with a reason. The alias travels as a query parameter because it holds slashes |
| `POST /api/v1/admin/models/{alias}/replace-preview` | Owner | With `{"to":"gateway/model","variant":null}`, checks the owner's choice without writing. Returns the source alias's usage and `not_changed`; past one-shot workflows are listed there with reason `one_shot_past`. URL-encode the source alias. Unknown, disabled or incompatible destinations return 422 |
| `POST /api/v1/admin/models/{alias}/replace` | Owner | Body `{"to":"gateway/model","variant":null,"revision":1}`. Saves assignments and persona models together, then proposes new workflow versions without activating them. Returns `{revision,changed,card_ids,not_changed,undo_token}`. A stale revision returns `409 settings_changed`; an incompatible model returns 422 with diagnostic `wrong_api`; replacing a model by itself returns 422 `same_model` with nothing written; a persona definition the editor refuses (unreadable or invalid with the new model) returns 422 with diagnostic `persona_refused` naming the persona, and nothing is written. A workflow listed under `changed.workflows` has a pending card in `card_ids`; one whose proposal was refused or that cannot be changed is listed only under `not_changed`. |
| `POST /api/v1/admin/models/replace/{token}/undo` | Owner | Restores the changed assignments and persona files and withdraws pending cards created by this replacement. Returns `{revision,withdrawn_card_ids,failed_card_ids}`: the token is spent once the restore is committed, and a card that could not be withdrawn is named under `failed_card_ids` (the owner can still refuse it). An intervening edit to an affected assignment or persona file returns `409 replacement_changed` with diagnostics; a previous model that has left the catalogue returns 422 `invalid` and nothing is restored (the token stays usable until it expires). Tokens are single-use, held in memory, and expire after ten minutes or on restart; unknown or expired tokens return 404. |
| `GET /api/v1/runs?workflow=&state=&cursor=&limit=` | Read | a page of runs; a run still `running` whose claim expired more than 5 minutes ago (nobody is working on it) carries `stalled: true`; a run whose detail the retention setting erased carries `detail_erased_at` |
| `GET /api/v1/runs/{id}` | Read | one run with its path, outputs and effects. With `detail_erased_at`, its step results are gone, not absent: the path keeps steps, durations and token counts without decisions or failure codes, and the outputs and effect states are whole. A `path` entry carries `nothing_found: true` for a list to choose from that was empty: nothing was asked |
| `GET /api/v1/runs/{id}/cancellation` | Owner | what cancelling the run would act on: `{state, cancel_requested, sentences, refusal}`. `sentences` says whether it ends at once or after its current step, and names its pending questions, the run it called, the run that called it and the tasks it created; `refusal` is `run_finished` for a run that has ended, else `null`. `404` unknown run; `503 unavailable` |
| `POST /api/v1/runs/{id}/cancel` | Owner | no body, or `{}`: `200 {state, cancel_requested}`. A run no worker holds (`held`, `queued`, `waiting`, or `running` with an expired claim) is `cancelled` at once: its pending questions are withdrawn, the run it called is asked to stop, and the run that called it fails at its call step as for any cancelled child. A run being executed answers `cancel_requested: true` and ends at its next step boundary; a call already sent is not cut. A run whose outside call has no recorded outcome is only asked to stop: if the outcome stays unknown it ends `stopped` or `failed` with its `effect_recovery` incident, never `cancelled`. Asking again changes nothing. It works whatever holds the workflow (paused, retired, `invalid`, persona paused), counts as no failure and leaves the run's tasks as they are. `409 run_finished` with nothing written; `400 malformed`; `404`; `503 unavailable`. Journalled in `change_log` (`entity_type` `run`) |
| `POST /api/v1/events` | Source | one data-free `webhook.wake@1` of the home's webhook source (README, Webhook wake): body exactly `{"id", "kind", "occurred", "payload": {}}`, `id` 1 to 128 visible ASCII characters, `kind` `webhook.wake@1`, `occurred` RFC 3339 in at most 64 characters, `payload` the empty object, no `evidence` and no other field; at most 1 KiB, `Content-Type: application/json` (a `charset=utf-8` parameter allowed, no content encoding). `202 {"admission_id", "duplicate"}`: the event is stored with its run (also when the same event is sent again: `duplicate` is then true and the id is the first admission's, nothing new); `409 conflict` for other content under an id already admitted, recorded; `422 invalid_event` for a well-formed envelope that is not a data-free wake, one diagnostic per reason; `400 malformed` for another body, an unknown field, or an id or a time out of bounds; `415 unsupported_media_type`; `413 too_large`; `401 unauthenticated` for no usable credential, which is also a stopped or replaced source, a workflow not approved yet and a retired workflow; `404 not_found` when no source is provisioned, or on a listener that is not loopback-only without a public origin; `503 unavailable` with `Retry-After` when the admission boundary refuses for now. The run is driven outside the request, so `202` never says it finished |
| `GET /api/v1/apps` | Owner | the owner's bar of pages, `{revision, items, looks, damaged?}`, kept in `data/apps.json` for all his devices. An item is `{page}` or `{folder, name, pages}`; a page is its address without `#page/`; `looks` is `{<page or folder>: {icon?, color?}}`, what he chose over the manifest's proposal. A page that is not there keeps its line. `damaged: true`: the file cannot be read, this is the default bar |
| `PUT /api/v1/apps` | Owner | `{revision, items, looks}`: the new bar. `409 apps_changed` when it moved since that `revision`, nothing written; `400 invalid` for a page or folder named twice, a folder name that is not 1 to 40 characters or an unknown icon or colour. Unknown fields are `400 malformed`; a page and a folder never share a name. A damaged file, or one over 1 MiB, is kept as `apps.json.damaged` when it is replaced |
| `POST /api/v1/workflows/{id}/run` | Owner | starts a scheduled workflow in service before its hour, under the same limits; `200` `{run_id, already}`, `already` when an earlier press stands for this one (a second press within 10 s, or a run started by hand that has not ended); the run carries `by_hand`; the next occurrence is unchanged. `404`; `409` `not_scheduled`, `not_in_service`, `paused`, `persona_paused` or `runs_per_day_reached` with nothing written |
| `GET /api/v1/apps/badges` | Owner | `{badges: {<page>: n}}` for the pages whose view returned `new` at one of its readings: how many of its keys he had not seen. Only those are run again: with a rhythm by it, without only when the data changed; a failed reading waits at least 15 minutes. Devices asking together share one reading. No model is called |
| `POST /api/v1/apps/seen` | Owner | `{page, keys, install}`: the keys a page showed when he opened it, kept in `data/apps-seen.json`; `204`. `install` is the one its view gave: keys of an extension removed or installed again since are dropped |
| `GET /api/v1/extensions` | Owner | `{items: [{id, title, state, version?, reason?, card_id?, views?: [{name, title, place, icon?, color?}], meetings?: [{name, title, when, model?, paused, running, next_at?, last_at?, published_at?, trouble?, waiting}], drops?: [{name, label, description, fields}]}]}`; `state` is `active`, `suspended` (with its `reason`) or `proposed`; `place` is `bar` or `today`; `meetings` are its rendez-vous: `when` in French, `trouble` in the owner's words, `waiting` the collections kept for a next run; `drops` are its tools that take a file `written` moves each time something is written in its data, for one a workflow may write in. |
| `GET /api/v1/extensions/{id}` | Owner | `{item, abilities, tables: [[name, rows]], versions: [{version, hash, sentence, state, at, active}], copies}`; `404` |
| `POST /api/v1/extensions/{id}/view` | Owner | `{view, with?, again?}`: the view with these inputs, `{version, display?, data?, at?, error?, install?, new?}`; `data` is what a view with a page of its own gives it (256 KiB of JSON at most); `new` is at most 200 keys of 1 to 80 characters, one per thing the program calls new. A view with a rhythm is computed again when it is older, when the data changed or with `again: true`. When a reading fails, `error` says why and `display` is the last good one, made at `at`. No `display` and no `error`: nothing to show. Writes nothing in its data |
| `POST /api/v1/extensions/{id}/press` | Owner | `{tool, with?, version, call, agree?}`: calls a tool; `{said}`, `{display}`, `{ask}` or `{warn}`. When the press sent something that was answered, `said` or `display` comes with `sent`, Bosco’s own sentence, apart from the extension’s answer. `{ask: {id, extension, button, target, fields: [{name, value, data?}], changed?}}`: the program reached a tool that may act, or `send`; nothing left and nothing was kept. For `send`, `target` is « l’adresse METHOD url » and `ask.request` is `{covers, secrets: [{header, secret, before, after}]}` (`before` and `after`: the fixed text around the secret; an agreement holds for the header values as they were, a secret changed since asks again): the declared `METHOD url` a standing word would cover, and the headers carrying a secret, never its value. What `send` and `fetch` give back to a program has each of these secrets replaced by `[secret]`, plain, percent-encoded, escaped or in base64. Sent again with `agree: {question: id, send, never?}` under the same `call`, it runs with the same inputs and the same `now()`; `send: false` drops the question (`{said: ""}`). A question serves once, for 15 minutes, in memory only; if what would leave is not byte for byte what was asked, `{ask}` again with `changed`. An answer whose `question` is not the one waiting (answered, expired, restarted, or empty to ask what became of a press) never sends: it answers from the record, or with a new `{ask}`, whatever the standing words say. `never` with `send` records the standing word for this button, tool declaration and version, once the tool answered. One press sends at most one acting call, written down in `engine.db` before it leaves, in a record that is never dropped (its content is, after 100 later presses); `{warn}` is Bosco’s sentence when its outcome is unknown, an error, or done but the data not kept, and the same `call` answers it again without sending. `version` is the one the page showed: another one in service refuses the press (« La page a changé »). `call` (8 to 64 characters) names this press: sent again, it answers the same and is done once. For that, the data keeps a digest of what was sent and the answer as it is, which may hold text of an imported file. A file input takes only the token of `POST /api/v1/extension-files`. The files given to one call are at most 10 MB together, texts included, each input counted. A tool call of the program hands over at most four files and 10 MB, a file named twice counted twice. A file that is no text is refused in one sentence when no tool of the extension receives files, when the tool is not granted, or when it does not answer |
| `POST /api/v1/extension-files?name=` | Owner | one file as the raw body: `{token}`, kept in memory until one press runs with it, once: a press refused before its program runs leaves it (the last 20, and 40 MB together, counting every file, text or not, by its bytes as received; the oldest go first). A text is at most 3 MiB and reaches the program as `{name, text}`; any other file is at most 10 MB and reaches it as `{name, size, type, ref}`, without text: only an MCP tool that reads it is handed its bytes. A press refuses it when the extension declares no such tool |
| `POST /api/v1/extensions/{id}/back`, `.../removal` | Owner | `{version}`, or no body: `201 {card_id}`, a card that asks to return to an approved version or to take the extension away. Nothing changes before it is answered |
| `POST /api/v1/extensions/{id}/meeting` | Owner | `{name, action}`: `run` starts a rendez-vous now and returns before it ends (`422` when one of that name is already running), `pause` and `resume` stop and restart its clock; nothing missed during a pause runs; `run` of a paused one publishes and writes no message; `204` |
| `POST /api/v1/extensions/{id}/messages` | Owner | `{silenced}`: stops the messages of its rendez-vous, or takes them again; they run either way; `204`. `GET` of the extension gives `silenced` when one of them may write |
| `POST /api/v1/extensions/{id}/retry` | Owner | no body; `204` when a suspended extension passes its checks again and is back in service |
| `GET /api/v1/extensions/{id}/export`, `.../export/{table}` | Owner | its data as one SQLite file, or a table as CSV (UTF-8, semicolons, decimal commas) |
| `GET /api/v1/extensions-aside` | Owner | `{items: [{folder, id, title, version?, at, size, tables: [[name, rows]], state, reason?, back?}]}`: data set aside by removals and returns, newest first. `title` and `version` are those the data came from, the id and nothing when Bosco did not record them. A folder or file that is a link is never listed or opened. `at` is the owner's local time without offset; `state` is `active`, `suspended` or `none`; `back` is the version to propose again when none is in service |
| `GET /api/v1/extensions-aside/{folder}/export`, `.../export/{table}` | Owner | that data as one SQLite file, or a table as CSV |
| `POST /api/v1/extensions-aside/{folder}/erase` | Owner | no body; `204`, erased for good |
| `POST /api/v1/extensions-aside/{folder}/restore` | Owner | no body: `201 {card_id}`, a card that puts that data in place of the present one, which is then set aside. `422` without an extension of that id in service, or for a later or different shape. The card has `restores: true`, says where the data comes from and whether the program could send it outside; its approval is refused if either data, or what waits for a rendez-vous, changed |
| `POST /api/v1/extensions/{id}/page` | Owner | `{view, version}`: `{address}`, which serves the extension's own page once, within 30 s, to this browser session. Refused for another version than the one in service and for a view without a page |
| `GET /api/v1/extension-page/{token}` | Owner | that page, under its own `Content-Security-Policy` (no request of any kind, sandboxed to scripts). `404` once used, expired or asked by another session |
| `GET /api/v1/extension-media/{key}` | Owner | a picture an extension named, fetched by Bosco the first time, within the addresses of the version that showed it, redirects included; one from elsewhere has the name `media:withheld` and is never fetched; PNG, JPEG, WebP, GIF or AVIF |
| (extensions) | — | a refusal of the routes above is `422 extension_refused`, its diagnostic's `message` written for the owner |
| `GET /api/v1/sources/webhook` | Read | the home's webhook source: `{"status", "configured", "listener_eligible", "accepting", "webhook"?}`. `status` is `unprovisioned` (no source: the event route answers `404`), `stopped`, `awaiting_approval` (no approval at this generation: `401`), `workflow_retired` (the owner retired the target workflow: `401`, as for a stopped source), `listener_ineligible` (this server listens beyond loopback or behind a public origin: `404`) or `accepting`; `webhook`, absent when none is provisioned, is `{"source": "webhook", "kind": "webhook.wake@1", "generation", "workflow", "state": "active"\|"stopped", "approved", "events"}` (`events`: admitted from every generation). Never the token or its verifier |
| `POST /api/v1/sources/webhook` | Owner | `{workflow}` creates the home's webhook source for a new workflow; `{workflow, replace: true, generation}` gives it a new token at the next generation, for another new workflow, which needs its own approval. `201 {token, generation, workflow, path: "/api/v1/events"}`: the only answer that ever holds the token; engine.db keeps its SHA-256. `409 webhook_exists`, `409 workflow_exists`, `409 generation_changed`; `404 not_found` when there is nothing to replace; `400 invalid` for a workflow id that is not 1 to 128 visible ASCII characters |
| `POST /api/v1/sources/webhook/stop` | Owner | body `{"generation": n}` exactly, the generation the owner saw: no event is admitted and no duplicate acknowledged from then on, and a restart never undoes it. `200` with the same object as `GET`, also when already stopped at that generation; `409 generation_changed` when the source is at another generation; `404 not_found` when none is provisioned; `400 malformed` for any other body |
| `GET /api/v1/outages` | Read | what does not answer now: `{"workflows": [{"workflow_id", "step"?, "since"?}], "sources": [{"source_id", "reason", "since"?}]}`. A workflow is there while it is `enabled` and its last finished run ended as `outside_service_unavailable`: `step` is where it stopped, `since` when the first run of that series ended. A source is there while it is `active` and has failed three checks or more in a row: `reason` is its last failure's code, as `last_error` in `GET /api/v1/sources`, `since` the first failed check; a new approved version starts its count again |
| `GET /api/v1/sources` | Read | the HTTP input sources: `{"sources": [{"id", "active_version", "generation", "state", "health", "last_success"?, "last_error"?, "last_error_at"?}]}` |
| `POST /api/v1/sources/{id}/stop` | Owner | body `{"generation": n}` exactly: the source stops at that generation, persisted, no further fetch and no admission of a fetch in flight; `409 generation_changed` when another version was approved since; `404` unknown source |
| `GET /api/v1/workflows/{id}/pause?action=pause\|resume` | Owner | previews the transition: `{revision, paused, preview_token, acknowledge, sentences, runs, clock_once?, cron_occurrences, cron_skipped, warnings, ...}`. `sentences` says, per trigger of the workflow, what a pause does (cron: missed occurrences caught up per `catch_up`; once: run once after resume; note: refused; task closure: missed, never replayed; webhook: kept, at most 100, run after resume). A resume preview lists what will start: queued runs, the overdue one-off instant, the cron occurrences the worker would admit now within the daily cap, and how many the cap skips. `404` unknown workflow; `503 unavailable` (store fault) |
| `POST /api/v1/workflows/{id}/pause` and `/resume` | Owner | body `{"preview_token", "acknowledge"}` from the preview: `200 {revision, paused}`; `409 already_paused`, `not_paused` or `preview_changed` (something changed since the preview, for example a new cron occurrence became due: read it again) with nothing written; `400 malformed`; `404`; `503 unavailable` (store fault). A pause does not stop runs already started; while paused, no run of the workflow is claimed, a note to it is refused with `workflow_paused`, cron and one-off instants are not admitted until resume |
| `GET /api/v1/workflows/{id}/retirement` | Owner | what retiring the workflow, or bringing a retired one back, would act on: `{state, active_version, sentences, refusal, reason}`. `sentences` names the workflows that call it, the personas that can run it, its schedule and source, and the runs that will still finish; `refusal` is the `409` code the confirmation would get now, or `null`, and `reason` a French sentence naming what is missing when the code alone cannot. `404` unknown workflow; `503 unavailable` |
| `POST /api/v1/workflows/{id}/retire` and `/restore` | Owner | body `{"state", "active_version"}` as read: `200 {state}`. Retired (`disabled`): no trigger starts a run (clock, cron, note, owner-finished task, webhook, HTTP source, persona or nested call), events received meanwhile are not kept to be replayed, runs already admitted finish (except: runs held by a persona's pause are cancelled; retiring an `invalid` workflow cancels its queued and waiting runs and asks its running ones to stop, as does a third failure while retired), a webhook sender gets `401` for a new event (it may stop for good; one that retries is accepted after the return) and still `202` with `duplicate: true` for an event admitted before, history, versions and settings stay. Coming back uses the active version and catches up on nothing; three consecutive failures bring it back `invalid`. `409 already_retired`, `not_retired`, `workflow_changed` (read again), `persona_missing`, `assignee_missing` (a step assigns a task to a persona that no longer exists), `capability_missing` (a model, tool, agent or N1 worker the version needs is unavailable), `paused_with_waiting_runs` (runs queued, waiting or running: resume it first) with nothing written; `400 malformed`; `404`; `503 unavailable`. Journalled in `change_log` (`entity_type` `workflow`) |
| `GET /api/v1/personas` | Read | `{"personas": [{"id", "name"?, "paused"?}]}`: the personas served, `name` the displayed name when the owner gave one and `paused: true` while it is paused, in roster order (`coordinator`, `budget`, `ops`, `shopper`) |
| `GET /api/v1/personas/{persona}/tools` | Read | `{persona, tools: [{name, kind, server?, tool?, server_state?}]}`: the grants of its definition as the model names them; for an MCP grant, its server and original tool name and the server's state (`ready`, `starting`, `failed`, `disabled`, or `not_declared`: granted but unavailable). Reads no conversation |
| `GET /api/v1/personas/{persona}/workflow-tools` | Owner | `{persona, tools: [{name, kind, workflow?, description}]}`: the workflow tools the persona's model receives in a conversation started now, read from the engine's approved workflows it may call (an unrevoked execute grant). `kind` is `pinned` (one workflow as a direct tool: `name` is `mcp__Workflow__<id>`, `workflow` the real id, `description` the workflow's own, cut at 100 characters), `search` (`workflow_search`) or `call` (`workflow_call`); pinned tools come first. `tools` is `[]` when the persona may call no workflow. These tools are in no persona definition, so `/tools` never lists them. Informational only: pinning and this list grant nothing, and each call is checked again against the execute grant. Reads no conversation and starts no turn. `404 not_found` for a persona the host does not serve; the bearer gets `403 owner_only` |
| `GET /api/v1/personas/{persona}/definition` | OwnerAct | the definition file as the editor shows it: `{persona, name, file, revision, description, role, role_note, model, access, root, tools, mcp, agents, declared_agents, pending_restart, auto_tasks, auto_tasks_concurrent, auto_tasks_per_hour, auto_tasks_note, applied?}`. `auto_tasks` is the persona's switch for running by itself the ordinary tasks assigned to it that the owner or the Coordinator created; and a task a workflow created only when its approved step asked for `"start": "auto"`; each task runs one unattended model turn that may incur charges. Off by default. `auto_tasks_concurrent` and `auto_tasks_per_hour` are the persona's own automatic-start limits (1 to 100), or `null` to inherit the shared defaults from `bosco.json`; the global `total` ceiling still applies across personas. The bearer gets `403 owner_only`. Needs `X-Assistant-Request: 1`, else `403 csrf`: it starts the declared MCP servers to list their tools `decision_model` says whether a « Décision » model is set to judge a command run without the owner. |
| `PUT /api/v1/personas/{persona}/definition` | Owner | saves the whole definition on the `revision` it names: `{revision, description, role, model, access, root, tools, mcp, agents?, auto_tasks?, auto_tasks_concurrent?, auto_tasks_per_hour?, name?}`; `name` is the displayed name (one line, 1 to 60 characters; `null` or blank shows the id, absent keeps it; in effect at once, listed in `applied.now`), and the id never changes; an absent `auto_tasks`, `auto_tasks_concurrent` or `auto_tasks_per_hour` keeps its current setting, and `null` on either limit clears the override to inherit the shared default. `auto_tasks: true` is written `auto_tasks: true` in the file and a set limit as its header line (`auto_tasks_concurrent: n`, `auto_tasks_per_hour: n`); both apply at once to the live definitions (`applied.next_message` includes the changed field) and `false` or `null` omits its line. A limit outside 1 to 100 is `422 definition_invalid` naming its field, and an unrelated edit preserves the limits. `200` with the view, `applied: {now?, next_message}` and, when a change could not be put in service, `not_in_service: [{persona, server, why, kept_former}]`. A saved edit is in effect at once: in new conversations and, from their next message, in open ones; the bearer gets `403 owner_only` |
| `PUT /api/v1/personas/{id}/definition` with `"revision": "new"` | Owner | creates persona `{id}` (no persona or file has it) from the same body as an edit, checked as an edit is, written once (never over a file that exists). `201` `{persona, file, revision, created: true}`: served at once. `409 definition_exists` when the id is taken, `422 definition_invalid` (`/persona` for an id that cannot name a persona, e.g. `librarian`, which WithNav reads as its `vigie` agent) |
| `POST /api/v1/personas/{persona}/pause`, `.../resume` | Owner | empty body; `200` `{persona, paused, released_runs}`, whether or not it changes anything. Applies at once and across restarts. While paused: no automatic or hand-started task, delegation or mission starts, no event, clock, note or call starts one of its workflows, and `POST .../conversations` (a new one) and `.../messages` answer `409 persona_paused`; a running turn goes on, and reads, resuming a conversation, answering its question or card still work. A workflow run already queued or between two steps waits in the queue at its position, its allowance unspent and nothing counted as a failure, and goes on at the resume; a step being executed finishes. An agent step whose call the pause refused runs again at the resume, unless one of its calls may already have acted: it then ends `revoked`. `resume` queues the runs of events received during the pause (`released_runs`); a due one-shot mission fires within a minute, a recurring one at its next occurrence. `404` for an unknown persona |
| `GET /api/v1/personas/{persona}/deletion` | Owner | what deleting the persona would do now, changing nothing: `{persona, builtin, conversations, folder: {path, files, bytes, links} \| null, kept: [{path, code, detail}], open_tasks, blockers: [{code, message, items: [{id, title}]}]}`. `folder` is erased with whatever the persona adds to it until the next start. `kept` lists what is left in place, by `code`: `elsewhere`, `moved`, `link`, `overlap` (a Git checkout inside it included), `mount` (or mounts that cannot be read), `unreadable`, `foreign` (`<personas_dir>/<id>` holds more than the unmodified skills Bosco installed), and after the start also `replaced` (another folder took its place), `not_a_file` (a file was expected) and `assignment` (its model could not be taken out of `config.json`); `blockers` codes are `turn_running`, `task_running`, `workflow`, `mission`, `telegram_topic`, `telegram_unreadable`. `409 persona_protected` for the Coordinator |
| `POST /api/v1/personas/{persona}/deletion` | Owner | `{"confirm": "<the id>", "folder": "<folder.path shown>" \| null}`, both required. `202` `{persona, state, tasks, grants}`: the persona is gone at once, its open `tasks` are the owner's, its workflow rights (`grants`) are revoked, and its data is erased before the answer (`state: "deleted"`; `failed` when erasing stopped, tried again at the next start). `422 confirmation_mismatch`; `409 deletion_changed` when the folder is no longer the one shown; `409 persona_in_use` with one error per blocker; `409 persona_protected`; `400 malformed`; nothing changed on any refusal |
| `DELETE /api/v1/personas/{persona}/deletion` | Owner | empty body; `200` `{persona}`. Erases nothing: keeps a persona whose deletion is `unmatched` (served at once; it can be deleted again), or marks as read what a finished deletion left in place. `409 deletion_pending` for a confirmed deletion, `409 not_a_file` when a folder or a link stands where Bosco's file is expected, `404` when none is recorded |
| `POST /api/v1/personas/{persona}/restore` | Owner | empty body; a deleted built-in persona comes back at once with its default definition: `200` `{persona}`. `409 deletion_pending` while its data is not erased yet; `404` when no built-in persona with this id was deleted |
| `GET /api/v1/persona-updates` | Owner | what this version's default definitions bring to the built-in personas the owner keeps: `{updates: [{persona, revision, rights: [{tool, words}], maybe_removed, role: {edited, current, proposed, digest} \| null}]}`. A tool he removed is not listed; `maybe_removed` says the home never recorded what it had, so some may be tools he removed. Reading it records the shipped tools seen; no definition changes |
| `POST /api/v1/personas/{persona}/update` | Owner | `{revision, take, tools?, role?}`: gives (`take: true`) or declines the named `tools` and the proposed role named by its `digest`; `200` with what remains, in effect at once. What was answered is not proposed again. `409 definition_changed` when the file changed or a named tool or role is no longer offered (answered elsewhere, or written `false`), `422 definition_invalid` for a tool that is not in the default definition or taking a role he edited; nothing changed on a refusal |
| `GET /api/v1/persona-changes` | Owner | `{"changes": [{persona, builtin, state, kept?, error?}]}`: `created` (a definition written by hand, served from the next start), `erasing` (deleted, its data being erased), `failed` (erasing stopped for `error`, tried again at the next start), `unmatched` (a deletion this home's engine has no record of: a restored backup, or a file written by hand; nothing is erased and the persona is not served), `kept` (deleted, with something left in place, listed in `kept` as above until marked as read), `deleted` (a built-in persona that can be restored, with `kept` too), `available` (a built-in persona this home never had; `POST /api/v1/personas/{persona}/restore` adds it) |
| `GET /api/v1/personas/{persona}/models` | Read | the model catalogue, as `nav`'s `GET /v1/models` |
| `GET /api/v1/conversations/search?q=` | Owner | `{results: [{persona, conversation, title, at, author, seq?, turn_id?, excerpt: {before, match, after}}], truncated, unreadable}`: the root conversations of every served persona whose title or words hold every word of `q`, whatever their case and accents, latest first. One result per conversation, on its newest matching message (`author` is `owner` or `persona`, `seq` the event, `turn_id` the persona's turn) or, when only the title matches, `author: "title"`. Searched: the owner's messages, the persona's replies and its questions; never tool calls or results, reasoning, other senders' notes or child conversations. `at` is the message's time, or the last activity for a title. `q` has 2 to 200 characters and at most 8 words, else `400 malformed`. At most the 50 newest matches and 2 seconds of reading: `truncated` is then `count` or `time`, else `null`. The host runs 2 searches at once; one more waits 10 seconds, then `503 search_busy`. `unreadable` lists the personas whose history could not be read |
| `GET /api/v1/personas/{persona}/conversations` | Read | the persona's root conversations, newest activity first, as `nav`'s list rows |
| `POST /api/v1/personas/{persona}/conversations` | Owner | `{"model"?, "variant"?}` starts one, `{"resume": "<id>"}` resumes a stopped one under its id; `{session_id, root_actor_id, actor_state}` |
| `GET /api/v1/personas/{persona}/conversations/{id}` | Read | its state and selection, as `nav`'s `GET /v1/sessions/{id}` |
| `DELETE /api/v1/personas/{persona}/conversations/{id}` | Owner | `204`; stops and deletes it with its child sessions. |
| `POST /api/v1/personas/{persona}/conversations/{id}/messages` | Owner | `{"content": [text blocks, {"type": "image", "attachment_id"} blocks, at most one {"type": "skill", "name"}], "mode"?, "answer"?}`; `{command_id, accepted, actor_state}` once recorded, never waiting for the reply |
| `POST /api/v1/personas/{persona}/conversations/{id}/attachments?name=` | Owner | one image as the raw body, stored for this conversation; `{attachment_id, media_type, name, size, width, height}`. PNG, JPEG, GIF or WebP, told from the bytes: anything else, an SVG or a page named `.png` included, is `415 unsupported_image`; a truncated or oversized-in-pixels one `400 invalid_image`; over 3 932 160 bytes `413 image_too_large`; past 64 images in the conversation `409 attachment_quota` |
| `GET /api/v1/personas/{persona}/conversations/{id}/attachments/{attachment_id}` | Owner | the image's bytes under its detected type, with `nosniff`, `Content-Security-Policy: default-src 'none'; sandbox` and `Cross-Origin-Resource-Policy: same-origin`. `404 not_found` for an image of another conversation or persona |
| `POST /api/v1/personas/{persona}/conversations/{id}/files?name=&outside_confirmed=` | Owner | any other file as the raw body, stored as it came in the persona's folder; `201 {path, size}`, `path` relative to that folder (`pieces-jointes/<UTC date>/<name>`), for the owner's message to name. Nothing enters the conversation. `400 empty_file`; over 20 000 000 bytes `413 file_too_large`; `409 files_not_readable` for a persona not granted `read`; `409 outside_folder`, with the folder as the diagnostic's message, until the owner confirms it for this conversation with `outside_confirmed=true`; `409 folder_unavailable` when the folder is missing, closed to writing, or a link stands on the way |
| `DELETE /api/v1/personas/{persona}/conversations/{id}/files?path=` | Owner | no body; `204`. Removes one file this conversation stored, by the `path` its `POST` answered. `404 not_found` for any other path, and for all of them once the host restarted; `409 file_in_message` when a message of any of the persona's conversations names it, `409 file_changed` when it was modified or replaced since |
| `GET /api/v1/personas/{persona}/files` | Owner | `{folder, files, bytes, complete}`: what the persona's attached files take. Links are not followed; past 20 000 entries `complete` is `false` and the figures are a minimum |
| `POST /api/v1/personas/{persona}/conversations/{id}/stop` | Owner | `{"accepted": true, "actor_state": "stopped"}`; resume it to continue |
| `POST /api/v1/personas/{persona}/conversations/{id}/model` | Owner | `{"model": "<alias>"}` or `{"variant": "<name>" \| null}`; the session operation's `{operation_id, ok: true, data?}`, or `409 selection_refused` with the harness's reason when it refused the choice |
| `POST /api/v1/personas/{persona}/conversations/{id}/permissions/{request_id}` | Owner | the answer to a `permission.requested`, `nav`'s body; `{"accepted": true}`. On an engine write (`task_create`, `workflow_propose`) only `allow_once`, `reject` and `hold`: `allow_always` would store an allow rule that skips the permission flow for every later call; `allow_folder` and `allow_config_session`, which the harness applies as one approval, promise a wider scope than the one call the card allows. All three answer `409 permission_once_only` with the card still waiting |
| `GET /api/v1/personas/{persona}/conversations/{id}/events` | Read | `text/event-stream` of the conversation's events, `nav`'s framing, with a comment every 15 seconds, `Cache-Control: no-store, no-transform` and `X-Accel-Buffering: no` for the proxies. An `llm.response` whose model was not shown some pictures of the conversation names them in `images_not_sent: [{attachment_id, name, reason}]`, `reason` being `model_cannot_see`, `support_unknown` (the catalogue does not say), `request_limit` (more than 20 pictures or 20 MiB, the oldest left out) or `unavailable` (its bytes could not be read); each is named once, again when the model was shown it in between, and once more after a resume. A picture a tool returned is left out of this list when `request_limit` is the reason: a persona that takes one screenshot after another loses the oldest at every step, and can call the tool again. The stream ends once the browser's session is revoked (at once from the page, within about five seconds from the command line) or expires |
| `GET /api/v1/personas/{persona}/conversations/{id}/skills` | Read | `{skills: [{name, description}]}` a message may name |
| `GET /api/v1/personas/{persona}/conversations/{id}/context` | Read | the estimate of the next request's context |

A work the Coordinator entrusts to a declared outside agent (`agent_delegate`, the right
`agents` of its definition) is a task of category `agent` with `agent: {id, name, mode_wanted, mode?, version?}`
and, once ended, `result: {answer?, error?, tools: [{title, kind, status}], permissions?:
[{what, allowed, by}], notes?}`, `by` being `vous`, `délai`, `retirée`, `limite` or `appel
changé`; the last 20 answers are listed and the others counted in a note. `allowed` is the
answer given, not proof that the agent received it. It is
stopped by `POST /api/v1/tasks/{id}/stop` while `stoppable`; it is never relaunched or reopened.

The permission questions of the running works live in memory and take one answer. A question
holds `{id, task_id, task_title, agent, parts?: [{label, text}], can_allow, why_not?,
allow_name?, masked, expires_at}`; `parts` is the whole call, credentials hidden and hidden
characters written out, `allow_name` what the agent calls the option that allowing selects, and
`masked` that a secret is hidden. At most 8 of one work wait at once; more are refused. A
question whose call changes its input, content or places while it waits is refused.

| Route | Class | |
|---|---|---|
| `GET /api/v1/agent-asks` | Read | `{asks, decided: []}`: a summary of every question that waits, without `parts` |
| `GET /api/v1/agent-asks?task=<id>` | Read | `{asks, decided: [{task_id, what, allowed, by}]}`: that task's questions with `parts`, and its last 20 answers while it runs |
| `POST /api/v1/agent-asks/{id}/answer` | Owner | `{task_id, allow}`; `{allowed}`. `409 ask_gone` when it no longer waits (answered, refused at its deadline or because its call changed, withdrawn, work ended, restart) and `409 allow_refused` when it can only be refused, with what happened in the message; nothing is granted. `400 malformed` |

- **Public**: no credential; at most 120 requests per minute per client address, counted apart for
  exchanging a link, for signing in with the password, for signing in at the provider and for all the others
  (`429 rate_limited` with `Retry-After`). Behind a trusted proxy the address is the browser's, from
  `X-Forwarded-For`; from anyone else this header is ignored.
- **Read**: the paired browser cookie or `Authorization: Bearer $BOSCO_TOKEN`; `GET` only.
- **Owner**: the paired browser cookie only; a bearer gets `403 owner_only`. Every non-`GET`
  also needs `X-Assistant-Request: 1` (else `403 csrf`) and exactly one `Origin` equal to the
  allowed origin (else `403 origin`, a missing `Origin` included; `errors[0].message` gives the
  origin received and the setting to correct).
- **OwnerAct**: a `GET` that does more than read. As Owner, and it needs `X-Assistant-Request: 1`
  (else `403 csrf`), which another website cannot make a browser send.
- **Source**: `POST /api/v1/events` alone, with the provisioned source's own bearer token, the
  64 lowercase hex digits `webhook provision` wrote to its file. The read bearer and the browser
  cookie are no credential there, and that token opens no other route. Its own budget of 120
  requests per minute per client address applies (`429 rate_limited` with `Retry-After`).

### MCP servers

`POST` and `PUT` also take `token: {header, value}` (HTTP only): the value is stored as a new secret `mcp_<id>` (`_2`, `_3`… when taken) and the header written `Bearer {secret:…}` for `Authorization`, `{secret:…}` otherwise. A save that is refused stores nothing; `409 vault_locked` while the vault is locked.

MCP mutations replace `config/persona-mcp.json` atomically (mode 0600, indented JSON) once the
runtime loader accepts the result; nothing is written on a refusal. Header and environment values
are `{env:NAME}` or `{secret:NAME}` references; one written here is a single reference, optionally
after `Bearer`, `Basic` or `Token` and one space, while a hand-written value that mixes text and a
reference is kept. A variable that changes how a program is found or loaded (`PATH`, `LD_*`, `DYLD_*`,
`NODE_OPTIONS`, `PYTHONPATH`, `BASH_ENV` and the like) is refused; one written by hand is listed and can
be removed, and while it stays the command and its variables cannot be edited. A new value replaces the header of that name whatever
its case; a name both set and removed, or stated twice, and an unknown name to remove are refused.

- `400 malformed`: not this body, over 64 KiB, or a field that does not apply to the transport or method.
- `400 mcp_invalid`, `409 mcp_unreadable` (the file on disk, never rewritten): `errors[0].code` is the
  reason: `not_json`, `server_id`, `url`, `command`, `literal_value`, `reference`, `secret_missing`,
  `secret_unreadable`, `header_name`, `env_name`, `timeout`, `duplicate_name`, `unknown_name`,
  `value_form`, `loader_name`, `loader_name_kept`, `secret_invalid` or
  `declaration`; for a file that cannot be read at all, `mcp_unreadable`. No value is repeated.
- `409 mcp_changed` (stale revision), `409 mcp_exists` (duplicate id), `404` (no such server),
  `409 mcp_linked` (the file is a symbolic link, which is never replaced).
- `409 mcp_confirm_command`: creating a command server, changing its argv or its environment, enabled
  or not, and enabling it need `confirm_command: true`. The argv is run without a shell, with
  Bosco's rights.
- `409 mcp_origin_changed`: stored headers would go to another origin; `confirm_origin: true`.
- `409 mcp_in_use`: removing or disabling a server that a persona is granted or a workflow's active
  version calls needs `confirm_in_use: true`. `errors` holds one entry per user, `code` `persona` or
  `workflow` and `message` its id, and one of code `incomplete` when the persona definitions could not
  all be read: the confirmation is then needed even with no known user.

A server whose secret reference cannot be resolved now carries `unresolved: {code, secret}` (`code`
`secret_missing`, `secret_unreadable` or `secret_invalid`; `null` otherwise). A start refuses the file
until it is corrected, whether the server is enabled or not. That server can be disabled (`PATCH`) or
removed as it is; every other write needs all references to resolve, and its refusal's
`errors[0].path` is `/<server id>` of the one at fault.

The file is compared with what was read just before it is replaced, and a file that appeared meanwhile
is never replaced; a hand edit made in the instant between that comparison and the rename is lost.

Running personas get the change at once, and their open conversations from their next message; a server whose new declaration does not start keeps its former connection and is listed in `not_in_service`. The persona editor lists the tools
of every enabled server from the current file, so an enabled command can run before that restart.

The allowed origin is the public address when one is set (`--public-origin`, else `public_access` in
`config/bosco.json`), else `http://<listen address>` plus
`http://localhost:<port>` on a loopback address. A foreign `Origin` on the pairing exchange is
refused too; a script without `Origin` may exchange a code. The cookie is
`assistant_session=<secret>; Path=/; HttpOnly; SameSite=Strict; Max-Age=2592000`, plus `Secure`
when the public address is `https://`, or when a trusted proxy says that the browser used HTTPS.

**No authentication.** Off is `"authentication": "off-anyone-can-take-control"` in `bosco.json` or
`serve --dangerously-disable-authentication`; no route reads or changes it. A request without an
`Authorization` header is then the owner's on every Read and Owner route, and its cookie is not read. A
bearer that is presented is checked as before, and `POST /api/v1/events` still wants the source's token.
`csrf` and `origin` still apply to changes. Before any route is looked for, the `Host` must be the listen
address, `localhost:<port>` on a loopback listener, the loopback address of a listener on every
interface, or the public origin's; another one, none or two get `403 host`, streams, downloads and
unknown paths included. `POST /api/v1/pair/exchange`, `POST /api/v1/logout` and every route under
`/api/v1/admin/devices` and `/api/v1/admin/sign-in` answer `409 authentication_off` and change nothing.

**Pairing.** Two things mint a code (single use, five minutes): the local command line, where
`bosco --home <dir> pair --url <base url>` prints `<base url>/#pair=<code>`, and a browser
already paired, through `POST /api/v1/admin/devices/links`, whose page makes the same link from the
address it is open at. The read bearer cannot. The page opened by the link reads the fragment, removes
it from the address bar and exchanges it. A code is never logged, listed or repeated in an error.

**Password.** Off by default; a connected browser turns it on. The e-mail is compared without case or
surrounding spaces, the password exactly. The first failure of a client address makes its next try wait
0.5 s, then 1, 2 and 4 s at most; a try that would wait longer because others are waiting is refused.
A success, or 15 minutes without a try, ends the wait. One hash runs at a time and eight are held at most.
The current password is asked for, except in the ten minutes after a link of the command line opened the
caller's session, for one change or one turning off. Setting the first password never asks for one.
A request may carry a password when its `Host` is the authority of an allowed origin (the default port may
be left out) and that origin is `https://`, `localhost`, or a loopback, private, link-local or Tailscale
(100.64.0.0/10) address. Once trusted proxies are declared, an `https://` origin counts only for a request
that came through one of them with `X-Forwarded-Proto: https`. Any other request, such as a direct visit to a service whose public address is set or
one through a proxy that does not forward `Host` or does not say `https`, is not offered it, and gets `409 plain_http` for setting
one. Neither the password, its hash nor the e-mail is logged or returned.

**Identity provider.** Off until a connected browser saves the settings and links an identity. A round starts
with one of the two `POST` that answer `{location}`: they also set `assistant_oidc` (`HttpOnly`,
`SameSite=Lax`, limited to the callback's path, 10 minutes, not cleared before), and the page goes to `location`. The provider
sends the browser back to the callback, which answers `303` to `/#oidc=<word>`: `signed_in`, `linked`,
`stale` (unknown, used, over ten minutes old, or another browser's), `denied`, `provider_error`,
`unreachable`, `client_refused`, `identity_refused` (the token did not check), `not_linked` (someone else),
`changed` or `right_over` (what a link was decided on is no longer so), `closed` or `failed`. Only
`signed_in` sets a session cookie. A round serves once, at the address it was started for: elsewhere the callback is `404` and spends nothing.
While authentication is off, these routes answer `409 authentication_off`. The provider is `https://`, or `http://` on the
loopback; its redirects are not followed. Linking, changing a linked provider and turning it off need what
changing the password needs. Neither the client's secret, a code, a token nor the identity is logged or returned.

**Revoking a browser.** Its credential is checked when a request arrives. A request or an upload
already admitted when its browser is revoked may finish, with its effects; the next one is refused.
An event stream is checked again while it is open: nothing is sent before the first check answers,
nor while a later one is awaited. A revocation from the page is checked at once; one from the command
line, or an expiry, at the next check, every five seconds, and events may be sent until then.

**Starting a task.** A start is a dispatch, not a `PATCH` to `running`. The owner session and
normal mutation protections apply. Errors: `400 malformed` for a bad tag or nonempty body,
`428 precondition_required` without the tag, `404 not_found` for an unknown task, `412 task_changed`
for a stale tag (including a double click), `409 transition_refused` for an ineligible task or paused
persona, `409 persona_unavailable` for an unserved assignee, and `503 conversations_unavailable`
if conversations are not configured. No turn starts on those refusals. On `202`, refresh task detail
or watch task changes: one unattended turn uses the persona's own model and existing grant checks,
with no delegation, engine writes or questions to the owner. A permission prompt stops the turn
and records `blocked` with `block_reason`; a completed turn records `result.answer` and a
`conversation:<persona>/<id>` evidence entry. A turn error or interruption records `failure`, not an
automatic retry. Existing task data and evidence are kept; a failed or blocked retry preserves the
last result, and a successful retry replaces it with the new answer.

**Relaunching a failed task.** The owner relaunches a failed persona task with one explicit
`POST /api/v1/tasks/{id}/relaunch` request after confirmation; nothing is written before it and
cancelling writes nothing, so the failed card, its result/reason and revision stay unchanged. The
request checks the same eligibility as `/start` plus the `failure` state and claims it directly to
`running` in one store transaction under an `owner` manual turn (one revision bump, no intermediate
`todo` write). That keeps an automatic dispatcher from starting the task before confirmation or
after a cancel, and the automatic-task loop never retries a failure. The board and the page offer « Relancer »
only when the task is eligible and say why when it is not; a failed persona task is never reopened
to `todo`, nor by giving it to another persona. A failed task of the owner keeps « Rouvrir ».
`PATCH` never writes `running`.

**Stopping a task.** Task detail and the start response include `stoppable: true` only when
the host has a live stop handle for that running revision and stop has not been requested.
Omission means no Stop action; refresh detail if the board only has the list projection.
After `202`, refresh until the task leaves `running`. A repeat while the same attempt is still
registered is harmless; an older revision never stops a newer attempt. A turn that finished first
retains its outcome. A stopped turn records `cancelled` and keeps its available evidence. Stop
does not undo tool effects, stop other conversations or missions, or relaunch the task. No stop
handle survives a host restart; the existing interruption recovery still applies.

**Automatic tasks.** While a task is `running` under a delegation lock, its list item and detail
carry `started_by`: `board` for an automatic start, `owner` for a manual start, `mission` for a
mission firing, or `coordinator` for a Coordinator delegation; absent otherwise, including after
the task closes. The detail of an ordinary `todo` task assigned to a persona carries `auto_hold`
with the first wait code that applies:
- `workflow_task` — created by a workflow whose step did not ask for `"start": "auto"`; only a
  manual start runs it.
- `required_rights` — the task declares required rights.
- `waiting_dependency` — a predecessor in `after` is not `done` (a failed or cancelled one keeps
  it held; the `after` entries say which).
- `not_served` — the host does not serve its persona now.
- `switched_off` — automatic tasks are off for its persona.
- `paused` — its persona is paused.
- `total_bound` — automatic tasks running across personas reached the global `total` ceiling.
- `persona_busy` — its persona already runs its bound of automatic tasks (its `auto_tasks_concurrent` override, otherwise the global `per_persona` default).
- `hourly_bound` — its persona reached its automatic-start bound for this UTC hour (its `auto_tasks_per_hour` override, otherwise the global `per_hour` default).
- `queued` — eligible; the automatic-task loop starts it at its next pass.

**Failed persona turns.** Task starts, mission firings and delegated turns use fixed messages
for turn failures, not provider response text. The task's `result.error` (or `block_reason`
when retaining a previous result) distinguishes `The model provider's quota is exhausted.`,
`The model provider is temporarily unavailable.`, `The model provider refused authentication.`,
`The model provider is rate limiting requests.`, and `The persona's turn failed.`. Missing or
unrecognized failure details are generic. This does not change conversation traces or retry a turn.

**Manual task waits.** To put an ordinary `todo` task on hold or edit its manual wait, PATCH
`{"state":"waiting","waiting_for":"Delivery confirmation"}`. The reason is trimmed and must be
1–200 characters on one line, with no control characters. Supply it only with `state: "waiting"`.
List items and details expose `wait_reason` (string) only for a manual wait; details also show
`waiting_for: {"kind":"owner","reason":"Delivery confirmation"}`. Automated waits retain their
existing detail and have no `wait_reason`; a workflow wait in state `waiting` also exposes its
structured pairs as `waiting_pairs` (an object of text values), absent for a manual wait and once
the task leaves `waiting`. The owner ends a workflow wait with PATCH `state` alone (`"done"`,
`"cancelled"` or `"todo"`); its other fields are not editable while it waits. PATCH
`state: "todo"`, `"done"` or `"cancelled"` (or POST `/done`) clears the manual wait or closes a workflow wait. This is a task edit, not a scheduled wake or dispatch.

**Lists.** Newest first on the creation order, `limit` 1 to 200 (default 50); pass the page's
`next_cursor` as `cursor` for the next, older page (absent on the last page). Every page carries
`watermark`, the highest change-log sequence of the snapshot it was read from. Filters are
equality: task `state` (`todo`, `running`, `waiting`, `blocked`, `done`, `failure`, `cancelled`),
`assignee` (`owner`, `unassigned`, `persona:<id>`), `category`; card `state` (`pending`,
`approved`, `refused`, `expired`, `withdrawn`); run `workflow` (an id) and `state` (`held`,
`queued`, `running`, `waiting`, `succeeded`, `failed`, `timed_out`, `stopped`, `cancelled`). Times are RFC 3339 in UTC; ids are opaque.

```json
{"items": [{"id": "task-edf", "title": "Payer la facture EDF de décembre (82,00 €)",
  "description": "...", "kind": "task", "category": "factures", "state": "todo",
  "assignee": {"kind": "owner"}, "creator": {"kind": "workflow", "id": "budget"},
  "due_at": "2026-12-12T09:00:00Z", "source_label": "démo", "provenance": "workflow",
  "revision": 0}], "next_cursor": "1", "watermark": 0}
```

Each item also carries `started_by` (`board`, `owner`, `mission` or `coordinator`) only while a
running task holds a delegation lock. So `GET /api/v1/tasks` exposes `started_by` when a task runs automatically; `GET /api/v1/tasks/{id}` also exposes `auto_hold` for a held `todo` task assigned to a persona.

A card item: `id`, `state`, `subject` (`{"kind": "change", "change_id"}` or `{"kind": "step",
"run_id", "node_id", "iteration"}`), `request` (exactly what it shows), `options`, `urgent`,
`binding`, `created_at`, `expires_at`, and once answered `answered_at`, `answer`, `surface`. A
withdrawn card names `replaced_by` when a newer proposal replaced it, and `withdrawal`: `replaced`,
`stale_base`, `invalidated` or `run_cancelled`, absent for a card withdrawn before the engine
recorded why.

A change card's `request` is the change it binds, hashed once into `binding` (SHA-256 of its RFC
8785 canonical JSON): `{"target": {"kind", "id"}, "base_hash" (null for a new workflow),
"proposed_hash", "rights_delta": {"added": [], "removed": []}}`. The card also carries `change`,
rendered from the stored version an approval activates: `target_kind`, `target_id`, `version`,
`base_version` (absent for a new workflow), `proposed_hash`, `rights_delta`, `affected_readers`,
`sentence`, its two halves `does` (what the version does) and `starts` (when), `definition` (the
whole definition, indented) and, for a modification, `base_definition` (the active version it would
replace, indented) and `base_sentence`. The sentences hold no expression: a title that is always the
same is written as it will read, and a part known only when the workflow runs stands in brackets
(« Payer [supplier] », by its whole path when two parts share a name), or is said to be « une valeur
calculée ». `retired` is `true` on a pending card whose workflow is retired.
`affected_readers` lists, by id, the other
workflows whose behaviour the change can alter, as they stand when the card is read: for a workflow,
those not retired whose active version calls it, as a step or as a persona step's tool; for a source,
those not retired whose active version starts on its event. Empty when none does; absent when it
could not be read. `change` is absent when the
stored bytes no longer hash to `proposed_hash`.

 A step card is an `ask` step of a run (`{"kind": "step", "run_id", "node_id", "iteration"}`),
 with no `change`. Its `request` is exactly what the owner is shown: `{"context": <the evaluated N0
 value as JSON>, "options": ["...", ...], "urgent": true}` (`urgent` only when set), and its
 `options` are the literal option strings, with `refuse` reserved and never among them. The card is
 the single source of its outcome: an answer is one compare-and-swap, so of two responses (from the
 web and Telegram, or across a restart) only one applies, against the `binding` the owner saw (SHA-256
 of the subject, request and options). A pending card past its deadline is expired in the same
 transaction that requeues its run, so expiry counts as a refusal and the run resumes into
 `on_refused` without the owner. The card also carries `display`, the context laid out for reading
 (see Displays), absent when the request holds no context: the page and Telegram both draw it, as
 data of the run. The binding covers the subject, the request and the options, not `display`.

**Displays.** Information as data, `{"title", "summary", "blocks"}`, that the page draws and
Telegram receives as text. Five blocks, each with an optional `label`:

| `type` | Fields (`?` may be left out) | Bounds |
| --- | --- | --- |
| `text` | `text`, `tone?` (`warning`) | 4,000 characters; only `**bold**`, `` `code` `` and `- ` lines are drawn, a link stays text |
| `list` | `items` of `{title, text?, quote?, value?, unit?, state?, state_text?, image?, url?, group?}`, `numbered?` | 100 items; the items of a group follow each other |
| `table` | `columns` of `{label, unit?}`, `rows` of cells (number, text or `null`) | 2 to 8 columns, 100 rows |
| `chart` | `kind` (`bar`, `line`), `x`, `series` of `{name, y}`, `unit?`, `goal?` `{value, label}`, `zone?` `{from?, to?, label, state?}` | 1 to 4 series; 40 bars or 366 points |
| `drawing` | `svg`, `alt` | 64 KiB; shapes and text in the theme's colours (`var(--foreground)`, `var(--chart-1)`, `var(--ok)`…), nothing that runs or refers outside; at most 1,500 elements and 5,000 points, numbers up to 10,000 without a unit, transforms that keep the scale between 0.05 and 20, text readable on a phone |

`title` holds at most 120 characters, `summary` 400, `blocks` 12. A `state` is `ok`, `warn`, `bad`,
`info` or `off`, the only colours there are besides the series. A value and its `unit` are apart,
and Bosco writes them in French: `7.18` with `h` reads « 7 h 11 ». A `unit` needs a number beside
it. A value that is not zero never reads as zero, and an impossible date stays the text it is.
`image` names a picture Bosco holds (`media:…`), never an address. `url` is a whole `http` or
`https` address of at most 2,000 characters, without a name or password: the page draws a link that
shows its site and opens outside, Telegram receives the address. A display an author makes is
refused with every problem, its path and its reason, when it holds an unknown block or field, or a
character that hides or reorders others; the page draws what it knows of a newer one and says so for
the rest. A question's context is data, never read as a display whatever its shape: the engine lays
it out without title or summary (a text stays a text, an object becomes facts with their names, «
Débit › Compte » when one holds another, a list of objects a table or a list), and it is drawn
letter for letter, without marks, headings, links or pictures. On Telegram it is a quotation,
without link previews.

`rights_delta.added` lists each distinct MCP call the proposed version gains as
`mcp:<server>/<original tool name>` in sorted order, including calls inside branches; `removed`
lists those the base had and the proposal drops. Split at the first slash. It also lists each
persona a workflow's optional `callable` contract allows to execute it as `execute:<persona>` in
the same sorted list: approval derives that version's execute grants (`grant_right` rows held by
the persona, action `execute`), while the contract's `pin` subset is a context choice and never a
right, so a pin-only change carries an empty delta and removing a persona from `allow` lists its
`execute:<persona>` under `removed`. The bound `definition` carries `callable` with
`description`, a typed object `input` (the closed result schema subset), `allow` and `pin`. For
example, a step calling `lookup` on `catalog` requests
`{"added":["mcp:catalog/lookup"],"removed":[]}`; a modification dropping it asks
`{"added":[],"removed":["mcp:catalog/lookup"]}`. Approval binds this exact set to the version; a
workflow's MCP calls do not change the persona's permissions. A step calling a native tool asks for
`native:<name>` in the same lists, for example `{"added":["native:read"],"removed":[]}`. A workflow without tool steps and
without a callable contract asks for no rights.

A definition whose `id` names an existing workflow proposes a new version based on its active
version (`base_version` on the card). The card is bound to that base hash. If the active version
moves before the answer, the card is withdrawn as `stale_base` and nothing is applied;
approving replaces the active version, persona, mode and subscriptions for new events, while
runs already pinned to the old version keep it and finish. A retired (`disabled`) workflow stays retired, and its pending card says so
and the new version resets the failure streak.

A workflow item: `id`, `state` (`enabled`, `disabled`, `invalid`), `mode`, `active_version`,
`subscriptions` (`[{"kind", "version"}]`), `sentence` and `failure_streak`. Its detail adds
`definition_hash`, `outputs` (`[{"name", "type"}]`) and `graph`, which the server computes from
the definition's nested blocks: a `trigger` node (id `event`), one node per step named by its
executor, and edges labelled with the branch they follow. For a workflow with a `callable`
contract and no subscription, the trigger sentence and graph label read `Appelable par …`
(`épinglé pour …` when a pin subset is declared). The execute grants and the pinned/searchable
readback per persona remain engine reads (`Engine::workflow_callable`,
`Engine::callable_workflows`); the owner reads what a persona's model receives from them at
`GET /api/v1/personas/{persona}/workflow-tools`. No HTTP route calls a workflow: a persona calls
it as a tool.

A `task` step carries exactly one of `create`, `find` or `update`, and works on every trigger: a
payload-less trigger simply cannot read `event`. `create` names a literal `assignee` (`owner`, or
`persona:<id>` for a persona the host serves), an N0 title, a literal category, projected data and
optionally `waiting_for` (1 to 8 named N0 text expressions; keys follow `^[a-z][a-z0-9_]{0,39}$`
and may not be `kind`); with `waiting_for` the task is created in state `waiting` with the
evaluated pairs indexed in the same transaction, and a value empty after trimming or longer than
200 characters fails the run as `task_waiting_for_invalid` without creating anything. Without it
the task is `todo`. Its creator is the workflow's own persona, and the step exposes `task_id` and
`revision` (0) under the step's id. `find` names `state`, `assignee`, `category` and optionally
`waiting_for` as N0 expressions giving text and matches ordinary tasks exactly; `waiting_for` selects waiting
tasks whose indexed pairs hold every named pair exactly, combined with `category` and `assignee`
(a task waiting on more keys still matches; `state` with `waiting_for` may only be `'waiting'`).
One match exposes `task_id` and the current `revision`, no match fails the run as
`task_not_found`, and several fail it as `task_ambiguous` with the candidate ids in the run's last
node result. `find_tasks` takes the same criteria and three required blocks `none`, `one` and
`several` (each may be empty and rejoins the next sibling step when it ends): zero tasks run
`none`, exactly one runs `one`, more run `several`; the step never fails on the count and never
chooses between several tasks. Its node result is `{"outcome": "none"|"one"|"several"}`, with
`task_id` and `revision` on `one`, and `<id>.task_id`/`<id>.revision` are exposed inside `one`
only. A `seen` step (`{"set", "key", "mode": "check" | "add"}`) exposes `seen` or `added`;
an empty or longer than 200 characters key fails the run as `seen_key_invalid`; a bad set name is
refused as `seen_set_invalid`, a key that is not text as `seen_key_type`. A loop body accepts `task`, `if`, `transform`, `decide`, `ask`, `seen` and MCP `tool` steps, and
those kinds in their branches; `output`, `find_tasks`, `agent` and a nested loop are refused
there (`loop_body_step`). `update` names its task, target state and the
`revision` it read (required), plus optionally a `result` to record; the stored revision is read
and the transition written in the node's own checkpoint, so a task that moved is refused as
`task_revision_changed` and a move the board forbids as `task_transition_refused`, either with the
task and the run's position unchanged. A workflow may close any `waiting` task it
finds, and a `todo` task only when a workflow of its own persona created it (itself or another: the
recorded creator is the persona, not the workflow). A definition that closes the
task a later event answers:

```json
{
  "lang": 1, "kind": "workflow", "id": "cloture-facture", "persona": "budget",
  "mode": "parallel", "sensitivity": "private", "inputs": [],
  "subscribe": [{"event": "owner.note@1"}],
  "limits": {"allowance_s": 60},
  "outputs": {"closed": {"type": "boolean"}},
  "steps": [
    {"id": "waiting", "task": {"find": {"category": "'rapprochement'", "state": "'waiting'"}}},
    {"id": "close", "task": {"update": "waiting.task_id", "state": "'done'", "revision": "waiting.revision", "result": "event.payload.text"}},
    {"id": "mark_closed", "output": {"closed": "True"}}
  ]
}
```

`limits.runs_per_day` (optional, 1 to 1000, else `runs_per_day_bounds`) caps, per day in the owner's time
zone, the runs a workflow may start; at the cap a note or a call is refused with `runs_per_day_reached`,
cron and one-off occurrences are skipped, a task closure or an HTTP source's event is missed by that
workflow, a webhook is refused as unavailable.

A `transform` step runs one N1 program in a supervised `bosco-n1-worker` process: `program`,
`arguments` (named N0 expressions projected as the worker's `source`), `result` (fields later steps
read under the step's id: primitives, lists `{"type":"array","items":...}` or objects
`{"type":"object","properties":...,"required":[...]}`, at most three nested containers
(`result_container_depth`); an MCP `tool` step's `result` takes the same fields, and only the
declared shape of a reply or a result is stored; a tool answering text is described below) and optional `limits` (`cpu_ms`, `memory_bytes`,
`output_bytes`). The result is validated strictly before checkpointing; a failure ends the run at
that step with a stable code in `path[].failure` (`transform_error`, `transform_time_limit`,
`transform_memory_limit`, `transform_output_limit`, `transform_invalid_task`,
`transform_worker_crashed`, `transform_unavailable`, `transform_result_invalid`). A `path` item's
`failure` is only a stable code, never a worker message or input data.

A `tool` step may keep its tool's answer as text: `text: {"max_bytes": 1 to 32000, "too_long":
"refuse" | "truncate"}` replaces `result` (both or neither is a `schema` refusal; a bound outside the
range is `tool_text_bounds`, another choice `tool_text_too_long`). Later steps read `<id>.text` and
the boolean `<id>.truncated`. The text is stored as a string and never parsed. An answer longer than
the bound, or that the tool cut itself, ends the run with `tool_text_too_long` in `path[].failure`,
unless the step truncates; an answer holding no text ends it with `tool_text_missing`; an empty text
is a text. Of an MCP reply, the text blocks are kept, joined by line breaks and redacted; its
structured content and other blocks are not. A run's `effects` item carries `text_truncated: true`
when the step kept only the beginning.

```json
{"id": "help", "tool": {"server": "docs", "name": "get", "arguments": {"topic": "event.payload.text"},
  "text": {"max_bytes": 4000, "too_long": "refuse"}}}
{"id": "notes", "tool": {"native": "read", "arguments": {"path": "'notes.md'"},
  "text": {"max_bytes": 8000, "too_long": "truncate"}}}
```

`native` names a read-only native tool in place of `server` and `name`: `read`, `grep`, `glob` or
`fetch`; any other is refused as `native_tool_not_read_only`, and one the persona does not hold as
`unavailable_tool`. Its right is granted to the approved version alone. Each call checks that right,
the persona's definition and grants, its working folder and the permission rules again; what would
ask the owner is refused, so `fetch` needs a written allow rule.

A `fetch` nobody attends is judged request by request, redirects included. In a `tool` step the full
address of each must be allowed by the persona's written rules; listed in an `agent` step, the
approved version reads any public address, and a written `deny` or `ask` rule still refuses. A host whose
addresses are not all public (this machine, private, shared, link-local, unique local, multicast,
reserved, cloud metadata, or IPv6 carrying one of them) is refused unless the rule that allows it
writes that exact host, with no wildcard before its end: `http://192.168.1.10:8123/*` or
`http://nas:*`, not `http://*` nor `http://192.168.1.*/*`. The connection goes to the addresses
judged, without a proxy or a second resolution. A refusal ends the step as `revoked`, and the run's
`effects` item carries `needed_rule`, the pattern of the `fetch` rule that would allow it; an agent
step's model reads it. A conversation's `fetch` is unchanged: the owner is asked. When the service
does not answer a `tool` step's `fetch` (host not found, connection refused or cut, no complete
answer in time, HTTP 429, 502, 503 or 504), the run ends as
`outside_service_unavailable`, as when an MCP server is not connected, and its failure streak does
not move; any other error answer is a `failure`. The call is an effect of class
`read`: after a crash it is made again, where an MCP call (`non_idempotent`) stops the run with an
incident, and one that gives no answer in time fails the step without an incident. An HTML page is
converted to `markdown` (the default) or `text`; one that cannot be converted within the limits
arrives as plain text after a note that says so.

For a committed `decide` node, a run path item may include `decision`, the selected branch name
validated against that run's pinned definition, and `usage` with known `input_tokens` and
`output_tokens`. Unknown counts are omitted or null; they must not be read as zero. A failed
decision has no `decision`; its usage is available only when the model client returned it. The
run path never includes the projected inputs or free-form model response. These counts are not
a calculated monetary cost.

For `clock.once@1`, both list and detail include `clock` with `at` (the approved RFC 3339
timestamp, including its original offset) and `state`. `scheduled` means the instant is ahead;
`due` means it has passed without a run yet, including during catch-up or while the workflow
is disabled or the persona paused. `started` adds `run_id` and `run_state`; it does not imply
success. The run's `occurred_at` is the scheduled instant in UTC. A clock event carries no
business payload and is admitted at most once per workflow version. There is no route to
trigger it manually. The approval card expires no later than the scheduled millisecond.

For `clock.cron@1`, list and detail include `cron` with `expression` (normalized, five
fields), `timezone`, `catch_up` (`once`, `all` or `skip`), `schedule` (the plain-French
reading, for example "chaque jour à 14:00"), `next` (the next occurrence, UTC), `state` and
`last`. `scheduled` means nothing waits; `due` means `waiting` occurrences (at most 25
counted) are held because the workflow is disabled or its persona paused, and the catch-up
policy admits them once it is eligible. `last` is the last occurrence admitted for the active
version, with `last_run_id` and `last_run_state` when its run exists. An occurrence's event id
is `cron:<workflow>:<version>:<YYYY-MM-DDTHH:MM:SSZ>`; the run's `occurred_at` is that instant.
There is no route to trigger an occurrence manually.

For `kanban.owner_done@1`, list and detail include `owner_done` with `task_id`, `revision`
(before completion) and `state`. `pending` means the ordinary task is still `todo` at that
revision. `started` adds `run_id` and `run_state`. `stale` means the task changed without
starting this workflow. It will not catch up or rearm. Only an owner `POST .../done` or
`PATCH` from `todo` to `done` can trigger the run. Each eligible workflow gets one queued
run in the task transaction. If admission fails, the task update is rolled back too.
The event carries no task contents. Reading the task still requires its own authorization.

**Webhook source.** One source per home, `webhook`, provisioned offline by the owner for one new
workflow: `bosco webhook provision --workflow <id> --token-file <new file> [--replace]` writes
a 256-bit token to that new `0600` file, never to the terminal or a log, and keeps only its SHA-256
in `engine.db` with the generation and the target (README, Webhook wake). Nothing is admitted until
the owner approves, by card, a new workflow whose only subscription is
`{"event": "webhook.wake@1", "source": "webhook", "generation": <n>}`: a proposal for another
workflow id, another generation or a second subscription is refused (`source_target_mismatch`,
`source_generation_changed`, `source_binding_not_alone`), and a source stopped or replaced since the
card was read withdraws it (`invalidated`). Each admitted event starts one run of that workflow, and
the event carries no business data: a definition reads `now` and any data through a tool its
approved version may call, never an `event.payload`. A `task` step is allowed with literals, `now`
or earlier step results; reading `event` is refused because the signal carries no payload schema.
Sending the same event again is the same admission and starts nothing; other
content under an id already admitted is a conflict, recorded. A `202` means the event is stored with
its run, not that the run finished: `serve` drives it outside the request, after each admission and
at start. The stop ends every acknowledgement, duplicates included, and survives a restart; runs
already admitted go on. A replacement moves to the next generation and admits nothing until a new
approval names it: the old token and the old approval stay dead.

```json
{"id": "releve-matin", "state": "enabled", "mode": "parallel", "active_version": 1,
  "subscriptions": [{"kind": "clock.cron", "version": 1}],
  "sentence": "Quand un événement clock.cron@1 arrive : note le résultat morning.",
  "failure_streak": 0, "definition_hash": "…", "outputs": [{"name": "morning", "type": "boolean"}],
  "graph": {"nodes": [{"id": "event", "kind": "trigger", "label": "clock.cron@1"},
    {"id": "morning_check", "kind": "output", "label": "morning = dates.hour(now) < 12"}],
    "edges": [{"from": "event", "to": "morning_check"}]}}
```

A run item: `id`, `workflow_id`, `definition_version` (the pinned version), `state`,
`event_kind`, `occurred_at`, `finished_at`, `failure_cause`, and `cancel_requested: true` while it is
asked to stop. `failure_cause` is `cancelled_by_owner` once the owner asked to cancel it; a
`cancelled` run without it was ended by the run that called it or by its workflow's retirement; `home_restored` is a run `stopped`
by the first start after `bosco restore`. Its detail adds `path` (finished nodes
in commit order: `node_id`, `iteration`, `duration_ms`; never a node's input or result),
`truncated`, `outputs` (`name`, the schema-typed `value`, `triggering_time`, `provenance`) and
`effects` (`node_id`, `iteration`, `attempt`, `class`, `state`, `incident_task_id` when an incident
was recorded, `text_truncated` when a tool's text was cut, `needed_rule` when a `fetch` lacked a written rule). Follow `incident_task_id` with `GET /api/v1/tasks/{id}` to read that incident. An
`unknown` effect does not establish whether an external action happened; inspect the incident and
never re-emit the action automatically. An empty `effects` list means no effect was recorded.

**Conversations** are the owner's conversations with a persona, each persona served by its
own session service (`data/personas/<persona>.db`) in its own workspace, the persona's root
(`~/.bosco/<persona>` by default; see the README's Personas). They behave as `nav web`'s
sessions and use the same code (`withnav-session-http`); only security differs:

- `{persona}` picks one of the personas the host serves; mail extraction, the `assistant`
  alias or any other name is `404 not_found`. The workspace and the agent (the persona's) are
  fixed by the server; no body names them, and a conversation keeps its persona (nav switches
  agents inside one session; here each persona's tools are its service's). A conversation of
  another persona, a session outside the workspace, or one with a parent answers
  `404 not_found` on every route, as if it did not exist, and is not listed.
- The sender of a message is the server's (`user:http`); its `content` is text blocks, images
  already uploaded to this conversation (at most 8; one of another conversation is
  `404 not_found`) and at most one skill the conversation lists (an unknown skill is refused
  before anything is sent),
  plus an optional `answer` to an `ask`; `mode` is `next-turn` (default), `steer` or
  `interrupt`. Tool blocks, a `target_actor_id` and unknown fields, inside a block or an
  `answer` too, are `400 malformed`. Stop and delete take no body: nothing or `{}`; any other body
  is `400 malformed` and nothing is stopped or deleted.
- The model is chosen by the typed `/model` operation, which runs the same session operation as
  `nav`'s `/model` and `/variant` commands. There is no generic command, bypass or MCP
  call.
- Images live in the conversation's database, with `nav`'s store and limits, and are deleted with
  it. A model that does not declare `images` in the catalogue receives a mention instead of the
  picture; the page says so before sending. Files live in the persona's folder and stay there when
  the conversation is deleted: the host never opens, converts or runs one. Their names keep letters,
  digits and plain punctuation only, a taken name gets a number, and each file is `0600`.
- The host receives 2 uploads at once, images and files of every persona together. One more waits
  10 seconds, then is refused with `503 uploads_busy`; one that takes over 5 minutes to arrive with
  `408 upload_too_slow`. An upload that would leave less than 500 MB free on its disk is
  `507 disk_full`. There is no quota per persona.
- The owner's agreement to a folder outside Bosco's own holds for one persona, one
  conversation and that folder, until the host stops.
- The event stream is `nav`'s: `id:` is the event `seq`, `Last-Event-ID: <seq>` resumes after
  it (absent or unreadable replays everything, never read as `0`), a cursor past the head gets
  one `event: resync` frame, and a stopped conversation's stream replays then ends. Partial
  reply text (`llm.delta`) is live only; after a reconnect, the committed messages come from the
  replay. A reply cut before its end is committed too, as an `llm.response` holding the text received,
  followed by `turn.end` with the outcome `interrupted`. When the process itself was killed, the next
  start commits both and a `session.end`, with a text at most 0.2 s behind what was sent.
- A stopped conversation answers a message with `409 resume_required`. Other session codes:
  `409 session_stopping`, `409 permission_stale`, `409 permission_already_started`,
  `503 inbox_full`, `503 shutting_down`, `422 unknown_variant`, and `422 no_context_window` or
  `422 impossible_context_budget`, whose diagnostic's `path` is the field to correct,
  `/models/{alias}/context_window`.

**Errors** are RFC 9457 problems, `Content-Type: application/problem+json`:
`{"status": 401, "title": "Unauthorized", "code": "unauthenticated"}`. Codes: `400 malformed`
(bad JSON, an unknown body field or query parameter, a body over 2 MiB, except on the two upload routes, which have their own limits), `401 unauthenticated`, `403 owner_only`,
`403 csrf`, `403 origin`, `403 host` and `409 authentication_off` (only while authentication is off), `404 not_found` (also for an id that is not UTF-8), `422 invalid` (with `errors: [{code, path,
message}]`), `429 rate_limited`, `500 internal`, and `507 disk_full` instead of it while the disk that
holds the home has less than 10 MB free: any route can answer it. The event route adds `409 conflict`,
`413 too_large`, `415 unsupported_media_type`, `422 invalid_event` and `503 unavailable` (with
`Retry-After`). Every `/api/` answer is `Cache-Control: no-store`.

### Provider discovery and capability provenance

- `GET /api/v1/admin/presets` (owner) returns provider presets with `id`, `label`, `protocol`, `api`, `base_url`, `api_key_env`, `catalog_format`, and `proxy`. `catalog_format` is present only when the runtime can read it (`omniroute`, for the OmniRoute preset alone), so every other preset's `base_url` and `api_key_env` copy into a provider as they are; `proxy` is `true` for OmniRoute and LiteLLM and `false` for OpenRouter, whose listing carries authoritative metadata. The Gemini preset points at Google's OpenAI-compatible endpoint (`…/v1beta/openai`). An empty base URL requires an owner-supplied endpoint. Presets describe setup options; they do not enable new wire protocols.
- Successful `GET /api/v1/admin/providers/{id}/models` saves the latest announced IDs and returns `fetched_at`, `new`, and `gone`. The first success reports all IDs as new. Failures do not change the snapshot. Each model's `prefix` is the part before the first `/`, otherwise before the first `-`, otherwise the entire ID. Discovery does not change model declarations. On a proxy connection the announced output limit, tool support and effort tiers are not reported, and the context window comes as `proxy_context_window`: a claim the owner confirms, since one alias may reach several models. A stored snapshot that cannot be decoded is skipped (logged), never a `500`, and the next successful discovery replaces it.
- A provider in the catalogue document accepts an optional boolean `proxy` (default `false`, omitted when `false`, never written to `models.json`). A connection is a proxy when `proxy` is `true` or its `catalog_format` is `omniroute`; the connection's id plays no part. The admin state's provider carries the resulting `proxy`. The screen sets `proxy: true` when the owner adds a provider from a preset whose `proxy` is `true`.
- Admin state includes `gone_models` (`alias`, `provider`, `model`, `used_by`) for declared IDs their provider announced before and no longer does. An ID it never announced is not listed: a provider can answer for models it does not list. Providers without a snapshot do not contribute missing models.
- Model declarations accept optional `capability_sources` for `context_window`, `max_output_tokens`, `supports_tools`, `images`, and `thinking`: `provider`, `models_dev`, `owner`, or `unknown`. A present value defaults to `owner`; an absent value is `unknown`. Provenance is not emitted to runtime files.
- `POST /api/v1/admin/models/{alias}/capability-suggestion` (owner, normal write CSRF guard) accepts a URL-encoded alias and returns available capability values and their `capability_sources`. It does not write anything; apply a suggestion via the catalogue save. An unknown alias returns `404 not_found`; an alias on a proxy connection returns `422 proxy_alias` without any lookup (capabilities are not guessed for proxy aliases); an ID models.dev does not list, or lists under several vendors with different capabilities, returns `404 no_match`; catalogue fetch failures return `503 models_dev`. The public models.dev catalogue is cached for 6 hours after a successful fetch; a failed fetch is not cached.
Workflow modification previews return `{"state":"partial","step":"delay","reason":"would_wait"}` when replay reaches a `schedule` step. Preview stops without parking a live run or advancing time.
